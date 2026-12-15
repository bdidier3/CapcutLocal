// VLC iPhone (reprise de desktop_tiktok_to_iphone.py) : une file d'envoi vers
// le « Partage via Wi-Fi » de VLC, et l'envoi automatique des videos qui
// arrivent dans un dossier (le Bureau, prefixe clip2ep_tiktok_).

use crate::vlc;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime};

const EXTENSIONS: &[&str] = &["mp4", "mov", "m4v", "mkv", "avi"];

#[derive(Clone)]
struct Reglages {
    url: String,
    prefixe: String,
    dossier: PathBuf,
    auto: bool,
}

struct Etat {
    r: Reglages,
    file: VecDeque<PathBuf>,
    en_cours: Option<String>,
    journal: VecDeque<(f64, String, String)>, // (ms, niveau, texte)
    envoyes: HashMap<String, (u64, u64)>,     // chemin -> (taille, mtime)
    distants: HashSet<String>,
    distants_maj: f64,
    joignable: Option<bool>,
}

static ETAT: LazyLock<Mutex<Etat>> = LazyLock::new(|| {
    let r = charger();
    Mutex::new(Etat {
        r,
        file: VecDeque::new(),
        en_cours: None,
        journal: VecDeque::new(),
        envoyes: HashMap::new(),
        distants: HashSet::new(),
        distants_maj: 0.0,
        joignable: None,
    })
});
static DEMARRE: AtomicBool = AtomicBool::new(false);

fn fichier_reglages() -> PathBuf {
    crate::DOSSIER_BASE.get().cloned().unwrap_or_else(std::env::temp_dir).join("vlc.json")
}

fn charger() -> Reglages {
    let v: Value = fs::read(fichier_reglages()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    Reglages {
        url: v["url"].as_str().unwrap_or("http://192.168.1.26/").to_string(),
        prefixe: v["prefixe"].as_str().unwrap_or("clip2ep_tiktok_").to_string(),
        dossier: v["dossier"].as_str().map(PathBuf::from).unwrap_or_else(crate::dialogues::bureau),
        auto: v["auto"].as_bool().unwrap_or(false),
    }
}

fn sauver(r: &Reglages) {
    let v = json!({ "url": r.url, "prefixe": r.prefixe, "dossier": r.dossier, "auto": r.auto });
    let _ = fs::write(fichier_reglages(), serde_json::to_vec_pretty(&v).unwrap_or_default());
}

fn noter(e: &mut Etat, niveau: &str, t: String) {
    e.journal.push_back((crate::outils::maintenant_ms(), niveau.into(), t));
    while e.journal.len() > 80 {
        e.journal.pop_front();
    }
}

fn empreinte(p: &Path) -> Option<(u64, u64, f64)> {
    let m = fs::metadata(p).ok()?;
    let mt = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let age = SystemTime::now().duration_since(m.modified().ok()?).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    Some((m.len(), mt.as_secs(), age))
}

fn candidats(r: &Reglages) -> Vec<PathBuf> {
    let pre = r.prefixe.to_lowercase();
    let mut v: Vec<PathBuf> = fs::read_dir(&r.dossier)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let nom = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                    let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                    p.is_file() && nom.starts_with(&pre) && EXTENSIONS.contains(&ext.as_str())
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Demarre le fil de surveillance et d'envoi (une seule fois).
pub fn lancer() {
    if DEMARRE.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(boucle);
}

fn boucle() {
    let mut dernier_scan = 0.0;
    loop {
        std::thread::sleep(Duration::from_millis(700));
        let maintenant = crate::outils::maintenant_ms();
        let (r, prochain) = {
            let mut e = ETAT.lock().unwrap();
            (e.r.clone(), e.file.pop_front())
        };
        if let Some(p) = prochain {
            envoyer_un(&r, &p);
            continue;
        }
        if !r.auto || maintenant - dernier_scan < 2000.0 {
            continue;
        }
        dernier_scan = maintenant;
        // liste distante (anti-doublon), rafraichie toutes les 6 s au plus
        let rafraichir = maintenant - ETAT.lock().unwrap().distants_maj > 6000.0;
        if rafraichir {
            match vlc::lister(&r.url) {
                Ok(noms) => {
                    let mut e = ETAT.lock().unwrap();
                    if e.joignable != Some(true) {
                        noter(&mut e, "ok", format!("VLC joignable ({} fichier(s) sur l'iPhone)", noms.len()));
                    }
                    e.distants = noms.into_iter().map(|n| n.to_lowercase()).collect();
                    e.distants_maj = maintenant;
                    e.joignable = Some(true);
                }
                Err(_) => {
                    let mut e = ETAT.lock().unwrap();
                    if e.joignable != Some(false) {
                        noter(&mut e, "warn", "VLC injoignable : ouvrez VLC sur l'iPhone, Partage via Wi-Fi".into());
                    }
                    e.joignable = Some(false);
                    e.distants_maj = maintenant;
                    continue;
                }
            }
        }
        if ETAT.lock().unwrap().joignable != Some(true) {
            continue;
        }
        for p in candidats(&r) {
            let Some((taille, mt, age)) = empreinte(&p) else { continue };
            if taille == 0 || age < 1.2 {
                continue; // encore en cours d'ecriture
            }
            let cle = p.to_string_lossy().to_lowercase();
            let nom = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            let mut e = ETAT.lock().unwrap();
            if e.envoyes.get(&cle) == Some(&(taille, mt)) {
                continue;
            }
            if e.distants.contains(&nom) {
                e.envoyes.insert(cle, (taille, mt));
                continue;
            }
            if !e.file.contains(&p) {
                e.file.push_back(p);
            }
        }
    }
}

fn envoyer_un(r: &Reglages, p: &Path) {
    let nom = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    {
        let mut e = ETAT.lock().unwrap();
        e.en_cours = Some(nom.clone());
        noter(&mut e, "info", format!("Envoi de {nom}..."));
    }
    let debut = std::time::Instant::now();
    let res = vlc::envoyer(&p.to_string_lossy(), &r.url);
    let mut e = ETAT.lock().unwrap();
    e.en_cours = None;
    if res["ok"] == true {
        let mo = res["taille"].as_f64().unwrap_or(0.0) / 1048576.0;
        let s = debut.elapsed().as_secs_f64().max(0.1);
        noter(&mut e, "ok", format!("{nom} envoye ({} Mo, {:.1} Mo/s)", if mo < 10.0 { format!("{mo:.1}") } else { format!("{mo:.0}") }, mo / s));
        if let Some((t, mt, _)) = empreinte(p) {
            e.envoyes.insert(p.to_string_lossy().to_lowercase(), (t, mt));
        }
        e.distants.insert(nom.to_lowercase());
    } else {
        noter(&mut e, "err", format!("Echec pour {nom} : {}", res["error"].as_str().unwrap_or("?")));
        e.joignable = None;
        e.distants_maj = 0.0;
    }
}

// ------------------------------------------------------------------ API

pub fn etat() -> Value {
    let e = ETAT.lock().unwrap();
    let journal: Vec<Value> = e.journal.iter().rev().map(|(t, n, x)| json!({ "t": t, "niveau": n, "texte": x })).collect();
    let file: Vec<String> =
        e.file.iter().map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
    let attente: Vec<Value> = if e.r.auto {
        candidats(&e.r)
            .iter()
            .filter(|p| !e.envoyes.contains_key(&p.to_string_lossy().to_lowercase()))
            .map(|p| json!(p.file_name().map(|n| n.to_string_lossy().into_owned())))
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "url": e.r.url, "prefixe": e.r.prefixe, "dossier": e.r.dossier, "auto": e.r.auto,
        "en_cours": e.en_cours, "envoyes": vlc::ENVOYES.load(Ordering::Relaxed),
        "a_envoyer": vlc::A_ENVOYER.load(Ordering::Relaxed),
        "file": file, "attente": attente, "joignable": e.joignable, "journal": journal,
    })
}

pub fn regler(v: &Value) {
    let mut e = ETAT.lock().unwrap();
    if let Some(u) = v["url"].as_str() {
        let mut u = u.trim().to_string();
        if !u.is_empty() && !u.starts_with("http://") {
            u = format!("http://{u}");
        }
        if u != e.r.url {
            e.joignable = None;
            e.distants_maj = 0.0;
            e.distants.clear();
        }
        e.r.url = u;
    }
    if let Some(p) = v["prefixe"].as_str() {
        e.r.prefixe = p.trim().to_string();
    }
    if let Some(d) = v["dossier"].as_str().filter(|d| Path::new(d).is_dir()) {
        e.r.dossier = PathBuf::from(d);
    }
    if let Some(a) = v["auto"].as_bool() {
        if a && !e.r.auto {
            e.distants_maj = 0.0;
            let m = format!("Envoi automatique active : {}*", e.r.prefixe);
            noter(&mut e, "info", m);
        } else if !a && e.r.auto {
            noter(&mut e, "info", "Envoi automatique arrete".into());
        }
        e.r.auto = a;
    }
    sauver(&e.r);
}

pub fn ajouter(chemins: Vec<PathBuf>) -> usize {
    let mut e = ETAT.lock().unwrap();
    let mut n = 0;
    for p in chemins.into_iter().filter(|p| p.is_file()) {
        if !e.file.contains(&p) {
            e.file.push_back(p);
            n += 1;
        }
    }
    n
}

pub fn vider_file() {
    ETAT.lock().unwrap().file.clear();
}

pub fn tester() -> Value {
    let url = ETAT.lock().unwrap().r.url.clone();
    let r = vlc::joignable(&url);
    let liste = if r["ok"] == true { vlc::lister(&url).ok() } else { None };
    let mut e = ETAT.lock().unwrap();
    e.joignable = Some(r["ok"] == true);
    if let Some(l) = &liste {
        e.distants = l.iter().map(|n| n.to_lowercase()).collect();
        e.distants_maj = crate::outils::maintenant_ms();
    }
    json!({ "ok": r["ok"], "vlc": r["vlc"], "error": r["error"], "fichiers": liste })
}

pub fn rechercher() -> Value {
    match vlc::rechercher() {
        Some(u) => {
            regler(&json!({ "url": u }));
            let mut e = ETAT.lock().unwrap();
            noter(&mut e, "ok", format!("VLC trouve : {u}"));
            json!({ "ok": true, "url": u })
        }
        None => json!({ "ok": false, "error": "VLC introuvable sur le reseau : ouvrez VLC sur l'iPhone puis Partage via Wi-Fi" }),
    }
}
