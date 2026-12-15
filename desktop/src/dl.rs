// Import depuis un lien (traduction de server/dl.js) : delegue a yt-dlp, s'il
// est present. Les messages d'erreur sont reformules pour dire quoi faire.

use crate::outils;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

#[derive(Clone)]
pub struct Outil {
    pub cmd: String,
    pub args: Vec<String>,
    pub version: String,
}

static OUTIL: LazyLock<Mutex<Option<Option<Outil>>>> = LazyLock::new(Default::default);
static FFMPEG: LazyLock<Mutex<Option<bool>>> = LazyLock::new(Default::default);

pub fn a_ffmpeg() -> bool {
    if let Some(v) = *FFMPEG.lock().unwrap() {
        return v;
    }
    let ok = outils::executer("ffmpeg", &["-version"], Duration::from_secs(4)).map(|(c, _)| c == 0).unwrap_or(false);
    *FFMPEG.lock().unwrap() = Some(ok);
    ok
}

pub fn detecter(forcer: bool) -> Option<Outil> {
    if !forcer && let Some(v) = OUTIL.lock().unwrap().clone() {
        return v;
    }
    let cands: [(&str, &[&str]); 4] =
        [("yt-dlp", &[]), ("yt-dlp.exe", &[]), ("python", &["-m", "yt_dlp"]), ("py", &["-m", "yt_dlp"])];
    let mut trouve = None;
    for (cmd, args) in cands {
        let mut a: Vec<&str> = args.to_vec();
        a.push("--version");
        if let Some((0, out)) = outils::executer(cmd, &a, Duration::from_secs(8))
            && !out.trim().is_empty()
        {
            trouve = Some(Outil {
                cmd: cmd.into(),
                args: args.iter().map(|s| s.to_string()).collect(),
                version: out.trim().lines().next().unwrap_or("").to_string(),
            });
            break;
        }
    }
    *OUTIL.lock().unwrap() = Some(trouve.clone());
    trouve
}

// ------------------------------------------------------------------ travaux

#[derive(Default)]
struct Travail {
    id: String,
    etat: String,
    pourcent: f64,
    titre: Option<String>,
    dest: Option<String>,
    fichier: Option<Value>,
    erreur: Option<String>,
    etape: Option<String>,
    journal: Vec<String>,
    compte: bool,
    attendus: u32,
    fichiers: Vec<Value>,
    cookies: String,
    ffmpeg: bool,
    proc: Option<Arc<Mutex<Child>>>,
}

static TRAVAUX: LazyLock<Mutex<HashMap<String, Arc<Mutex<Travail>>>>> = LazyLock::new(Default::default);

fn url_sure(brut: &str) -> Option<String> {
    let u = brut.trim();
    let l = u.to_lowercase();
    let reste = l.strip_prefix("https://").or_else(|| l.strip_prefix("http://"))?;
    let hote = reste.split(['/', '?', '#']).next().unwrap_or("");
    let hote = hote.rsplit('@').next().unwrap_or(hote);
    let hote = if hote.starts_with('[') { hote } else { hote.split(':').next().unwrap_or("") };
    if hote.is_empty() {
        return None;
    }
    let n: Vec<u32> = hote.split('.').filter_map(|x| x.parse().ok()).collect();
    let local = hote == "localhost"
        || hote == "127.0.0.1"
        || hote == "[::1]"
        || (n.len() == 4 && (n[0] == 10 || (n[0] == 192 && n[1] == 168) || (n[0] == 172 && (16..=31).contains(&n[1]))));
    if local {
        return None;
    }
    Some(u.to_string())
}

fn url_de_compte(nom: &str) -> Option<String> {
    let n = nom.trim().trim_start_matches('@');
    let ok = (2..=30).contains(&n.len()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
    ok.then(|| format!("https://www.tiktok.com/@{n}"))
}

fn args_format(audio: bool, ffmpeg: bool) -> Vec<String> {
    let v: Vec<&str> = if audio {
        vec!["-f", "ba/b", "-S", "abr,asr,acodec:aac"]
    } else if ffmpeg {
        vec!["-f", "bv*+ba/b", "--merge-output-format", "mp4", "-S", "res,fps,hdr:12,br,vcodec:h264,size"]
    } else {
        vec![
            "-f",
            "b[ext=mp4][vcodec!=none][acodec!=none]/b[vcodec!=none][acodec!=none]/b",
            "-S",
            "res,fps,hdr:12,br,vcodec:h264,size",
        ]
    };
    v.into_iter().map(String::from).collect()
}

// -------------------------------------------------------- noms de fichier

const NOM_MAX: usize = 120;

fn sans_accent(c: char) -> char {
    const A: &str = "àáâãäåāăą";
    const E: &str = "èéêëēĕėęě";
    const I: &str = "ìíîïĩīĭįı";
    const O: &str = "òóôõöøōŏő";
    const U: &str = "ùúûüũūŭůűų";
    let groupes = [
        (A, 'a'), (E, 'e'), (I, 'i'), (O, 'o'), (U, 'u'),
        ("çćĉċč", 'c'), ("ñńņňŉ", 'n'), ("ýÿŷ", 'y'), ("śŝşš", 's'), ("źżž", 'z'), ("ďđ", 'd'),
        ("ĝğġģ", 'g'), ("ĥħ", 'h'), ("ĵ", 'j'), ("ķ", 'k'), ("ĺļľŀł", 'l'), ("ŕŗř", 'r'), ("ţťŧ", 't'), ("ŵ", 'w'),
    ];
    let bas: char = c.to_lowercase().next().unwrap_or(c);
    for (g, r) in groupes {
        if g.contains(bas) {
            return if c.is_uppercase() { r.to_ascii_uppercase() } else { r };
        }
    }
    c
}

fn mot_simple(s: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for c in s.chars().map(sans_accent) {
        if c.is_alphanumeric() {
            if sep && !out.is_empty() {
                out.push('_');
            }
            sep = false;
            out.push(c);
        } else {
            sep = true;
        }
    }
    out
}

fn hashtags(texte: &str) -> Vec<String> {
    let mut out = Vec::new();
    let cs: Vec<char> = texte.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '#' {
            let mut j = i + 1;
            while j < cs.len() && (cs[j].is_alphanumeric() || cs[j] == '_') {
                j += 1;
            }
            if j > i + 1 {
                out.push(cs[i + 1..j].iter().collect());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

fn sans_hashtags(texte: &str) -> String {
    let cs: Vec<char> = texte.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '#' && i + 1 < cs.len() && (cs[i + 1].is_alphanumeric() || cs[i + 1] == '_') {
            out.push(' ');
            i += 1;
            while i < cs.len() && (cs[i].is_alphanumeric() || cs[i] == '_') {
                i += 1;
            }
        } else {
            out.push(cs[i]);
            i += 1;
        }
    }
    out
}

fn tags_de(info: &Value) -> Vec<String> {
    let titre = info["title"].as_str().unwrap_or("");
    let source: String = if !hashtags(titre).is_empty() {
        titre.to_string()
    } else {
        info["description"].as_str().unwrap_or("").chars().take(400).collect()
    };
    let mut vus = HashSet::new();
    let mut out = Vec::new();
    for t in hashtags(&source) {
        let t = mot_simple(&t);
        if t.is_empty() || !vus.insert(t.to_lowercase()) {
            continue;
        }
        out.push(format!("#{t}"));
        if out.len() >= 8 {
            break;
        }
    }
    out
}

/// Renomme le fichier telecharge pour faire apparaitre ses hashtags.
fn renommer_avec_tags(f: Value, avec_compte: bool) -> Value {
    let Some(chemin) = f["path"].as_str().map(PathBuf::from) else { return f };
    let ext = chemin.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let s = chemin.to_string_lossy();
    let info_json = PathBuf::from(format!("{}.info.json", &s[..s.len() - ext.len()]));
    let info: Option<Value> = fs::read_to_string(&info_json).ok().and_then(|t| serde_json::from_str(&t).ok());
    let _ = fs::remove_file(&info_json);
    let Some(info) = info else { return f };
    let tags = tags_de(&info);
    if tags.is_empty() {
        return f;
    }
    let titre_brut = mot_simple(&sans_hashtags(info["title"].as_str().unwrap_or("")));
    let mut titre: String = titre_brut.chars().take(40).collect();
    while titre.ends_with('_') {
        titre.pop();
    }
    if titre.is_empty() {
        titre = "video".into();
    }
    let compte = match info["uploader"].as_str() {
        Some(u) if avec_compte && !u.is_empty() => format!("{}-", mot_simple(u)),
        _ => String::new(),
    };
    let fin = match info["id"].as_str() {
        Some(id) => format!("-{}{}", mot_simple(id), ext),
        None => ext.clone(),
    };
    let mut nom = compte + &titre;
    let mut reste = NOM_MAX as i64 - nom.chars().count() as i64 - fin.chars().count() as i64;
    for t in &tags {
        let l = t.chars().count() as i64;
        if reste < l + 1 {
            break;
        }
        nom.push('_');
        nom.push_str(t);
        reste -= l + 1;
    }
    nom.push_str(&fin);
    let cible = chemin.with_file_name(&nom);
    if cible == chemin || cible.exists() || fs::rename(&chemin, &cible).is_err() {
        return f;
    }
    json!({ "path": cible, "name": nom, "size": f["size"] })
}

fn balayer_info_json(dir: &Path, depuis: f64) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.ends_with(".info.json")
                && let Ok(m) = e.metadata()
                && outils::ms(m.modified()) >= depuis - 1500.0
            {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

fn fichiers_depuis(dir: &Path, depuis: f64, avant: &HashSet<String>, exclure_txt: bool) -> Vec<(PathBuf, String, u64, f64)> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let Ok(m) = e.metadata() else { continue };
            let t = outils::ms(m.modified());
            if !m.is_file() || t < depuis - 1500.0 || avant.contains(&n) {
                continue;
            }
            let l = n.to_lowercase();
            let mut ex = vec![".part", ".ytdl", ".tmp", ".json"];
            if exclure_txt {
                ex.push(".txt");
            }
            if ex.iter().any(|x| l.ends_with(x)) {
                continue;
            }
            out.push((e.path(), n, m.len(), t));
        }
    }
    out.sort_by(|a, b| a.3.total_cmp(&b.3));
    out
}

const NAVIGATEURS: &[&str] = &["chrome", "edge", "firefox", "brave", "chromium", "opera", "vivaldi"];

fn processus(nav: &str) -> &'static str {
    match nav {
        "chrome" | "chromium" => "chrome.exe",
        "edge" => "msedge.exe",
        "firefox" => "firefox.exe",
        "brave" => "brave.exe",
        "opera" => "opera.exe",
        "vivaldi" => "vivaldi.exe",
        _ => "",
    }
}

fn navigateur_ouvert(nav: &str) -> bool {
    let exe = processus(nav);
    if exe.is_empty() {
        return false;
    }
    let filtre = format!("IMAGENAME eq {exe}");
    outils::executer("tasklist", &["/FI", &filtre, "/NH"], Duration::from_secs(5))
        .map(|(_, o)| o.to_lowercase().contains(exe))
        .unwrap_or(false)
}

fn passager(t: &str) -> bool {
    let l = t.to_lowercase();
    if [
        "unexpected response from webpage request",
        "http error 429",
        "too many requests",
        "unable to download webpage",
        "the read operation timed out",
        "connection reset",
        "remote end closed connection",
    ]
    .iter()
    .any(|m| l.contains(m))
    {
        return true;
    }
    if let Some(i) = l.find("http error 5") {
        let r: Vec<char> = l[i + 12..].chars().take(2).collect();
        return r.len() == 2 && r.iter().all(|c| c.is_ascii_digit());
    }
    false
}

fn expliquer(brut: &str, compte: bool, cookies: &str, ffmpeg: bool) -> String {
    let l = brut.to_lowercase();
    if (l.contains("failed to parse json") || l.contains("unable to extract webpage video data")) && compte {
        return if !cookies.is_empty() {
            format!("TikTok a refuse la liste du compte malgre les cookies de {cookies}. Verifiez que vous y etes connecte dans ce navigateur.")
        } else {
            "TikTok ne donne la liste des videos d'un compte qu'a un visiteur connecte. Choisissez votre navigateur dans « cookies » juste au-dessus, ou collez directement le lien d'une video.".into()
        };
    }
    if l.contains("unexpected response from webpage request") {
        if !cookies.is_empty() {
            return "Vos cookies sont bien pris en compte, mais TikTok refuse tout de meme : il ne reconnait pas la requete comme venant d'un vrai navigateur. C'est une protection anti-automatisation du site, pas un probleme de session ni de lien.".into();
        }
        return "TikTok a renvoye une page de verification au lieu de la video, et trois tentatives espacees n’ont rien change. Ce refus vise votre connexion, pas le lien : il arrive apres plusieurs telechargements rapproches et se leve tout seul, en general au bout de quelques dizaines de minutes. Reessayez plus tard sans rien changer ; insister maintenant ne ferait que prolonger le blocage. Si vous etes presse : enregistrez la video depuis le site puis glissez le fichier dans CutLocal, il sera ajoute au montage comme les autres.".into();
    }
    if l.contains("requested format is not available") && !ffmpeg {
        return "Cette video n'existe qu'en flux separes (image d'un cote, son de l'autre), et ffmpeg est necessaire pour les recoller. Il est introuvable ou bloque sur cette machine.".into();
    }
    if l.contains("could not copy chrome cookie database") || l.contains("could not copy chromium cookie database") {
        return "Les cookies sont verrouilles tant que le navigateur tourne : fermez-le completement puis relancez le telechargement.".into();
    }
    if l.contains("dpapi") || l.contains("app-bound") {
        return "Ce navigateur chiffre ses cookies d'une facon que l'outil ne sait pas lire, meme ferme. Utilisez l'option « un fichier cookies.txt » : exportez vos cookies avec une extension de navigateur, puis choisissez le fichier ici.".into();
    }
    if l.contains("could not find") && l.contains("cookies database") {
        return "Aucun profil trouve pour ce navigateur : choisissez-en un autre.".into();
    }
    brut.to_string()
}

fn majuscule(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

pub struct Options {
    pub compte: bool,
    pub nombre: f64,
    pub cookies: String,
    pub cookie_fichier: String,
}

pub fn demarrer(url: &str, audio: bool, dir: &Path, o: Options) -> Result<String, String> {
    let cible = if o.compte { url_de_compte(url) } else { None };
    if o.compte && cible.is_none() {
        return Err("Nom de compte invalide (lettres, chiffres, point et tiret bas)".into());
    }
    let propre = cible.or_else(|| url_sure(url)).ok_or("Lien invalide : une adresse http/https publique est attendue")?;
    let outil = detecter(false).ok_or("yt-dlp introuvable")?;
    let ffmpeg = a_ffmpeg();

    let id = outils::jeton()[..12].to_string();
    let avant: HashSet<String> =
        fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    let debut = outils::maintenant_ms();
    let combien = if o.nombre.is_finite() && o.nombre >= 1.0 { o.nombre.min(50.0) as u32 } else { 10 };

    let mut args: Vec<String> = outil.args.clone();
    if o.compte {
        args.extend(["--yes-playlist".into(), "--playlist-end".into(), combien.to_string(), "--download-archive".into()]);
        args.push(dir.join(".deja-telecharges.txt").to_string_lossy().into_owned());
    } else {
        args.push("--no-playlist".into());
    }
    let nav = o.cookies.to_lowercase();
    let nav = if NAVIGATEURS.contains(&nav.as_str()) { nav } else { String::new() };
    let fich = o.cookie_fichier.trim().to_string();
    let par_fichier = !fich.is_empty() && Path::new(&fich).exists();
    const CHIFFRES: &[&str] = &["chrome", "edge", "brave", "chromium", "opera", "vivaldi"];
    if !par_fichier && CHIFFRES.contains(&nav.as_str()) {
        return Err(format!(
            "{} chiffre ses cookies : les lire ne fonctionne pas, meme navigateur ferme. Choisissez plutot « un fichier cookies.txt » et indiquez le fichier exporte.",
            majuscule(&nav)
        ));
    }
    if !par_fichier && !nav.is_empty() && navigateur_ouvert(&nav) {
        return Err(format!(
            "{} est encore ouvert : sa base de cookies est verrouillee. Fermez-le completement (toutes les fenetres) puis relancez.",
            majuscule(&nav)
        ));
    }
    if par_fichier {
        args.extend(["--cookies".into(), fich.clone()]);
    } else if !nav.is_empty() {
        args.extend(["--cookies-from-browser".into(), nav.clone()]);
    }
    for a in [
        "--no-warnings", "--newline", "--restrict-filenames", "--write-info-json", "--no-part", "--no-continue",
        "--retries", "3", "--socket-timeout", "20", "--concurrent-fragments", "4", "--ignore-errors",
    ] {
        args.push(a.into());
    }
    args.extend(args_format(audio, ffmpeg));
    args.push("-o".into());
    let gabarit = if o.compte { "%(uploader)s-%(title).50s-%(id)s.%(ext)s" } else { "%(title).70s-%(id)s.%(ext)s" };
    args.push(dir.join(gabarit).to_string_lossy().into_owned());
    args.push(propre.clone());

    let job = Arc::new(Mutex::new(Travail {
        id: id.clone(),
        etat: "running".into(),
        compte: o.compte,
        attendus: if o.compte { combien } else { 1 },
        ffmpeg,
        cookies: if !nav.is_empty() { nav } else if !fich.is_empty() { "fichier".into() } else { String::new() },
        ..Default::default()
    }));
    TRAVAUX.lock().unwrap().insert(id.clone(), job.clone());
    let dir = dir.to_path_buf();
    std::thread::spawn(move || lancer(job, outil, args, dir, debut, avant, o.compte, ffmpeg, 0));
    Ok(id)
}

const ATTENTES: [u64; 2] = [15000, 40000];

#[allow(clippy::too_many_arguments)]
fn lancer(
    job: Arc<Mutex<Travail>>,
    outil: Outil,
    args: Vec<String>,
    dir: PathBuf,
    debut: f64,
    avant: HashSet<String>,
    compte: bool,
    ffmpeg: bool,
    essai: usize,
) {
    {
        let mut j = job.lock().unwrap();
        j.dest = None;
        j.erreur = None;
        j.etape = None;
    }
    let mut c = outils::commande(&outil.cmd);
    c.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut enfant = match c.spawn() {
        Ok(e) => e,
        Err(e) => {
            let mut j = job.lock().unwrap();
            j.etat = "error".into();
            j.erreur = Some(e.to_string());
            return;
        }
    };
    let out = enfant.stdout.take();
    let err = enfant.stderr.take();
    let proc = Arc::new(Mutex::new(enfant));
    job.lock().unwrap().proc = Some(proc.clone());

    let lire = |flux: Box<dyn Read + Send>, job: Arc<Mutex<Travail>>, est_err: bool| {
        std::thread::spawn(move || {
            let mut r = BufReader::new(flux);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                // yt-dlp separe parfois ses lignes par \r seul
                let mut b = [0u8; 1];
                let mut fin = false;
                loop {
                    match r.read(&mut b) {
                        Ok(1) => {
                            if b[0] == b'\n' || b[0] == b'\r' {
                                break;
                            }
                            buf.push(b[0]);
                        }
                        _ => {
                            fin = true;
                            break;
                        }
                    }
                }
                let ligne = String::from_utf8_lossy(&buf).trim().to_string();
                if !ligne.is_empty() {
                    ligne_recue(&job, &ligne, est_err);
                }
                if fin {
                    break;
                }
            }
        })
    };
    let t1 = out.map(|o| lire(Box::new(o), job.clone(), false));
    let t2 = err.map(|e| lire(Box::new(e), job.clone(), true));
    let code = loop {
        let st = proc.lock().unwrap().try_wait();
        match st {
            Ok(Some(s)) => break s.code().unwrap_or(-1),
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(_) => break -1,
        }
    };
    if let Some(t) = t1 {
        let _ = t.join();
    }
    if let Some(t) = t2 {
        let _ = t.join();
    }
    if job.lock().unwrap().etat == "cancelled" {
        return;
    }

    let dest = job.lock().unwrap().dest.clone();
    let mut fichier: Option<Value> = match dest {
        Some(d) if Path::new(&d).exists() => {
            let p = PathBuf::from(&d);
            let taille = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            Some(json!({ "path": p, "name": p.file_name().map(|n| n.to_string_lossy().into_owned()), "size": taille }))
        }
        _ => fichiers_depuis(&dir, debut, &avant, false)
            .into_iter()
            .max_by(|a, b| a.3.total_cmp(&b.3))
            .map(|(p, n, s, _)| json!({ "path": p, "name": n, "size": s })),
    };
    let mut renommes: HashMap<String, Value> = HashMap::new();
    let fichiers: Vec<Value> = fichiers_depuis(&dir, debut, &avant, true)
        .into_iter()
        .map(|(p, n, s, _)| {
            let f = json!({ "path": p, "name": n, "size": s });
            let r = renommer_avec_tags(f.clone(), compte);
            renommes.insert(f["path"].as_str().unwrap_or("").to_string(), r.clone());
            r
        })
        .collect();
    if let Some(f) = &fichier
        && let Some(r) = renommes.get(f["path"].as_str().unwrap_or(""))
    {
        fichier = Some(r.clone());
    }
    balayer_info_json(&dir, debut);

    let mut j = job.lock().unwrap();
    j.fichiers = fichiers;
    if j.compte && !j.fichiers.is_empty() {
        j.etat = "done".into();
        j.pourcent = 100.0;
        j.fichier = j.fichiers.last().cloned();
    } else if code == 0 && fichier.is_some() {
        j.etat = "done".into();
        j.pourcent = 100.0;
        j.fichier = fichier.clone();
        if j.fichiers.is_empty() {
            j.fichiers = vec![fichier.unwrap()];
        }
    } else {
        if j.erreur.is_none() {
            j.erreur = Some(if code == 0 {
                "fichier introuvable apres telechargement".into()
            } else {
                format!("yt-dlp a echoue (code {code})")
            });
        }
        let e = j.erreur.clone().unwrap_or_default();
        if essai < ATTENTES.len() && passager(&e) {
            let dans = ATTENTES[essai];
            j.pourcent = 0.0;
            j.etape = Some(format!("Le site a refuse ; nouvelle tentative dans {} s", dans / 1000));
            drop(j);
            let job2 = job.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(dans));
                if job2.lock().unwrap().etat == "cancelled" {
                    return;
                }
                lancer(job2, outil, args, dir, debut, avant, compte, ffmpeg, essai + 1);
            });
            return;
        }
        let cookies = j.cookies.clone();
        j.etat = "error".into();
        j.erreur = Some(expliquer(&e, j.compte, &cookies, ffmpeg));
    }
}

fn ligne_recue(job: &Arc<Mutex<Travail>>, ligne: &str, est_err: bool) {
    let mut j = job.lock().unwrap();
    j.journal.push(ligne.to_string());
    if j.journal.len() > 200 {
        j.journal.remove(0);
    }
    if let Some(i) = ligne.find('%') {
        let avant: String = ligne[..i].chars().rev().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        let n: String = avant.chars().rev().collect();
        if let Ok(v) = n.parse::<f64>() {
            j.pourcent = v.min(99.0);
        }
    }
    if let Some(d) = ligne.strip_prefix("[download] Destination: ") {
        j.dest = Some(d.trim().to_string());
    }
    if let Some(r) = ligne.strip_prefix("[download] ")
        && let Some(i) = r.find(" has already been downloaded")
    {
        j.dest = Some(r[..i].trim().to_string());
    }
    if ligne.starts_with("[info]")
        && j.titre.is_none()
        && let Some(i) = ligne.find(':')
    {
        let t = ligne[i + 1..].trim();
        if !t.is_empty() {
            j.titre = Some(t.to_string());
        }
    }
    if est_err && j.erreur.is_none() && ligne.to_uppercase().contains("ERROR") {
        j.erreur = Some(ligne.to_string());
    }
}

/// Vignette d'une video (premiere image nette), gardee en cache.
pub fn vignette(fichier: &Path, cache: &Path) -> Option<PathBuf> {
    if !a_ffmpeg() {
        return None;
    }
    let dir = cache.join(".vignettes");
    let _ = fs::create_dir_all(&dir);
    let m = fs::metadata(fichier).ok()?;
    let cle = outils::empreinte(
        &format!("{}|{}|{}", fichier.display(), m.len(), outils::ms(m.modified()).round()),
        16,
    );
    let dest = dir.join(format!("{cle}.jpg"));
    if dest.exists() {
        return Some(dest);
    }
    let f = fichier.to_string_lossy().into_owned();
    let d = dest.to_string_lossy().into_owned();
    let essai = |avec_saut: bool| {
        let mut a: Vec<&str> = vec!["-v", "error"];
        if avec_saut {
            a.extend(["-ss", "0.5"]);
        }
        a.extend(["-i", &f, "-frames:v", "1", "-vf", "scale=-2:96", "-q:v", "5", "-y", &d]);
        outils::executer("ffmpeg", &a, Duration::from_secs(15)).map(|(c, _)| c == 0).unwrap_or(false)
    };
    if (essai(true) && dest.exists()) || (essai(false) && dest.exists()) {
        Some(dest)
    } else {
        None
    }
}

pub fn statut(id: &str) -> Option<Value> {
    let j = TRAVAUX.lock().unwrap().get(id).cloned()?;
    let j = j.lock().unwrap();
    let n = j.journal.len();
    Some(json!({
        "id": j.id, "state": j.etat, "percent": j.pourcent, "title": j.titre,
        "etape": j.etape, "error": j.erreur, "file": j.fichier,
        "compte": j.compte, "attendus": j.attendus, "fichiers": j.fichiers,
        "cookies": j.cookies, "ffmpeg": j.ffmpeg,
        "log": j.journal[n.saturating_sub(6)..],
    }))
}

pub fn annuler(id: &str) -> bool {
    let Some(j) = TRAVAUX.lock().unwrap().get(id).cloned() else { return false };
    let mut j = j.lock().unwrap();
    j.etat = "cancelled".into();
    if let Some(p) = &j.proc {
        let _ = p.lock().unwrap().kill();
    }
    true
}
