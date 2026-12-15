// Telechargeur TikTok / YouTube / Instagram (reprise de tiktok_downloader.py) :
// yt-dlp, la qualite choisie, la video rangee sur le Bureau.

use crate::{dl, outils};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::{Arc, LazyLock, Mutex};

struct Tache {
    id: String,
    url: String,
    qualite: String,
    etat: String, // attente | cours | fini | erreur | annule
    pourcent: f64,
    vitesse: String,
    restant: String,
    titre: String,
    fichier: String,
    erreur: String,
    dernieres: VecDeque<String>,
    proc: Option<Arc<Mutex<Child>>>,
}

static TACHES: LazyLock<Mutex<Vec<Arc<Mutex<Tache>>>>> = LazyLock::new(Default::default);

fn format_de(q: &str) -> String {
    let h = match q {
        "4k" => 2160,
        "2k" => 1440,
        "fhd" => 1080,
        "hd" => 720,
        "medium" => 480,
        "mobile" => 360,
        _ => 0,
    };
    if h == 0 {
        "bv*[ext=mp4]+ba[ext=m4a]/bv*+ba/b[ext=mp4]/b".into()
    } else {
        format!("bv*[height<={h}][ext=mp4]+ba[ext=m4a]/bv*[height<={h}]+ba/b[height<={h}]/b")
    }
}

fn url_valide(u: &str) -> bool {
    let u = u.trim().to_lowercase();
    (u.starts_with("https://") || u.starts_with("http://"))
        && ["tiktok.com", "youtube.com", "youtu.be", "instagram.com", "facebook.com", "fb.watch", "x.com", "twitter.com"]
            .iter()
            .any(|d| u.contains(d))
}

pub fn dossier() -> PathBuf {
    crate::dialogues::bureau()
}

pub fn demarrer(url: &str, qualite: &str) -> Result<String, String> {
    let url = url.trim().to_string();
    if !url_valide(&url) {
        return Err("Lien non reconnu : TikTok, YouTube, Instagram, Facebook ou X".into());
    }
    let outil = dl::detecter(false).ok_or("yt-dlp introuvable")?;
    let id = outils::jeton()[..10].to_string();
    let t = Arc::new(Mutex::new(Tache {
        id: id.clone(),
        url: url.clone(),
        qualite: qualite.to_string(),
        etat: "cours".into(),
        pourcent: 0.0,
        vitesse: String::new(),
        restant: String::new(),
        titre: String::new(),
        fichier: String::new(),
        erreur: String::new(),
        dernieres: VecDeque::new(),
        proc: None,
    }));
    {
        let mut l = TACHES.lock().unwrap();
        l.insert(0, t.clone());
        l.truncate(30);
    }
    let ffmpeg = dl::a_ffmpeg();
    let mut args = outil.args.clone();
    let gabarit = dossier().join("%(uploader).40s - %(title).80s - %(height)sp.%(ext)s");
    for a in [
        "--no-playlist", "--playlist-items", "1", "--newline", "--no-warnings", "--windows-filenames", "--no-part",
        "--retries", "5", "--socket-timeout", "20", "--concurrent-fragments", "4", "--progress",
        "--progress-template", "download:PROG %(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s",
        "--print", "before_dl:TITRE %(title)s", "--print", "after_move:FICHIER %(filepath)s",
    ] {
        args.push(a.into());
    }
    if ffmpeg {
        args.extend(["-f".into(), format_de(qualite), "--merge-output-format".into(), "mp4".into()]);
    } else {
        args.extend(["-f".into(), "b[ext=mp4]/b".into()]);
    }
    args.extend(["-o".into(), gabarit.to_string_lossy().into_owned(), url]);

    let mut c = outils::commande(&outil.cmd);
    c.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut enfant = c.spawn().map_err(|e| e.to_string())?;
    let out = enfant.stdout.take();
    let err = enfant.stderr.take();
    let proc = Arc::new(Mutex::new(enfant));
    t.lock().unwrap().proc = Some(proc.clone());

    let lecteur = |flux: Box<dyn std::io::Read + Send>, t: Arc<Mutex<Tache>>| {
        std::thread::spawn(move || {
            for ligne in BufReader::new(flux).split(b'\n').map_while(Result::ok) {
                let l = String::from_utf8_lossy(&ligne).trim().to_string();
                if !l.is_empty() {
                    recue(&t, &l);
                }
            }
        })
    };
    let t1 = out.map(|o| lecteur(Box::new(o), t.clone()));
    let t2 = err.map(|e| lecteur(Box::new(e), t.clone()));
    let tt = t.clone();
    std::thread::spawn(move || {
        let code = loop {
            let st = proc.lock().unwrap().try_wait();
            match st {
                Ok(Some(s)) => break s.code().unwrap_or(-1),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(200)),
                Err(_) => break -1,
            }
        };
        for h in [t1, t2].into_iter().flatten() {
            let _ = h.join();
        }
        let mut x = tt.lock().unwrap();
        x.proc = None;
        if x.etat == "annule" {
            return;
        }
        if code == 0 && !x.fichier.is_empty() {
            x.etat = "fini".into();
            x.pourcent = 100.0;
        } else {
            x.etat = "erreur".into();
            let brut: Vec<String> = x.dernieres.iter().filter(|l| l.contains("ERROR")).cloned().collect();
            let brut = brut.last().cloned().or_else(|| x.dernieres.back().cloned()).unwrap_or_default();
            x.erreur = expliquer(&brut);
        }
    });
    Ok(id)
}

fn expliquer(brut: &str) -> String {
    let b = brut.to_lowercase();
    if b.contains("private") || b.contains("login") || b.contains("sign in") {
        "Video privee ou reservee aux abonnes : impossible sans connexion.".into()
    } else if b.contains("unavailable") || b.contains("removed") || b.contains("404") {
        "Video introuvable ou supprimee.".into()
    } else if b.contains("unable to extract") || b.contains("unsupported") || b.contains("parse json") || b.contains("please report") {
        "Le site a change : mettez yt-dlp a jour (bouton en bas).".into()
    } else if b.contains("timed out") || b.contains("connection") || b.contains("network") {
        "Connexion interrompue : reessayez.".into()
    } else if brut.is_empty() {
        "Echec du telechargement.".into()
    } else {
        brut.trim_start_matches("ERROR:").trim().chars().take(220).collect()
    }
}

fn recue(t: &Arc<Mutex<Tache>>, l: &str) {
    let mut x = t.lock().unwrap();
    if let Some(p) = l.strip_prefix("PROG ") {
        let mut it = p.split('|');
        let pct = it.next().unwrap_or("").trim().trim_end_matches('%');
        if let Ok(v) = pct.parse::<f64>() {
            x.pourcent = v;
        }
        x.vitesse = it.next().unwrap_or("").trim().to_string();
        x.restant = it.next().unwrap_or("").trim().to_string();
        return;
    }
    if let Some(v) = l.strip_prefix("TITRE ") {
        x.titre = v.to_string();
        return;
    }
    if let Some(v) = l.strip_prefix("FICHIER ") {
        x.fichier = v.to_string();
        return;
    }
    x.dernieres.push_back(l.to_string());
    if x.dernieres.len() > 12 {
        x.dernieres.pop_front();
    }
}

pub fn liste() -> Value {
    let l = TACHES.lock().unwrap();
    let v: Vec<Value> = l
        .iter()
        .map(|t| {
            let x = t.lock().unwrap();
            let taille = std::fs::metadata(&x.fichier).map(|m| m.len()).unwrap_or(0);
            json!({
                "id": x.id, "url": x.url, "qualite": x.qualite, "etat": x.etat,
                "pourcent": x.pourcent, "vitesse": x.vitesse, "restant": x.restant,
                "titre": x.titre, "fichier": x.fichier, "taille": taille, "erreur": x.erreur,
            })
        })
        .collect();
    json!({ "taches": v, "dossier": dossier(), "ytdlp": dl::detecter(false).map(|o| o.version) })
}

pub fn annuler(id: &str) -> bool {
    let l = TACHES.lock().unwrap();
    for t in l.iter() {
        let mut x = t.lock().unwrap();
        if x.id == id {
            if let Some(p) = &x.proc {
                let _ = p.lock().unwrap().kill();
            }
            if x.etat == "cours" {
                x.etat = "annule".into();
            }
            return true;
        }
    }
    false
}

pub fn effacer_terminees() {
    TACHES.lock().unwrap().retain(|t| t.lock().unwrap().etat == "cours");
}

/// yt-dlp -U (les sites changent souvent).
pub fn mettre_a_jour() -> Value {
    let Some(o) = dl::detecter(false) else {
        return json!({ "ok": false, "error": "yt-dlp introuvable" });
    };
    let mut a: Vec<&str> = o.args.iter().map(String::as_str).collect();
    let pip = o.cmd == "python" || o.cmd == "py";
    let pip_args = ["-m", "pip", "install", "-q", "--upgrade", "yt-dlp"];
    let delai = std::time::Duration::from_secs(240);
    let mut r = if pip {
        outils::executer(&o.cmd, &pip_args, delai)
    } else {
        a.push("-U");
        outils::executer(&o.cmd, &a, delai)
    };
    // yt-dlp installe par pip refuse « -U » : on passe par pip
    if !pip && !matches!(r, Some((0, _))) {
        for py in ["python", "py"] {
            if let Some(x) = outils::executer(py, &pip_args, delai) {
                r = Some(x);
                break;
            }
        }
    }
    let nouveau = dl::detecter(true).map(|o| o.version);
    match r {
        Some((0, s)) => json!({ "ok": true, "version": nouveau, "detail": s.lines().last().unwrap_or("") }),
        Some((_, s)) => json!({ "ok": false, "version": nouveau, "error": s.lines().last().unwrap_or("echec") }),
        None => json!({ "ok": false, "error": "delai depasse" }),
    }
}

pub fn tout_annuler() {
    let ids: Vec<String> = TACHES.lock().unwrap().iter().map(|t| t.lock().unwrap().id.clone()).collect();
    for id in ids {
        annuler(&id);
    }
}
