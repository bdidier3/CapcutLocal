// Topaz : amelioration video par IA (reprise de TopazLocal/engine.py).
//
//   1. ffprobe        -> analyse
//   2. ffmpeg         -> extraction des images (PNG)
//   3. Real-ESRGAN    -> super-resolution sur la carte graphique (Vulkan)
//   3b. RIFE          -> images intermediaires (fluidite, >= 60 i/s)
//   4. ffmpeg + NVENC -> redimension, nettete, encodage materiel + son
//
// Les binaires ncnn (Real-ESRGAN, RIFE) restent des programmes a part ; ffmpeg
// et ffprobe sont ceux du systeme, partages avec le reste de l'application.

use crate::outils;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static ETAT: Mutex<Option<Value>> = Mutex::new(None);
static ANNULER: AtomicBool = AtomicBool::new(false);
static NVENC: OnceLock<bool> = OnceLock::new();

/// Dossier des outils IA (realesrgan\, rife\) : a cote de l'exe, sinon celui
/// de l'ancienne installation TopazLocal.
pub fn outils_ia() -> Option<PathBuf> {
    let mut cand = Vec::new();
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        cand.push(d.join("outils"));
    }
    if let Some(b) = crate::DOSSIER_BASE.get() {
        cand.push(b.join("outils"));
    }
    cand.push(crate::dialogues::bureau().join("Logiciel").join("TopazLocal").join("tools"));
    cand.into_iter().find(|d| d.join("realesrgan").join("realesrgan-ncnn-vulkan.exe").is_file())
}

/// Ou ranger les videos ameliorees : directement sur le Bureau.
pub fn dossier_sortie() -> PathBuf {
    crate::dialogues::bureau()
}

/// « nom_topaz.mp4 », ou « nom_topaz (2).mp4 » s'il existe deja : on n'ecrase rien.
fn nom_libre(dossier: &Path, base: &str) -> (String, PathBuf) {
    for i in 1.. {
        let nom = if i == 1 { format!("{base}_topaz.mp4") } else { format!("{base}_topaz ({i}).mp4") };
        let p = dossier.join(&nom);
        if !p.exists() {
            return (nom, p);
        }
    }
    unreachable!()
}

fn travail() -> PathBuf {
    crate::DOSSIER_BASE.get().cloned().unwrap_or_else(std::env::temp_dir).join("topaz")
}

pub fn apercu(nom: &str) -> Option<PathBuf> {
    let f = match nom {
        "avant" => "avant.png",
        "apres" => "apres.png",
        _ => return None,
    };
    let p = travail().join(f);
    p.is_file().then_some(p)
}

// ------------------------------------------------------------------ analyse

fn nombre(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

pub fn analyser(chemin: &str) -> Result<Value, String> {
    let (code, sortie) = outils::executer(
        "ffprobe",
        &["-v", "error", "-print_format", "json", "-show_format", "-show_streams", chemin],
        Duration::from_secs(30),
    )
    .ok_or("ffprobe introuvable ou bloque")?;
    if code != 0 {
        return Err("Impossible de lire la video".into());
    }
    let d: Value = serde_json::from_str(&sortie).map_err(|e| e.to_string())?;
    let flux = d["streams"].as_array().cloned().unwrap_or_default();
    let v = flux.iter().find(|s| s["codec_type"] == "video").ok_or("Aucune piste video dans ce fichier")?;
    let son = flux.iter().any(|s| s["codec_type"] == "audio");
    let largeur = nombre(&v["width"]) as i64;
    let hauteur = nombre(&v["height"]) as i64;
    let rate = v["avg_frame_rate"].as_str().filter(|r| *r != "0/0").or(v["r_frame_rate"].as_str()).unwrap_or("30/1");
    let fps = match rate.split_once('/') {
        Some((a, b)) => {
            let (a, b) = (a.parse::<f64>().unwrap_or(0.0), b.parse::<f64>().unwrap_or(0.0));
            if b > 0.0 { a / b } else { 0.0 }
        }
        None => rate.parse().unwrap_or(0.0),
    };
    let fps = if fps > 0.0 { fps } else { 30.0 };
    let duree = [nombre(&v["duration"]), nombre(&d["format"]["duration"])].into_iter().find(|x| *x > 0.0).unwrap_or(0.0);
    let mut images = nombre(&v["nb_frames"]) as i64;
    if images <= 0 {
        images = (duree * fps).ceil() as i64;
    }
    let taille = nombre(&d["format"]["size"]) as u64;
    let nom = Path::new(chemin).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(json!({
        "path": chemin, "name": nom, "width": largeur, "height": hauteur,
        "fps": (fps * 1000.0).round() / 1000.0, "rate": rate,
        "duration": (duree * 100.0).round() / 100.0, "frames": images, "size": taille,
        "vcodec": v["codec_name"].as_str().unwrap_or("?"), "has_audio": son,
    }))
}

/// Reglages automatiques « meilleure qualite » selon la source.
pub fn auto(m: &Value) -> Value {
    let h = m["height"].as_i64().unwrap_or(0);
    let (modele, natif): (Value, i64) = if h <= 720 {
        (json!("realesrgan-x4plus"), 4)
    } else if h <= 1500 {
        (json!("realesr-animevideov3"), 2)
    } else {
        (Value::Null, 1)
    };
    let cible = if modele.is_null() { h } else { (h * natif).min(2160) };
    let fps = m["fps"].as_f64().unwrap_or(30.0).round().max(60.0);
    json!({
        "auto": true, "model": modele, "native_scale": natif, "target_height": cible,
        "sharpen": 30, "denoise": 0, "target_fps": fps, "encoder": "h264_nvenc", "quality": 18,
    })
}

fn pair(n: f64) -> i64 {
    let n = n.round() as i64;
    n - n % 2
}

pub fn dimensions(m: &Value, r: &Value) -> (i64, i64) {
    let (w, h) = (m["width"].as_f64().unwrap_or(0.0), m["height"].as_f64().unwrap_or(0.0));
    let cible = r["target_height"].as_f64().filter(|x| *x > 0.0).unwrap_or(h);
    let ratio = if h > 0.0 { cible / h } else { 1.0 };
    (pair(w * ratio), pair(cible))
}

fn nvenc() -> bool {
    *NVENC.get_or_init(|| {
        outils::executer(
            "ffmpeg",
            &["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=256x256:rate=1:duration=1",
              "-frames:v", "1", "-c:v", "h264_nvenc", "-f", "null", "-"],
            Duration::from_secs(20),
        )
        .map(|(c, _)| c == 0)
        .unwrap_or(false)
    })
}

// ------------------------------------------------------------------ pipeline

pub fn etat() -> Value {
    ETAT.lock().unwrap().clone().unwrap_or_else(|| json!({ "status": "idle", "progress": { "percent": 0 } }))
}

fn poser(v: Value) {
    *ETAT.lock().unwrap() = Some(v);
}

pub fn annuler() {
    ANNULER.store(true, Ordering::SeqCst);
}

pub fn en_cours() -> bool {
    etat()["status"] == "running"
}

pub fn demarrer(chemin: &str, reglages: Option<Value>) -> Result<(), String> {
    if en_cours() {
        return Err("Un traitement est deja en cours".into());
    }
    if !Path::new(chemin).is_file() {
        return Err("Video introuvable".into());
    }
    let m = analyser(chemin)?;
    let r = reglages.filter(|r| r.is_object()).unwrap_or_else(|| auto(&m));
    let besoin_ia = !r["model"].is_null() || r["target_fps"].as_f64().unwrap_or(0.0) > m["fps"].as_f64().unwrap_or(30.0) * 1.01;
    if besoin_ia && outils_ia().is_none() {
        return Err("Outils IA introuvables (Real-ESRGAN / RIFE). Reinstallez CutLocal.".into());
    }
    ANNULER.store(false, Ordering::SeqCst);
    poser(json!({ "status": "running", "progress": { "percent": 0, "stage": "Demarrage", "elapsed": 0, "eta": 0 } }));
    std::thread::spawn(move || {
        let res = pipeline(&m, &r);
        let fin = match res {
            Ok(v) => json!({ "status": "done", "progress": { "percent": 100, "stage": "Termine" }, "result": v }),
            Err(e) if e == "annule" => json!({ "status": "cancelled", "error": "Annule" }),
            Err(e) => json!({ "status": "error", "error": e }),
        };
        let prog = etat()["progress"].clone();
        let mut fin = fin;
        if fin["status"] != "done" {
            fin["progress"] = prog;
        }
        poser(fin);
    });
    Ok(())
}

struct Suivi {
    debut: Instant,
}

impl Suivi {
    fn emettre(&self, pct: f64, etape: &str, image: u64, total: u64, vitesse: f64) {
        let ecoule = self.debut.elapsed().as_secs_f64();
        let restant = if pct > 0.5 { ecoule / pct * (100.0 - pct) } else { 0.0 };
        let pct = if pct < 100.0 { pct.min(99.5) } else { 100.0 };
        poser(json!({ "status": "running", "progress": {
            "percent": (pct * 10.0).round() / 10.0, "stage": etape,
            "elapsed": ecoule.round(), "eta": restant.round(),
            "frame": image, "frames_total": total, "fps_proc": (vitesse * 10.0).round() / 10.0,
        }}));
    }
}

fn compter(d: &Path) -> u64 {
    fs::read_dir(d).map(|r| r.count() as u64).unwrap_or(0)
}

/// Lance un programme et suit sa progression au nombre de fichiers produits.
fn suivre(
    mut c: std::process::Command, dossier: &Path, total: u64, bas: f64, haut: f64, etape: &str, s: &Suivi,
) -> Result<(), String> {
    c.stdout(Stdio::null()).stderr(Stdio::null());
    let mut p: Child = c.spawn().map_err(|e| format!("{etape} : {e}"))?;
    let debut = Instant::now();
    loop {
        if ANNULER.load(Ordering::SeqCst) {
            let _ = p.kill();
            let _ = p.wait();
            return Err("annule".into());
        }
        if let Ok(Some(st)) = p.try_wait() {
            if !st.success() {
                return Err(format!("{etape} : echec (code {})", st.code().unwrap_or(-1)));
            }
            return Ok(());
        }
        let fait = compter(dossier);
        let frac = if total > 0 { (fait as f64 / total as f64).min(1.0) } else { 0.0 };
        let vitesse = fait as f64 / debut.elapsed().as_secs_f64().max(0.001);
        s.emettre(bas + (haut - bas) * frac, etape, fait, total, vitesse);
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn derniere_image(prog: &Path) -> u64 {
    let t = fs::read_to_string(prog).unwrap_or_default();
    t.lines().rev().find_map(|l| l.strip_prefix("frame=").and_then(|v| v.trim().parse().ok())).unwrap_or(0)
}

fn pipeline(m: &Value, r: &Value) -> Result<Value, String> {
    let s = Suivi { debut: Instant::now() };
    let id = outils::jeton()[..10].to_string();
    let base = travail();
    let tache = base.join(&id);
    let entree = tache.join("in");
    let sortie_ia = tache.join("out");
    fs::create_dir_all(&entree).map_err(|e| e.to_string())?;
    fs::create_dir_all(&sortie_ia).map_err(|e| e.to_string())?;
    let res = pipeline_dans(m, r, &s, &tache, &entree, &sortie_ia, &id);
    let _ = fs::remove_dir_all(&tache);
    res
}

#[allow(clippy::too_many_arguments)]
fn pipeline_dans(
    m: &Value, r: &Value, s: &Suivi, tache: &Path, entree: &Path, sortie_ia: &Path, id: &str,
) -> Result<Value, String> {
    let src = m["path"].as_str().unwrap_or_default().to_string();
    let mut total = m["frames"].as_u64().unwrap_or(1).max(1);
    let modele = r["model"].as_str().map(str::to_string);
    let fps_src = m["fps"].as_f64().filter(|f| *f > 0.0).unwrap_or(30.0);
    let fps_cible = r["target_fps"].as_f64().unwrap_or(0.0);
    let interp = fps_cible > fps_src * 1.01;
    let outils_ia = outils_ia();

    const EXTR: f64 = 8.0;
    const ENC: f64 = 90.0;
    let poids_ia: f64 = if modele.is_some() { 3.0 } else { 0.0 };
    let poids_int = if interp { 2.0 } else { 0.0 };
    let tw = (poids_ia + poids_int).max(1.0);
    let ia_plage = (EXTR, EXTR + (ENC - EXTR) * poids_ia / tw);
    let int_plage = (ia_plage.1, ia_plage.1 + (ENC - EXTR) * poids_int / tw);

    s.emettre(0.5, "Analyse", 0, total, 0.0);

    // 1. extraction
    let mut c = outils::commande("ffmpeg");
    c.args(["-y", "-hide_banner", "-loglevel", "error", "-i", &src]);
    let bruit = r["denoise"].as_f64().unwrap_or(0.0);
    if bruit > 0.0 {
        let d = bruit / 100.0;
        c.args(["-vf", &format!("hqdn3d={:.1}:{:.1}:{:.1}:{:.1}", 4.0 * d, 3.0 * d, 6.0 * d, 6.0 * d)]);
    }
    c.args(["-fps_mode", "passthrough"]).arg(entree.join("f%08d.png"));
    suivre(c, entree, total, 0.0, EXTR, "Extraction des images", s)?;
    total = compter(entree).max(1);

    // 2. super-resolution
    let mut dossier = entree.to_path_buf();
    let mut h_cour = m["height"].as_i64().unwrap_or(0);
    if let Some(mo) = &modele {
        let o = outils_ia.as_ref().ok_or("Real-ESRGAN introuvable")?;
        let ech = r["native_scale"].as_i64().unwrap_or(4);
        let re = o.join("realesrgan");
        let mut c = outils::commande(&re.join("realesrgan-ncnn-vulkan.exe").to_string_lossy());
        c.current_dir(&re);
        c.arg("-i").arg(entree).arg("-o").arg(sortie_ia);
        c.args(["-n", mo, "-s", &ech.to_string()]).arg("-m").arg(re.join("models")).args(["-f", "png", "-g", "0"]);
        suivre(c, sortie_ia, total, ia_plage.0, ia_plage.1, "Amelioration IA (GPU)", s)?;
        dossier = sortie_ia.to_path_buf();
        h_cour *= ech;
    }

    // 2b. interpolation
    let mut enc_total = total;
    let mut enc_rate = m["rate"].as_str().unwrap_or("30/1").to_string();
    let mut fps_sortie = fps_src;
    if interp {
        let o = outils_ia.as_ref().ok_or("RIFE introuvable")?;
        let rife = o.join("rife");
        let dest = tache.join("interp");
        fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
        let cible = ((total as f64 * fps_cible / fps_src).round() as u64).max(2);
        let mut c = outils::commande(&rife.join("rife-ncnn-vulkan.exe").to_string_lossy());
        c.current_dir(&rife);
        c.arg("-i").arg(&dossier).arg("-o").arg(&dest).arg("-m").arg(rife.join("rife-v4.6"));
        c.args(["-n", &cible.to_string(), "-f", "f%08d.png", "-g", "0"]);
        if h_cour >= 1440 {
            c.arg("-u");
        }
        suivre(c, &dest, cible, int_plage.0, int_plage.1, "Interpolation IA (RIFE)", s)?;
        dossier = dest;
        enc_total = cible;
        fps_sortie = fps_src * cible as f64 / total as f64;
        enc_rate = format!("{fps_sortie:.6}");
    }

    // 3. encodage
    let (ow, oh) = dimensions(m, r);
    let mut vf = vec![format!("scale={ow}:{oh}:flags=lanczos")];
    let net = r["sharpen"].as_f64().unwrap_or(0.0);
    if net > 0.0 {
        vf.push(format!("unsharp=5:5:{:.3}:5:5:0.0", net / 100.0 * 1.2));
    }
    vf.push("format=yuv420p".into());
    let sortie = dossier_sortie();
    fs::create_dir_all(&sortie).map_err(|e| e.to_string())?;
    let nom_src = Path::new(&src).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or("video".into());
    let (nom, fichier) = nom_libre(&sortie, &nom_src);
    let prog = tache.join("enc.txt");

    let demande = r["encoder"].as_str().unwrap_or("h264_nvenc");
    let hevc = demande.contains("hevc");
    let materiel = demande.ends_with("nvenc") && nvenc();
    let codec = if materiel { demande.to_string() } else if hevc { "libx265".into() } else { "libx264".into() };
    let q = r["quality"].as_i64().unwrap_or(18).to_string();
    let mut c = outils::commande("ffmpeg");
    c.args(["-y", "-hide_banner", "-loglevel", "error", "-progress"]).arg(&prog);
    c.args(["-nostats", "-framerate", &enc_rate, "-i"]).arg(dossier.join("f%08d.png"));
    c.args(["-i", &src, "-map", "0:v:0", "-map", "1:a:0?", "-vf", &vf.join(",")]);
    if materiel {
        c.args(["-c:v", &codec, "-preset", "p5", "-rc", "vbr", "-cq", &q, "-b:v", "0"]);
    } else {
        c.args(["-c:v", &codec, "-preset", "fast", "-crf", &q, "-threads", "0"]);
    }
    if hevc {
        c.args(["-tag:v", "hvc1"]);
    }
    c.args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-r", &enc_rate, "-movflags", "+faststart"]);
    c.arg(&fichier).stdout(Stdio::null()).stderr(Stdio::null());
    let etape = if materiel { "Encodage GPU (NVENC)".to_string() } else { format!("Encodage CPU ({codec})") };
    let mut p = c.spawn().map_err(|e| e.to_string())?;
    loop {
        if ANNULER.load(Ordering::SeqCst) {
            let _ = p.kill();
            let _ = p.wait();
            let _ = fs::remove_file(&fichier);
            return Err("annule".into());
        }
        if let Ok(Some(st)) = p.try_wait() {
            if !st.success() {
                return Err(format!("Encodage : echec (code {})", st.code().unwrap_or(-1)));
            }
            break;
        }
        let fait = derniere_image(&prog);
        let frac = (fait as f64 / enc_total as f64).min(1.0);
        s.emettre(ENC + (100.0 - ENC) * frac, &etape, fait, enc_total, 0.0);
        std::thread::sleep(Duration::from_millis(300));
    }

    // 4. apercus avant / apres
    let milieu = format!("{:.3}", (m["duration"].as_f64().unwrap_or(1.0) / 2.0).max(0.1));
    let base = travail();
    let mut apercu_ok = true;
    for (e, f) in [(src.as_str(), "avant.png"), (&*fichier.to_string_lossy(), "apres.png")] {
        let dest = base.join(f).to_string_lossy().into_owned();
        let ok = outils::executer(
            "ffmpeg",
            &["-y", "-hide_banner", "-loglevel", "error", "-ss", &milieu, "-i", e, "-frames:v", "1", &dest],
            Duration::from_secs(60),
        )
        .map(|(c, _)| c == 0)
        .unwrap_or(false);
        apercu_ok &= ok;
    }

    let taille = fs::metadata(&fichier).map(|m| m.len()).unwrap_or(0);
    Ok(json!({
        "output": fichier, "output_name": nom, "output_size": taille,
        "out_w": ow, "out_h": oh, "out_fps": (fps_sortie * 100.0).round() / 100.0,
        "out_frames": enc_total, "interpolated": interp, "encoder_used": codec,
        "hardware": materiel, "preview": apercu_ok, "preview_token": id,
        "elapsed": (s.debut.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    }))
}
