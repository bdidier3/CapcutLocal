// Serveur local de CutLocal (traduction de server/server.js).
//
// Memes adresses, memes reponses : l'interface n'a pas a savoir qu'elle ne
// parle plus a Node. Chaque requete a son fil d'execution : une boite de
// dialogue ouverte ou un long telechargement ne bloquent jamais le reste.

use crate::{dialogues, dl, localiser, maj, mux, outils, proxy, stockage, tiktok, topaz, vlc, vlcauto, ytb};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, StatusCode};

mod interface {
    include!(concat!(env!("OUT_DIR"), "/interface.rs"));
}

type Rep = Response<Box<dyn Read + Send>>;

const MO: usize = 1024 * 1024;
const REC_MAGIC: u32 = 0xc0de_f00d;

pub struct Etat {
    pub jeton: String,
    pub cache: PathBuf,
    pub projets: PathBuf,
    /// pour le developpement : servir app/ depuis le disque plutot que l'embarque
    pub app_disque: Option<PathBuf>,
    sons: Mutex<(Vec<String>, HashMap<String, Arc<Son>>)>,
    sessions: Mutex<HashMap<String, Arc<Mutex<Session>>>>,
}

struct Son {
    tete: Arc<Vec<u8>>,
    chemin: PathBuf,
    taille: u64,
}

struct Session {
    mux: mux::Muxeur,
    tmp: PathBuf,
    final_: PathBuf,
    reste: Vec<u8>,
    echantillons: u64,
}

impl Etat {
    pub fn new(jeton: String, cache: PathBuf, projets: PathBuf, app_disque: Option<PathBuf>) -> Self {
        Etat {
            jeton,
            cache,
            projets,
            app_disque,
            sons: Mutex::new((Vec::new(), HashMap::new())),
            sessions: Mutex::new(HashMap::new()),
        }
    }
}

// ------------------------------------------------------------------ reponses

fn entete(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap()
}

fn reponse(code: u16, type_: &str, corps: Vec<u8>, extra: &[(&str, String)]) -> Rep {
    let n = corps.len();
    let mut h = vec![entete("Content-Type", type_), entete("Cache-Control", "no-store")];
    for (k, v) in extra {
        h.push(entete(k, v));
    }
    Response::new(StatusCode(code), h, Box::new(Cursor::new(corps)), Some(n), None)
}

fn json_rep(code: u16, v: Value) -> Rep {
    reponse(code, "application/json; charset=utf-8", serde_json::to_vec(&v).unwrap(), &[])
}

fn texte(code: u16, t: &str) -> Rep {
    reponse(code, "text/plain; charset=utf-8", t.as_bytes().to_vec(), &[])
}

fn type_mime(p: &str) -> &'static str {
    let ext = p.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "mts" | "m2ts" => "video/mp2t",
        "mpg" | "mpeg" => "video/mpeg",
        "3gp" => "video/3gpp",
        "flv" => "video/x-flv",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "opus" => "audio/ogg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => "application/octet-stream",
    }
}

fn est_media_connu(nom: &str) -> bool {
    type_mime(nom) != "application/octet-stream"
        && !nom.to_lowercase().ends_with(".html")
        && !nom.to_lowercase().ends_with(".js")
        && !nom.to_lowercase().ends_with(".css")
}

// --------------------------------------------------------------- requetes

fn lire_corps(req: &mut Request, limite: usize) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    let mut total = 0usize;
    let mut buf = vec![0u8; 256 * 1024];
    let mut trop = false;
    let r = req.as_reader();
    loop {
        let n = r.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total += n;
        if trop {
            continue; // on vide le reste sans le garder, pour pouvoir REPONDRE
        }
        if total > limite {
            trop = true;
            v = Vec::new();
            continue;
        }
        v.extend_from_slice(&buf[..n]);
    }
    if trop {
        return Err(format!(
            "corps trop volumineux ({} Mo, maximum {} Mo)",
            (total as f64 / MO as f64).round(),
            (limite as f64 / MO as f64).round()
        ));
    }
    Ok(v)
}

fn lire_json(req: &mut Request, limite: usize) -> Result<Value, String> {
    let b = lire_corps(req, limite)?;
    if b.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&b).map_err(|e| e.to_string())
}

fn vider_corps(req: &mut Request) {
    let _ = io::copy(req.as_reader(), &mut io::sink());
}

fn entete_req(req: &Request, nom: &str) -> Option<String> {
    req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(nom)).map(|h| h.value.as_str().to_string())
}

/// « bytes=a-b » -> (debut, fin) inclusifs, ou Err(()) si hors limites.
fn plage(range: Option<String>, total: u64) -> Option<Result<(u64, u64), ()>> {
    let r = range?;
    let r = r.trim().strip_prefix("bytes=")?;
    let (a, b) = r.split(',').next()?.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    let (debut, fin) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        (total.saturating_sub(n), total.saturating_sub(1))
    } else {
        let d: u64 = a.parse().ok()?;
        let f = if b.is_empty() { total.saturating_sub(1) } else { b.parse::<u64>().ok()?.min(total.saturating_sub(1)) };
        (d, f)
    };
    if total == 0 || debut > fin || debut >= total {
        return Some(Err(()));
    }
    Some(Ok((debut, fin)))
}

fn servir_fichier(req: &Request, p: &Path) -> Rep {
    let Ok(mut f) = File::open(p) else { return texte(404, "fichier introuvable") };
    let Ok(m) = f.metadata() else { return texte(404, "fichier introuvable") };
    if !m.is_file() {
        return texte(404, "pas un fichier");
    }
    let total = m.len();
    let type_ = type_mime(&p.to_string_lossy());
    match plage(entete_req(req, "Range"), total) {
        Some(Err(())) => reponse(416, type_, vec![], &[("Content-Range", format!("bytes */{total}"))]),
        Some(Ok((d, fin))) => {
            let n = fin - d + 1;
            if f.seek(SeekFrom::Start(d)).is_err() {
                return texte(500, "lecture impossible");
            }
            let h = vec![
                entete("Content-Type", type_),
                entete("Content-Range", &format!("bytes {d}-{fin}/{total}")),
                entete("Accept-Ranges", "bytes"),
                entete("Cache-Control", "no-store"),
            ];
            Response::new(StatusCode(206), h, Box::new(f.take(n)), Some(n as usize), None)
        }
        None => {
            let h = vec![
                entete("Content-Type", type_),
                entete("Accept-Ranges", "bytes"),
                entete("Cache-Control", "no-store"),
            ];
            Response::new(StatusCode(200), h, Box::new(f), Some(total as usize), None)
        }
    }
}

/// En-tete prepare par le navigateur, suivi du fichier d'origine lu sur place.
struct LecteurArc {
    d: Arc<Vec<u8>>,
    pos: usize,
    fin: usize,
}
impl Read for LecteurArc {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = (self.fin - self.pos).min(buf.len());
        buf[..n].copy_from_slice(&self.d[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn servir_son(req: &Request, s: &Son) -> Rep {
    let lt = s.tete.len() as u64;
    let total = lt + s.taille;
    let (debut, fin, code) = match plage(entete_req(req, "Range"), total) {
        Some(Err(())) => return reponse(416, "audio/mp4", vec![], &[("Content-Range", format!("bytes */{total}"))]),
        Some(Ok((d, f))) => (d, f, 206),
        None => (0, total - 1, 200),
    };
    let mut h = vec![
        entete("Content-Type", "audio/mp4"),
        entete("Accept-Ranges", "bytes"),
        entete("Cache-Control", "no-store"),
    ];
    if code == 206 {
        h.push(entete("Content-Range", &format!("bytes {debut}-{fin}/{total}")));
    }
    let mut lecteur: Box<dyn Read + Send> = Box::new(io::empty());
    if debut < lt {
        lecteur = Box::new(LecteurArc { d: s.tete.clone(), pos: debut as usize, fin: (fin + 1).min(lt) as usize });
    }
    if fin >= lt {
        let a = debut.saturating_sub(lt);
        let b = fin - lt;
        match File::open(&s.chemin).and_then(|mut f| f.seek(SeekFrom::Start(a)).map(|_| f)) {
            Ok(f) => lecteur = Box::new(lecteur.chain(f.take(b - a + 1))),
            Err(_) => return texte(404, "fichier introuvable"),
        }
    }
    Response::new(StatusCode(code), h, lecteur, Some((fin - debut + 1) as usize), None)
}

/// Chemins des fichiers deposes, donnes par WebView2 (voir main.rs).
static DEPOTS: std::sync::LazyLock<Mutex<HashMap<String, (std::time::Instant, Vec<String>)>>> =
    std::sync::LazyLock::new(Default::default);

pub fn deposer(id: &str, chemins: Vec<String>) {
    let mut d = DEPOTS.lock().unwrap();
    d.retain(|_, (t, _)| t.elapsed().as_secs() < 60);
    d.insert(id.chars().take(40).collect(), (std::time::Instant::now(), chemins));
}

fn topaz_meta(chemin: &str) -> Value {
    match topaz::analyser(chemin) {
        Ok(m) => {
            let a = topaz::auto(&m);
            let (w, h) = topaz::dimensions(&m, &a);
            json!({ "ok": true, "meta": m, "auto": a, "out_w": w, "out_h": h })
        }
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

fn index_html(e: &Etat) -> Vec<u8> {
    let brut = match &e.app_disque {
        Some(d) => fs::read(d.join("index.html")).unwrap_or_default(),
        None => interface::FICHIERS.iter().find(|(n, _)| *n == "index.html").map(|(_, d)| d.to_vec()).unwrap_or_default(),
    };
    String::from_utf8_lossy(&brut).replace("__TOKEN__", &e.jeton).into_bytes()
}

fn statique(e: &Etat, req: &Request, chemin: &str) -> Rep {
    let rel = outils::decoder(chemin.trim_start_matches('/'));
    let rel = if rel.is_empty() { "index.html".to_string() } else { rel };
    if rel.contains("..") {
        return texte(403, "interdit");
    }
    if let Some(d) = &e.app_disque {
        let p = d.join(&rel);
        if p.is_file() {
            return servir_fichier(req, &p);
        }
        return texte(404, "introuvable");
    }
    match interface::FICHIERS.iter().find(|(n, _)| *n == rel) {
        Some((n, d)) => reponse(200, type_mime(n), d.to_vec(), &[]),
        None => texte(404, "introuvable"),
    }
}

fn nom_propre(s: &str, defaut: &str) -> String {
    let n: String = s.chars().map(|c| if c.is_alphanumeric() || "_-. ".contains(c) { c } else { '_' }).collect();
    if n.is_empty() { defaut.to_string() } else { n }
}

fn nom_projet(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric() || "_-. ".contains(*c)).collect()
}

fn info_fichier(p: &Path) -> Option<Value> {
    let m = fs::metadata(p).ok()?;
    Some(json!({
        "path": p, "name": p.file_name()?.to_string_lossy(), "size": m.len(), "mtime": outils::ms(m.modified())
    }))
}

fn cle_valide(c: &str) -> bool {
    c.len() == 20 && c.chars().all(|x| x.is_ascii_hexdigit() && !x.is_ascii_uppercase())
}

// ------------------------------------------------------------------ export

fn export_debut(e: &Etat, cfg: &Value) -> Result<String, String> {
    let chemin = PathBuf::from(cfg["path"].as_str().ok_or("chemin de sortie manquant")?);
    let video = cfg.get("video").filter(|v| v.is_object()).map(|v| mux::ConfigVideo {
        codec: v["codec"].as_str().unwrap_or("avc").to_string(),
        largeur: v["width"].as_u64().unwrap_or(0) as u32,
        hauteur: v["height"].as_u64().unwrap_or(0) as u32,
        timescale: v["timescale"].as_u64().unwrap_or(90000) as u32,
        description: v["description"].as_str().map(outils::base64_decoder).unwrap_or_default(),
    });
    let audio = cfg.get("audio").filter(|v| v.is_object()).map(|a| mux::ConfigAudio {
        frequence: a["sampleRate"].as_u64().unwrap_or(48000) as u32,
        canaux: a["channels"].as_u64().unwrap_or(2) as u32,
        description: a["description"].as_str().map(outils::base64_decoder).unwrap_or_default(),
    });
    let tmp = PathBuf::from(format!("{}.part", chemin.display()));
    let m = mux::Muxeur::new(tmp.clone(), video, audio, outils::maintenant_ms() as u64).map_err(|e| e.to_string())?;
    let id = outils::jeton()[..16].to_string();
    let s = Session { mux: m, tmp, final_: chemin, reste: Vec::new(), echantillons: 0 };
    e.sessions.lock().unwrap().insert(id.clone(), Arc::new(Mutex::new(s)));
    Ok(id)
}

fn export_ajout(s: &mut Session, buf: Vec<u8>) -> Result<(), String> {
    let data = if s.reste.is_empty() {
        buf
    } else {
        let mut d = std::mem::take(&mut s.reste);
        d.extend_from_slice(&buf);
        d
    };
    let mut off = 0usize;
    let lire32 = |d: &[u8], o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
    while data.len() - off >= 16 {
        if lire32(&data, off) != REC_MAGIC {
            return Err("flux export desynchronise".into());
        }
        let piste = data[off + 4];
        let drapeaux = data[off + 5];
        let duree = lire32(&data, off + 8);
        let n = lire32(&data, off + 12) as usize;
        if data.len() - off - 16 < n {
            break;
        }
        let charge = &data[off + 16..off + 16 + n];
        if piste == 0 {
            s.mux.ajouter_video(charge, duree, drapeaux & 1 != 0)?;
        } else {
            s.mux.ajouter_audio(charge, duree)?;
        }
        s.echantillons += 1;
        off += 16 + n;
    }
    s.reste = data[off..].to_vec();
    Ok(())
}

// ------------------------------------------------------------------ routeur

pub fn traiter(e: &Etat, mut req: Request) {
    let url = req.url().to_string();
    let (chemin, requete) = url.split_once('?').unwrap_or((&url, ""));
    let chemin = chemin.to_string();
    let mut q: HashMap<String, String> = HashMap::new();
    for paire in requete.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = paire.split_once('=').unwrap_or((paire, ""));
        q.entry(outils::decoder(k)).or_insert_with(|| outils::decoder(v));
    }
    let rep = match router(e, &mut req, &chemin, &q) {
        Ok(r) => r,
        Err(m) => {
            outils::journal(&format!("[erreur] {chemin} : {m}"));
            json_rep(500, json!({ "error": m }))
        }
    };
    let rep = rep.with_header(entete("X-Content-Type-Options", "nosniff"));
    let _ = req.respond(rep);
}

fn router(e: &Etat, req: &mut Request, p: &str, q: &HashMap<String, String>) -> Result<Rep, String> {
    let qv = |k: &str| q.get(k).cloned().unwrap_or_default();
    let post = *req.method() == Method::Post;
    // une seconde instance demande a la premiere de se montrer (sans jeton :
    // la seule chose que l'on puisse faire ici, c'est ramener la fenetre)
    if p == "/api/montrer" {
        if let Some(r) = crate::REVEIL.get() {
            let o = qv("onglet");
            let o = crate::ONGLETS.contains(&o.as_str()).then_some(o);
            let _ = r.lock().unwrap().send_event(o);
        }
        return Ok(texte(200, "cutlocal-montre"));
    }
    let privilegie = p.starts_with("/api/") || p == "/media";
    if privilegie && qv("tk") != e.jeton {
        return Ok(texte(403, "jeton invalide"));
    }

    if p == "/" || p == "/index.html" {
        return Ok(reponse(200, "text/html; charset=utf-8", index_html(e), &[]));
    }
    if p == "/media" {
        let c = qv("p");
        if c.is_empty() {
            return Ok(texte(400, "parametre p manquant"));
        }
        return Ok(servir_fichier(req, Path::new(&c)));
    }

    match (p, post) {
        ("/api/ping", _) => Ok(json_rep(
            200,
            json!({ "ok": true, "version": 2, "tmp": std::env::temp_dir(), "cacheDir": e.cache, "sep": "\\", "bureau": true }),
        )),
        ("/api/cache", true) => {
            let n = nom_propre(&qv("name"), "cache.bin");
            Ok(json_rep(200, json!({ "path": e.cache.join(n) })))
        }
        ("/api/cache/clean", true) => {
            let mut n = 0;
            if let Ok(rd) = fs::read_dir(&e.cache) {
                for f in rd.flatten() {
                    if fs::remove_file(f.path()).is_ok() {
                        n += 1;
                    }
                }
            }
            Ok(json_rep(200, json!({ "removed": n })))
        }
        ("/api/cache/write", true) => {
            let n = nom_propre(&qv("name"), "file.bin");
            let corps = lire_corps(req, 128 * MO)?;
            let plein = e.cache.join(n);
            fs::write(&plein, &corps).map_err(|x| x.to_string())?;
            Ok(json_rep(200, json!({ "path": plein, "bytes": corps.len() })))
        }
        ("/api/import", true) => {
            let fichiers: Vec<Value> =
                dialogues::ouvrir_fichiers(&qv("dir")).iter().filter_map(|f| info_fichier(f)).collect();
            Ok(json_rep(200, json!({ "files": fichiers })))
        }
        ("/api/vlc/probe", _) => Ok(json_rep(200, vlc::joignable(&qv("url")))),
        ("/api/vlc/send", true) => {
            let b = lire_json(req, 64 * 1024)?;
            let (Some(chemin), Some(adr)) = (b["path"].as_str(), b["url"].as_str()) else {
                return Ok(json_rep(400, json!({ "ok": false, "error": "chemin ou adresse manquant" })));
            };
            let r = vlc::envoyer(chemin, adr);
            let code = if r["ok"].as_bool() == Some(true) { 200 } else { 502 };
            Ok(json_rep(code, r))
        }
        ("/api/desktop", _) => Ok(json_rep(200, json!({ "path": dialogues::bureau() }))),
        ("/api/savedialog", true) => {
            let n = q.get("name").cloned().unwrap_or_else(|| "export.mp4".into());
            Ok(json_rep(200, json!({ "path": dialogues::enregistrer(&n, &qv("dir")) })))
        }
        ("/api/folder", true) => Ok(json_rep(200, json!({ "path": dialogues::choisir_dossier() }))),
        ("/api/scan", _) => {
            let dir = qv("dir");
            let rd = match fs::read_dir(&dir) {
                Ok(r) => r,
                Err(x) => return Ok(json_rep(400, json!({ "error": x.to_string() }))),
            };
            let items: Vec<Value> = rd
                .flatten()
                .filter(|f| f.file_type().map(|t| t.is_file()).unwrap_or(false))
                .filter(|f| est_media_connu(&f.file_name().to_string_lossy()))
                .filter_map(|f| info_fichier(&f.path()))
                .collect();
            Ok(json_rep(200, json!({ "files": items })))
        }
        ("/api/occupe", _) => {
            localiser::signaler_occupe();
            Ok(json_rep(200, json!({ "ok": true })))
        }
        ("/api/localiser", true) => {
            let b = lire_json(req, 4 * MO)?;
            let voulus: Vec<(String, u64)> = b["fichiers"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|f| Some((f["name"].as_str()?.to_string(), f["size"].as_f64()? as u64)))
                        .filter(|(n, _)| !n.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let dossiers: Vec<String> = b["dossiers"]
                .as_array()
                .map(|a| a.iter().filter_map(|d| d.as_str().map(String::from)).collect())
                .unwrap_or_default();
            for d in &dossiers {
                localiser::memoriser(d);
            }
            Ok(json_rep(200, json!({ "trouves": localiser::localiser(&voulus, &dossiers) })))
        }
        ("/api/stats", true) => {
            let b = lire_json(req, 4 * MO)?;
            let mut out = serde_json::Map::new();
            for c in b["chemins"].as_array().cloned().unwrap_or_default() {
                let Some(c) = c.as_str() else { continue };
                let v = fs::metadata(c)
                    .map(|m| json!({ "size": m.len(), "mtime": outils::ms(m.modified()) }))
                    .unwrap_or(Value::Null);
                out.insert(c.to_string(), v);
            }
            Ok(json_rep(200, Value::Object(out)))
        }
        ("/api/son", true) => {
            let chemin = PathBuf::from(qv("p"));
            let Ok(m) = fs::metadata(&chemin) else {
                vider_corps(req);
                return Ok(json_rep(404, json!({ "error": "fichier introuvable" })));
            };
            let tete = lire_corps(req, 64 * MO)?;
            let id = outils::empreinte(&format!("{}|{}|{}", chemin.display(), m.len(), tete.len()), 20);
            let mut s = e.sons.lock().unwrap();
            if !s.1.contains_key(&id) {
                s.0.push(id.clone());
            }
            s.1.insert(id.clone(), Arc::new(Son { tete: Arc::new(tete), chemin, taille: m.len() }));
            if s.0.len() > 200 {
                let vieux = s.0.remove(0);
                s.1.remove(&vieux);
            }
            Ok(json_rep(200, json!({ "id": id })))
        }
        ("/api/son", false) => {
            let s = e.sons.lock().unwrap().1.get(&qv("id")).cloned();
            match s {
                Some(s) => Ok(servir_son(req, &s)),
                None => Ok(texte(404, "piste inconnue")),
            }
        }
        ("/api/stat", _) => Ok(json_rep(
            200,
            match fs::metadata(qv("p")) {
                Ok(m) => json!({ "size": m.len(), "mtime": outils::ms(m.modified()), "exists": true }),
                Err(_) => json!({ "exists": false }),
            },
        )),
        ("/api/reveal", true) => {
            outils::reveler(Path::new(&qv("p")));
            Ok(json_rep(200, json!({ "ok": true })))
        }
        ("/api/open", true) => {
            outils::ouvrir_cible(&qv("p"));
            Ok(json_rep(200, json!({ "ok": true })))
        }
        ("/api/dl/probe", _) => {
            let t = dl::detecter(qv("force") == "1");
            Ok(json_rep(
                200,
                json!({
                    "available": t.is_some(),
                    "version": t.as_ref().map(|o| o.version.clone()),
                    "via": t.as_ref().map(|o| std::iter::once(o.cmd.clone()).chain(o.args.clone()).collect::<Vec<_>>().join(" ")),
                }),
            ))
        }
        ("/api/stockage", _) => Ok(json_rep(200, stockage::etat(&e.cache))),
        ("/api/stockage/vider", true) => {
            let b = lire_json(req, 64 * 1024)?;
            let cles: Vec<String> = b["categories"]
                .as_array()
                .map(|a| a.iter().filter_map(|c| c.as_str().map(String::from)).collect())
                .unwrap_or_default();
            let mut r = stockage::vider(&e.cache, &cles);
            r["ok"] = json!(true);
            r["apres"] = stockage::etat(&e.cache);
            Ok(json_rep(200, r))
        }
        ("/api/pick", true) => Ok(json_rep(200, json!({ "path": dialogues::choisir_cookies() }))),
        ("/api/proxy/state", _) => {
            let cle = qv("cle");
            if !cle_valide(&cle) {
                return Ok(json_rep(400, json!({ "error": "cle invalide" })));
            }
            let mut v = proxy::etat(&e.cache, &cle);
            v["cle"] = json!(cle);
            Ok(json_rep(200, v))
        }
        ("/api/proxy/build", true) => {
            let cle = qv("cle");
            let avec_cle = |mut v: Value| {
                v["cle"] = json!(cle);
                v
            };
            if !dl::a_ffmpeg() {
                vider_corps(req);
                return Ok(json_rep(200, json!({ "indisponible": true })));
            }
            if !cle_valide(&cle) {
                vider_corps(req);
                return Ok(json_rep(400, json!({ "error": "cle invalide" })));
            }
            if proxy::existe(&e.cache, &cle) {
                vider_corps(req);
                return Ok(json_rep(200, json!({ "cle": cle, "etat": "pret", "pct": 100 })));
            }
            let Some(reservation) = proxy::reserver(&cle) else {
                vider_corps(req);
                return Ok(json_rep(200, avec_cle(proxy::etat(&e.cache, &cle))));
            };
            // le fichier n'existe que dans le navigateur : on le recoit en flux
            let nom = Path::new(&qv("name")).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let ext = Path::new(&nom).extension().map(|x| format!(".{}", x.to_string_lossy())).unwrap_or_default();
            let _ = fs::create_dir_all(proxy::dossier(&e.cache));
            let tmp = proxy::dossier(&e.cache).join(format!("{cle}.src{ext}"));
            let recu = File::create(&tmp).and_then(|mut f| io::copy(req.as_reader(), &mut f));
            if let Err(x) = recu {
                let _ = fs::remove_file(&tmp);
                return Ok(json_rep(500, json!({ "error": format!("reception impossible : {x}") })));
            }
            proxy::construire(tmp, e.cache.clone(), reservation);
            Ok(json_rep(200, avec_cle(proxy::etat(&e.cache, &cle))))
        }
        ("/api/proxy/file", _) => {
            let cle = qv("cle");
            if !cle_valide(&cle) {
                return Ok(texte(400, "cle invalide"));
            }
            let f = proxy::fichier_de(&e.cache, &cle);
            if !f.exists() {
                return Ok(texte(404, "apercu introuvable"));
            }
            stockage::toucher(&f);
            Ok(servir_fichier(req, &f))
        }
        ("/api/proxy/clear", true) => Ok(json_rep(200, json!({ "ok": true, "supprimes": proxy::vider(&e.cache) }))),
        ("/api/dl/start", true) => {
            let b = lire_json(req, 64 * 1024)?;
            let o = dl::Options {
                compte: b["compte"].as_bool().unwrap_or(false),
                nombre: b["nombre"].as_f64().or_else(|| b["nombre"].as_str().and_then(|s| s.parse().ok())).unwrap_or(10.0),
                cookies: b["cookies"].as_str().unwrap_or("").to_string(),
                cookie_fichier: b["cookieFichier"].as_str().unwrap_or("").to_string(),
            };
            let audio = b["mode"].as_str() == Some("audio");
            match dl::demarrer(b["url"].as_str().unwrap_or(""), audio, &e.cache, o) {
                Ok(id) => Ok(json_rep(200, json!({ "job": id }))),
                Err(m) => Ok(json_rep(400, json!({ "error": m }))),
            }
        }
        ("/api/dl/folder", _) => {
            let mut items: Vec<Value> = Vec::new();
            if let Ok(rd) = fs::read_dir(&e.cache) {
                for f in rd.flatten() {
                    let n = f.file_name().to_string_lossy().into_owned();
                    let l = n.to_lowercase();
                    let ok = ["mp4", "mov", "mkv", "webm", "m4a", "mp3", "wav", "jpg", "png"]
                        .iter()
                        .any(|x| l.ends_with(&format!(".{x}")));
                    if !ok {
                        continue;
                    }
                    if let Ok(m) = f.metadata() {
                        items.push(json!({ "name": n, "size": m.len(), "at": outils::ms(m.modified()) }));
                    }
                }
            }
            items.sort_by(|a, b| b["at"].as_f64().unwrap_or(0.0).total_cmp(&a["at"].as_f64().unwrap_or(0.0)));
            Ok(json_rep(200, json!({ "dir": e.cache, "items": items })))
        }
        ("/api/dl/thumb", _) => {
            let nom = qv("name");
            if nom.is_empty() || nom.contains(['/', '\\']) || nom.contains("..") {
                return Ok(json_rep(400, json!({ "error": "nom invalide" })));
            }
            match dl::vignette(&e.cache.join(&nom), &e.cache).and_then(|p| fs::read(p).ok()) {
                Some(d) => Ok(reponse(200, "image/jpeg", d, &[]).with_header(entete("Cache-Control", "private, max-age=86400"))),
                None => Ok(json_rep(404, json!({ "error": "pas de vignette" }))),
            }
        }
        ("/api/dl/open", true) => {
            outils::ouvrir_dossier(&e.cache);
            Ok(json_rep(200, json!({ "ok": true })))
        }
        ("/api/dl/remove", true) => {
            let b = lire_json(req, 64 * 1024)?;
            let mut n = 0;
            for nom in b["names"].as_array().cloned().unwrap_or_default() {
                // on ne sort JAMAIS du dossier de telechargement
                let Some(base) = nom.as_str().and_then(|s| Path::new(s).file_name().map(|x| x.to_owned())) else {
                    continue;
                };
                if fs::remove_file(e.cache.join(base)).is_ok() {
                    n += 1;
                }
            }
            Ok(json_rep(200, json!({ "ok": true, "supprimes": n })))
        }
        ("/api/dl/status", _) => match dl::statut(&qv("job")) {
            Some(v) => Ok(json_rep(200, v)),
            None => Ok(json_rep(404, json!({ "error": "travail inconnu" }))),
        },
        ("/api/dl/cancel", true) => Ok(json_rep(200, json!({ "ok": dl::annuler(&qv("job")) }))),
        ("/api/projects", _) => {
            let mut l: Vec<Value> = Vec::new();
            if let Ok(rd) = fs::read_dir(&e.projets) {
                for f in rd.flatten() {
                    let n = f.file_name().to_string_lossy().into_owned();
                    if let (Some(base), Ok(m)) = (n.strip_suffix(".json"), f.metadata()) {
                        l.push(json!({ "name": base, "mtime": outils::ms(m.modified()), "size": m.len() }));
                    }
                }
            }
            l.sort_by(|a, b| b["mtime"].as_f64().unwrap_or(0.0).total_cmp(&a["mtime"].as_f64().unwrap_or(0.0)));
            Ok(json_rep(200, json!({ "projects": l })))
        }
        ("/api/project", _) => {
            let m = req.method().clone();
            match m {
                Method::Get => {
                    let f = e.projets.join(format!("{}.json", nom_projet(&qv("name"))));
                    match fs::read(&f).ok().and_then(|d| serde_json::from_slice::<Value>(&d).ok()) {
                        Some(v) => Ok(json_rep(200, v)),
                        None => Ok(json_rep(404, json!({ "error": "projet introuvable" }))),
                    }
                }
                Method::Put => {
                    let mut n = nom_projet(&q.get("name").cloned().unwrap_or_else(|| "projet".into()));
                    if n.is_empty() {
                        n = "projet".into();
                    }
                    let corps = lire_corps(req, 64 * MO)?;
                    fs::write(e.projets.join(format!("{n}.json")), corps).map_err(|x| x.to_string())?;
                    Ok(json_rep(200, json!({ "ok": true, "name": n })))
                }
                Method::Delete => {
                    let _ = fs::remove_file(e.projets.join(format!("{}.json", nom_projet(&qv("name")))));
                    Ok(json_rep(200, json!({ "ok": true })))
                }
                _ => Ok(texte(405, "methode non geree")),
            }
        }
        ("/api/export/begin", true) => {
            let cfg = lire_json(req, MO)?;
            if cfg["path"].as_str().unwrap_or("").is_empty() {
                return Ok(json_rep(400, json!({ "error": "chemin de sortie manquant" })));
            }
            match export_debut(e, &cfg) {
                Ok(id) => Ok(json_rep(200, json!({ "session": id }))),
                Err(m) => Ok(json_rep(500, json!({ "error": m }))),
            }
        }
        ("/api/export/append", true) => {
            let Some(s) = e.sessions.lock().unwrap().get(&qv("s")).cloned() else {
                vider_corps(req);
                return Ok(json_rep(404, json!({ "error": "session inconnue" })));
            };
            let buf = lire_corps(req, 256 * MO)?;
            let mut s = s.lock().unwrap();
            if let Err(m) = export_ajout(&mut s, buf) {
                s.mux.abandonner();
                e.sessions.lock().unwrap().remove(&qv("s"));
                return Ok(json_rep(500, json!({ "error": m })));
            }
            Ok(json_rep(200, json!({ "bytes": s.mux.octets(), "samples": s.echantillons })))
        }
        ("/api/export/end", true) => {
            let Some(s) = e.sessions.lock().unwrap().get(&qv("s")).cloned() else {
                return Ok(json_rep(404, json!({ "error": "session inconnue" })));
            };
            let mut s = s.lock().unwrap();
            let octets = match s.mux.finaliser() {
                Ok(o) => o,
                Err(m) => return Ok(json_rep(500, json!({ "error": m }))),
            };
            if s.final_.exists() {
                let _ = fs::remove_file(&s.final_);
            }
            if let Err(x) = fs::rename(&s.tmp, &s.final_) {
                return Ok(json_rep(
                    200,
                    json!({ "bytes": octets, "path": s.tmp, "warning": format!("renommage impossible: {x}") }),
                ));
            }
            e.sessions.lock().unwrap().remove(&qv("s"));
            Ok(json_rep(200, json!({ "bytes": octets, "path": s.final_, "samples": s.echantillons })))
        }
        ("/api/export/abort", true) => {
            if let Some(s) = e.sessions.lock().unwrap().remove(&qv("s")) {
                s.lock().unwrap().mux.abandonner();
            }
            Ok(json_rep(200, json!({ "ok": true })))
        }
        // ---------------------------------------------------------- Topaz
        ("/api/topaz/choisir", true) => {
            let Some(f) = dialogues::ouvrir_fichiers(&qv("dir")).into_iter().next() else {
                return Ok(json_rep(200, json!({ "ok": false, "cancelled": true })));
            };
            let c = f.to_string_lossy().into_owned();
            Ok(json_rep(200, topaz_meta(&c)))
        }
        ("/api/chemins", _) => {
            let r = DEPOTS.lock().unwrap().remove(&qv("id"));
            Ok(json_rep(200, json!({ "pret": r.is_some(), "chemins": r.map(|x| x.1).unwrap_or_default() })))
        }
        ("/api/topaz/analyser", true) => Ok(json_rep(200, topaz_meta(&qv("p")))),
        ("/api/topaz/start", true) => {
            let b = lire_json(req, 64 * 1024)?;
            let chemin = b["path"].as_str().unwrap_or_default().to_string();
            let r = match topaz::demarrer(&chemin, Some(b["settings"].clone())) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "ok": false, "error": e }),
            };
            Ok(json_rep(200, r))
        }
        ("/api/topaz/status", _) => Ok(json_rep(200, topaz::etat())),
        ("/api/topaz/cancel", true) => {
            topaz::annuler();
            Ok(json_rep(200, json!({ "ok": true })))
        }
        ("/api/topaz/apercu", _) => match topaz::apercu(&qv("q")) {
            Some(f) => Ok(servir_fichier(req, &f)),
            None => Ok(texte(404, "introuvable")),
        },
        ("/api/topaz/dossier", true) => {
            let d = topaz::dossier_sortie();
            let _ = fs::create_dir_all(&d);
            outils::ouvrir_dossier(&d);
            Ok(json_rep(200, json!({ "ok": true })))
        }
        ("/api/topaz/info", _) => Ok(json_rep(
            200,
            json!({ "outils": topaz::outils_ia().is_some(), "sortie": topaz::dossier_sortie() }),
        )),
        // ---------------------------------------------------------- TikTok
        ("/api/tiktok/start", true) => {
            let b = lire_json(req, 16 * 1024)?;
            let r = match tiktok::demarrer(b["url"].as_str().unwrap_or(""), b["qualite"].as_str().unwrap_or("auto")) {
                Ok(id) => json!({ "ok": true, "id": id }),
                Err(e) => json!({ "ok": false, "error": e }),
            };
            Ok(json_rep(200, r))
        }
        ("/api/tiktok/liste", _) => Ok(json_rep(200, tiktok::liste())),
        ("/api/tiktok/cancel", true) => Ok(json_rep(200, json!({ "ok": tiktok::annuler(&qv("id")) }))),
        ("/api/tiktok/effacer", true) => {
            tiktok::effacer_terminees();
            Ok(json_rep(200, json!({ "ok": true })))
        }
        ("/api/tiktok/maj", true) => Ok(json_rep(200, tiktok::mettre_a_jour())),
        // ---------------------------------------------------------- VLC iPhone
        ("/api/vlcauto/etat", _) => Ok(json_rep(200, vlcauto::etat())),
        ("/api/vlcauto/regler", true) => {
            let b = lire_json(req, 16 * 1024)?;
            vlcauto::regler(&b);
            Ok(json_rep(200, vlcauto::etat()))
        }
        ("/api/vlcauto/ajouter", true) => {
            let f = dialogues::ouvrir_fichiers(&qv("dir"));
            Ok(json_rep(200, json!({ "ajoutes": vlcauto::ajouter(f) })))
        }
        ("/api/vlcauto/ajouter-chemins", true) => {
            let b = lire_json(req, 256 * 1024)?;
            let v: Vec<PathBuf> =
                b["paths"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(PathBuf::from)).collect()).unwrap_or_default();
            Ok(json_rep(200, json!({ "ajoutes": vlcauto::ajouter(v) })))
        }
        ("/api/vlcauto/vider", true) => {
            vlcauto::vider_file();
            Ok(json_rep(200, json!({ "ok": true })))
        }
        ("/api/vlcauto/tester", true) => Ok(json_rep(200, vlcauto::tester())),
        ("/api/vlcauto/rechercher", true) => Ok(json_rep(200, vlcauto::rechercher())),
        ("/api/vlcauto/dossier", true) => {
            if let Some(d) = dialogues::choisir_dossier() {
                vlcauto::regler(&json!({ "dossier": d }));
            }
            Ok(json_rep(200, vlcauto::etat()))
        }
        // ---------------------------------------------------------- AUTO_YTB
        ("/api/ytb/demarrer", true) => Ok(json_rep(200, ytb::demarrer())),
        ("/api/maj/etat", _) => Ok(json_rep(200, maj::etat())),
        ("/api/maj/lancer", true) => Ok(json_rep(200, maj::lancer())),
        ("/api/lien", true) => {
            // ouvrir une page web dans le navigateur par defaut (http/https seulement)
            let u = qv("u");
            if u.starts_with("https://") || u.starts_with("http://") {
                outils::ouvrir_cible(&u);
            }
            Ok(json_rep(200, json!({ "ok": true })))
        }
        _ if p.starts_with("/api/") => Ok(texte(404, "introuvable")),
        _ => Ok(statique(e, req, p)),
    }
}

/// Interrompt les exports en cours (fermeture de l'application).
pub fn tout_abandonner(e: &Etat) {
    topaz::annuler();
    tiktok::tout_annuler();
    ytb::arreter();
    for (_, s) in e.sessions.lock().unwrap().drain() {
        if let Ok(mut s) = s.lock() {
            s.mux.abandonner();
        }
    }
}
