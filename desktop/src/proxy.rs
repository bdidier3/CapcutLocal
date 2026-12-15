// Copies allegees pour l'apercu (traduction de server/proxy.js).
//
// Pour les formats que WebCodecs ne lit pas (WebM, MKV...), ffmpeg fabrique
// une fois pour toutes une version legere en H.264. L'export repart toujours
// du fichier d'origine.

use crate::outils;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

const COTE_MAX: u32 = 1280;
const GOP: u32 = 30;

#[derive(Clone)]
struct Travail {
    etat: String,
    pct: f64,
    err: Option<String>,
}

static TRAVAUX: LazyLock<Mutex<HashMap<String, Arc<Mutex<Travail>>>>> = LazyLock::new(Default::default);

pub fn dossier(cache: &Path) -> PathBuf {
    cache.join(".apercus")
}

pub fn fichier_de(cache: &Path, cle: &str) -> PathBuf {
    dossier(cache).join(format!("{cle}.mp4"))
}

pub fn existe(cache: &Path, cle: &str) -> bool {
    fs::metadata(fichier_de(cache, cle)).map(|m| m.len() > 1024).unwrap_or(false)
}

fn duree_de(f: &Path) -> f64 {
    let s = f.to_string_lossy();
    outils::executer(
        "ffprobe",
        &["-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1", &s],
        Duration::from_secs(30),
    )
    .and_then(|(_, o)| o.trim().parse().ok())
    .unwrap_or(0.0)
}

/// Lance la fabrication en tache de fond ; `source` est effacee a la fin.
pub fn construire(source: PathBuf, cache: PathBuf, cle: String) {
    {
        let t = TRAVAUX.lock().unwrap();
        if let Some(j) = t.get(&cle)
            && j.lock().unwrap().etat == "encours"
        {
            return;
        }
    }
    let job = Arc::new(Mutex::new(Travail { etat: "encours".into(), pct: 0.0, err: None }));
    TRAVAUX.lock().unwrap().insert(cle.clone(), job.clone());
    std::thread::spawn(move || {
        fabriquer(&source, &cache, &cle, &job);
        // la source temporaire ne sert plus : on insiste si Windows la garde
        for _ in 0..20 {
            if fs::remove_file(&source).is_ok() || !source.exists() {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

fn fabriquer(source: &Path, cache: &Path, cle: &str, job: &Arc<Mutex<Travail>>) {
    let dst = fichier_de(cache, cle);
    let _ = fs::create_dir_all(dossier(cache));
    if existe(cache, cle) {
        let mut j = job.lock().unwrap();
        j.etat = "pret".into();
        j.pct = 100.0;
        return;
    }
    let duree = duree_de(source);
    let tmp = PathBuf::from(format!("{}.part", dst.display()));
    let filtre = format!(
        "scale=w={COTE_MAX}:h={COTE_MAX}:force_original_aspect_ratio=decrease,scale=trunc(iw/2)*2:trunc(ih/2)*2"
    );
    let mut c = outils::commande("ffmpeg");
    #[cfg(windows)]
    outils::avec_drapeaux(&mut c, outils::PRIORITE_BASSE);
    c.args(["-v", "error", "-y", "-nostdin", "-hwaccel", "auto", "-i"])
        .arg(source)
        .args(["-vf", &filtre, "-fps_mode", "passthrough", "-c:v", "libx264", "-preset", "veryfast", "-crf", "26"])
        .args(["-g", &GOP.to_string(), "-keyint_min", &GOP.to_string(), "-sc_threshold", "0"])
        .args(["-pix_fmt", "yuv420p", "-an", "-movflags", "+faststart", "-f", "mp4", "-progress", "pipe:1"])
        .arg(&tmp)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut enfant: Child = match c.spawn() {
        Ok(e) => e,
        Err(e) => {
            let mut j = job.lock().unwrap();
            j.etat = "erreur".into();
            j.err = Some(format!("ffmpeg n'a pas pu demarrer : {e}"));
            return;
        }
    };
    let mut err_txt = String::new();
    let stderr = enfant.stderr.take();
    let lecteur_err = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = stderr {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    if let Some(out) = enfant.stdout.take() {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(v) = l.strip_prefix("out_time_ms=")
                && let Ok(us) = v.trim().parse::<f64>()
                && duree > 0.0
            {
                job.lock().unwrap().pct = (us / 1e6 / duree * 100.0).min(99.0);
            }
        }
    }
    let code = enfant.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
    err_txt.push_str(&lecteur_err.join().unwrap_or_default());
    let mut j = job.lock().unwrap();
    if j.etat == "annule" {
        let _ = fs::remove_file(&tmp);
        return;
    }
    if code == 0 {
        match fs::rename(&tmp, &dst) {
            Ok(_) => {
                j.etat = "pret".into();
                j.pct = 100.0;
            }
            Err(e) => {
                j.etat = "erreur".into();
                j.err = Some(e.to_string());
            }
        }
    } else {
        let _ = fs::remove_file(&tmp);
        j.etat = "erreur".into();
        let premiere = err_txt.lines().find(|l| !l.trim().is_empty()).map(str::to_string);
        let mut m = premiere.unwrap_or_else(|| format!("ffmpeg a echoue (code {code})"));
        m.truncate(300);
        j.err = Some(m);
    }
}

pub fn etat(cache: &Path, cle: &str) -> Value {
    if existe(cache, cle) {
        return json!({ "etat": "pret", "pct": 100 });
    }
    let mut t = TRAVAUX.lock().unwrap();
    let Some(j) = t.get(cle).cloned() else {
        return json!({ "etat": "absent", "pct": 0 });
    };
    let j = j.lock().unwrap().clone();
    if j.etat == "pret" {
        // le fichier a disparu depuis (menage) : on refabriquera
        t.remove(cle);
        return json!({ "etat": "absent", "pct": 0 });
    }
    json!({ "etat": j.etat, "pct": j.pct.round(), "err": j.err })
}

pub fn est_en_cours(cle: &str) -> bool {
    TRAVAUX.lock().unwrap().get(cle).map(|j| j.lock().unwrap().etat == "encours").unwrap_or(false)
}

/// Sources temporaires oubliees par une session precedente.
pub fn balayer(cache: &Path) {
    if let Ok(rd) = fs::read_dir(dossier(cache)) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.contains(".src.") || n.ends_with(".part") {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

pub fn vider(cache: &Path) -> u64 {
    let mut n = 0;
    if let Ok(rd) = fs::read_dir(dossier(cache)) {
        for e in rd.flatten() {
            if fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
    }
    TRAVAUX.lock().unwrap().clear();
    n
}
