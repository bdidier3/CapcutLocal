// Place occupee sur le disque, et menage (traduction de server/stockage.js).
//
// Les copies d'apercu et les vignettes se refabriquent ; les videos
// telechargees, elles, sont perdues une fois effacees : on ne les compte
// jamais dans le menage automatique.

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

pub const BUDGET: u64 = 1024 * 1024 * 1024;

fn ext_media(f: &str) -> bool {
    let l = f.to_lowercase();
    ["mp4", "mov", "mkv", "webm", "m4a", "mp3", "wav", "jpg", "png", "avi", "ts"]
        .iter()
        .any(|e| l.ends_with(&format!(".{e}")))
}
fn ext_mp4(f: &str) -> bool {
    f.to_lowercase().ends_with(".mp4")
}
fn ext_jpg(f: &str) -> bool {
    f.to_lowercase().ends_with(".jpg")
}
fn reste(f: &str) -> bool {
    let l = f.to_lowercase();
    l.contains(".src.") || l.ends_with(".part")
}

fn pesee(dir: &Path, filtre: fn(&str) -> bool) -> (u64, u64) {
    let (mut octets, mut nombre) = (0, 0);
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !filtre(&n) {
                continue;
            }
            if let Ok(m) = e.metadata()
                && m.is_file()
            {
                octets += m.len();
                nombre += 1;
            }
        }
    }
    (octets, nombre)
}

pub fn etat(cache: &Path) -> Value {
    let ap = cache.join(".apercus");
    let vi = cache.join(".vignettes");
    let cats = [
        ("medias", "Videos telechargees", "Vos projets peuvent s'en servir : les effacer les rendra introuvables.", false, pesee(cache, ext_media)),
        ("apercus", "Copies d'apercu", "Refabriquees automatiquement au besoin.", true, pesee(&ap, ext_mp4)),
        ("vignettes", "Vignettes", "Refabriquees automatiquement au besoin.", true, pesee(&vi, ext_jpg)),
        ("restes", "Fichiers temporaires", "Restes de travaux interrompus, sans utilite.", true, pesee(&ap, reste)),
    ];
    let total: u64 = cats.iter().map(|c| c.4.0).sum();
    let categories: Vec<Value> = cats
        .iter()
        .map(|(cle, titre, note, refab, (o, n))| {
            json!({ "cle": cle, "titre": titre, "note": note, "refabricable": refab, "octets": o, "nombre": n })
        })
        .collect();
    json!({ "dossier": cache, "categories": categories, "total": total })
}

pub fn vider(cache: &Path, cles: &[String]) -> Value {
    let a = |c: &str| cles.iter().any(|k| k == c);
    let mut cibles: Vec<(PathBuf, fn(&str) -> bool)> = Vec::new();
    if a("medias") {
        cibles.push((cache.to_path_buf(), ext_media));
    }
    if a("apercus") {
        cibles.push((cache.join(".apercus"), ext_mp4));
    }
    if a("vignettes") {
        cibles.push((cache.join(".vignettes"), ext_jpg));
    }
    if a("restes") {
        cibles.push((cache.join(".apercus"), reste));
    }
    let (mut octets, mut nombre, mut echecs) = (0u64, 0u64, 0u64);
    for (dir, filtre) in cibles {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !filtre(&n) {
                continue;
            }
            match e.metadata() {
                Ok(m) if m.is_file() => {
                    if fs::remove_file(e.path()).is_ok() {
                        octets += m.len();
                        nombre += 1;
                    } else {
                        echecs += 1;
                    }
                }
                _ => {}
            }
        }
    }
    json!({ "octets": octets, "nombre": nombre, "echecs": echecs })
}

fn par_anciennete(dir: &Path, filtre: fn(&str) -> bool, out: &mut Vec<(PathBuf, u64, f64)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !filtre(&n) {
            continue;
        }
        if let Ok(m) = e.metadata()
            && m.is_file()
        {
            let vu = crate::outils::ms(m.accessed()).max(crate::outils::ms(m.modified()));
            out.push((e.path(), m.len(), vu));
        }
    }
}

/// Ramene les caches refabricables sous le plafond, les plus anciens d'abord.
pub fn borner(cache: &Path) -> u64 {
    let mut f = Vec::new();
    par_anciennete(&cache.join(".apercus"), ext_mp4, &mut f);
    par_anciennete(&cache.join(".vignettes"), ext_jpg, &mut f);
    f.sort_by(|a, b| a.2.total_cmp(&b.2));
    let mut total: u64 = f.iter().map(|x| x.1).sum();
    let mut nombre = 0;
    for (p, t, _) in f {
        if total <= BUDGET {
            break;
        }
        if fs::remove_file(&p).is_ok() {
            total -= t;
            nombre += 1;
        }
    }
    nombre
}

/// Marque une copie comme utilisee (elle ne partira pas la premiere).
pub fn toucher(p: &Path) {
    if let Ok(f) = fs::OpenOptions::new().write(true).open(p) {
        let t = std::time::SystemTime::now();
        let _ = f.set_times(fs::FileTimes::new().set_accessed(t).set_modified(t));
    }
}
