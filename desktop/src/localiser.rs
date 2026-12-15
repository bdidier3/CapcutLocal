// Retrouver une video sur le disque par son NOM et sa TAILLE
// (traduction de server/localiser.js). On ne lit que des listes de dossiers ;
// un fichier n'est retenu que si son nom ET sa taille correspondent.

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const MAX_DOSSIERS: usize = 60000;
const EXT: &[&str] = &[
    "mp4", "mov", "m4v", "mkv", "webm", "avi", "wmv", "mts", "m2ts", "ts", "mpg", "mpeg", "3gp", "flv", "ogv", "mp3",
    "wav", "m4a", "aac", "flac", "ogg", "opus", "wma", "png", "jpg", "jpeg", "webp", "bmp", "gif", "avif",
];
const IGNORER: &[&str] = &[
    "$recycle.bin", "system volume information", "windows", "program files", "program files (x86)", "programdata",
    "appdata", "node_modules", ".git", ".cache", "cache", ".apercus", ".vignettes",
];

#[derive(Default)]
struct Index {
    fichier_racines: Option<PathBuf>,
    racines: Vec<String>,
    noms: HashMap<String, Vec<PathBuf>>,
    parcourus: HashSet<PathBuf>,
}

static INDEX: LazyLock<Mutex<Index>> = LazyLock::new(Default::default);
static OCCUPE: AtomicU64 = AtomicU64::new(0);

pub fn signaler_occupe() {
    OCCUPE.store(crate::outils::maintenant_ms() as u64, Ordering::Relaxed);
}

pub fn charger(cache: &Path) {
    let f = cache.join("racines.json");
    let racines = fs::read_to_string(&f)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok())
        .map(|v| v.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut i = INDEX.lock().unwrap();
    i.fichier_racines = Some(f);
    i.racines = racines;
}

fn bas(s: &str) -> String {
    s.to_lowercase()
}

pub fn memoriser(dossier: &str) {
    let mut i = INDEX.lock().unwrap();
    memoriser_dans(&mut i, dossier);
}

fn memoriser_dans(i: &mut Index, dossier: &str) {
    let Some(f) = i.fichier_racines.clone() else { return };
    if dossier.is_empty() {
        return;
    }
    let d = std::path::absolute(dossier).unwrap_or_else(|_| PathBuf::from(dossier)).to_string_lossy().into_owned();
    let dl = bas(&d);
    let sep = MAIN_SEPARATOR.to_string();
    if i.racines.iter().any(|r| dl.starts_with(&(bas(r) + &sep)) || dl == bas(r)) {
        return;
    }
    i.racines.retain(|r| !bas(r).starts_with(&(dl.clone() + &sep)));
    i.racines.insert(0, d);
    i.racines.truncate(40);
    let _ = fs::write(f, serde_json::to_string_pretty(&i.racines).unwrap_or_default());
}

fn emplacements() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let h = std::env::var("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let perso = [
        "Desktop", "Bureau", "Videos", "Vidéos", "Downloads", "Téléchargements", "Pictures", "Images", "Documents",
        "Music", "OneDrive",
    ]
    .iter()
    .map(|d| h.join(d))
    .filter(|d| d.is_dir())
    .collect();
    let mut disques = Vec::new();
    for l in "DEFGHIJKLMNOPQRSTUVWXYZ".chars() {
        let r = PathBuf::from(format!("{l}:\\"));
        if fs::read_dir(&r).is_ok() {
            disques.push(r);
        }
    }
    (perso, disques)
}

fn est_media(nom: &str) -> bool {
    let l = bas(nom);
    match l.rsplit_once('.') {
        Some((_, e)) => EXT.contains(&e),
        None => false,
    }
}

fn indexer(racine: &Path, prof_max: u32, budget: &mut usize) {
    let mut file: VecDeque<(PathBuf, u32)> = VecDeque::from([(racine.to_path_buf(), 0)]);
    while let Some((dir, prof)) = file.pop_front() {
        if *budget >= MAX_DOSSIERS {
            break;
        }
        if INDEX.lock().unwrap().parcourus.contains(&dir) {
            continue;
        }
        // on laisse la tete de lecture a l'apercu tant qu'il en a besoin
        while (crate::outils::maintenant_ms() as u64).saturating_sub(OCCUPE.load(Ordering::Relaxed)) < 1500 {
            std::thread::sleep(Duration::from_millis(250));
        }
        *budget += 1;
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut trouves = Vec::new();
        for e in rd.flatten() {
            let nom = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if prof < prof_max && !nom.starts_with('.') && !IGNORER.contains(&bas(&nom).as_str()) {
                    file.push_back((e.path(), prof + 1));
                }
            } else if ft.is_file() && est_media(&nom) {
                trouves.push((bas(&nom), e.path()));
            }
        }
        let mut i = INDEX.lock().unwrap();
        i.parcourus.insert(dir);
        for (k, p) in trouves {
            let l = i.noms.entry(k).or_default();
            if !l.contains(&p) {
                l.push(p);
            }
        }
    }
}

/// voulus : (nom, taille). Renvoie « nom|taille » -> chemin.
pub fn localiser(voulus: &[(String, u64)], en_plus: &[String]) -> Map<String, Value> {
    let mut out = Map::new();
    let mut vus: HashSet<PathBuf> = HashSet::new();
    let cle = |n: &str, t: u64| format!("{n}|{t}");

    let relever = |out: &mut Map<String, Value>, vus: &mut HashSet<PathBuf>| {
        let i = INDEX.lock().unwrap();
        for (nom, taille) in voulus {
            if out.contains_key(&cle(nom, *taille)) {
                continue;
            }
            for p in i.noms.get(&bas(nom)).cloned().unwrap_or_default() {
                if !vus.insert(p.clone()) {
                    continue;
                }
                if fs::metadata(&p).map(|m| m.len() == *taille).unwrap_or(false) {
                    out.insert(cle(nom, *taille), Value::String(p.to_string_lossy().into_owned()));
                    break;
                }
            }
        }
    };
    let reste = |out: &Map<String, Value>| voulus.iter().any(|(n, t)| !out.contains_key(&cle(n, *t)));

    // un dossier choisi a la main est toujours relu
    {
        let mut i = INDEX.lock().unwrap();
        for d in en_plus {
            let pre = bas(&std::path::absolute(d).unwrap_or_else(|_| PathBuf::from(d)).to_string_lossy());
            i.parcourus.retain(|p| !bas(&p.to_string_lossy()).starts_with(&pre));
        }
    }
    relever(&mut out, &mut vus);
    if !reste(&out) {
        return out;
    }
    let mut budget = 0usize;
    let (perso, disques) = emplacements();
    let racines = INDEX.lock().unwrap().racines.clone();
    let mut etapes: Vec<(PathBuf, u32)> = Vec::new();
    etapes.extend(en_plus.iter().map(|d| (PathBuf::from(d), 8)));
    etapes.extend(racines.iter().map(|d| (PathBuf::from(d), 8)));
    etapes.extend(perso.into_iter().map(|d| (d, 6)));
    etapes.extend(disques.into_iter().map(|d| (d, 5)));
    for (d, prof) in etapes {
        indexer(&d, prof, &mut budget);
        relever(&mut out, &mut vus);
        if !reste(&out) {
            break;
        }
    }
    // on retient les dossiers ou l'on a trouve : la prochaine fois, c'est direct
    let mut i = INDEX.lock().unwrap();
    for v in out.values() {
        if let Some(p) = v.as_str().map(Path::new).and_then(|p| p.parent()).and_then(|p| p.parent()) {
            memoriser_dans(&mut i, &p.to_string_lossy());
        }
    }
    out
}
