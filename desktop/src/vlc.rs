// Envoi d'un fichier vers VLC sur iPhone (« Partage via Wi-Fi »)
// (traduction de server/vlc.js). La cible est limitee au reseau local.

use serde_json::{Value, json};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Avancement de l'envoi en cours (octets envoyes / a envoyer).
pub static ENVOYES: AtomicU64 = AtomicU64::new(0);
pub static A_ENVOYER: AtomicU64 = AtomicU64::new(0);

const CHEMINS: &[&str] = &["/upload.json", "/upload", "/requests/upload.json"];
const CHAMPS: &[&str] = &["file", "files[]", "files"];

struct Cible {
    hote: String,
    port: u16,
    chemin: String,
}

fn cible_locale(brut: &str) -> Option<Cible> {
    let b = brut.trim();
    let reste = if let Some(r) = b.strip_prefix("http://").or_else(|| b.strip_prefix("HTTP://")) {
        r
    } else if b.to_lowercase().starts_with("https://") {
        return None; // VLC ne parle que http
    } else {
        b
    };
    let (autorite, chemin) = match reste.find('/') {
        Some(i) => (&reste[..i], &reste[i..]),
        None => (reste, "/"),
    };
    let (hote, port) = match autorite.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().ok()?),
        None => (autorite.to_string(), 80),
    };
    let h = hote.to_lowercase();
    let n: Vec<u32> = h.split('.').filter_map(|x| x.parse().ok()).collect();
    let ipv4 = n.len() == 4 && h.split('.').count() == 4;
    let prive = (ipv4
        && (n[0] == 10
            || (n[0] == 192 && n[1] == 168)
            || (n[0] == 172 && (16..=31).contains(&n[1]))
            || (n[0] == 169 && n[1] == 254)
            || h == "127.0.0.1"))
        || h == "localhost"
        || h.ends_with(".local");
    if !prive {
        return None;
    }
    Some(Cible { hote, port, chemin: chemin.to_string() })
}

fn connecter(c: &Cible, delai: Duration) -> Result<TcpStream, String> {
    let adr = (c.hote.as_str(), c.port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or("adresse introuvable")?;
    let s = TcpStream::connect_timeout(&adr, delai.min(Duration::from_secs(5))).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(delai));
    let _ = s.set_write_timeout(Some(delai));
    Ok(s)
}

fn code_reponse(s: &mut TcpStream) -> Result<(u16, String), String> {
    let mut r = BufReader::new(s);
    let mut ligne = String::new();
    r.read_line(&mut ligne).map_err(|e| e.to_string())?;
    let code = ligne.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or("reponse illisible")?;
    let mut corps = Vec::new();
    let _ = r.take(8000).read_to_end(&mut corps);
    Ok((code, String::from_utf8_lossy(&corps).into_owned()))
}

pub fn joignable(brut: &str) -> Value {
    let Some(c) = cible_locale(brut) else {
        return json!({ "ok": false, "error": "adresse hors du reseau local" });
    };
    let r = (|| -> Result<(u16, String), String> {
        let mut s = connecter(&c, Duration::from_millis(2500))?;
        write!(s, "GET / HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", c.hote).map_err(|e| e.to_string())?;
        code_reponse(&mut s)
    })();
    match r {
        Ok((code, txt)) => {
            let t = txt.to_lowercase();
            let vlc = t.contains("vlc") || t.contains("upload") || t.contains("wifi") || t.contains("wi-fi");
            json!({ "ok": true, "vlc": vlc, "code": code })
        }
        Err(e) => json!({ "ok": false, "error": if e.contains("timed out") || e.contains("delai") { "pas de reponse".to_string() } else { e } }),
    }
}

fn poster(c: &Cible, chemin: &str, champ: &str, fichier: &Path, nom: &str) -> Result<u16, String> {
    let limite = format!("----CutLocal{}", crate::outils::jeton());
    let tete = format!(
        "--{limite}\r\nContent-Disposition: form-data; name=\"{champ}\"; filename=\"{nom}\"\r\nContent-Type: video/mp4\r\n\r\n"
    );
    let pied = format!("\r\n--{limite}--\r\n");
    let taille = std::fs::metadata(fichier).map_err(|e| e.to_string())?.len();
    let total = tete.len() as u64 + taille + pied.len() as u64;
    let mut s = connecter(c, Duration::from_secs(600))?;
    let e = |e: std::io::Error| e.to_string();
    write!(
        s,
        "POST {chemin} HTTP/1.1\r\nHost: {}\r\nContent-Type: multipart/form-data; boundary={limite}\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n",
        c.hote
    )
    .map_err(e)?;
    s.write_all(tete.as_bytes()).map_err(e)?;
    let mut f = File::open(fichier).map_err(e)?;
    ENVOYES.store(0, Ordering::Relaxed);
    A_ENVOYER.store(taille, Ordering::Relaxed);
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(e)?;
        if n == 0 {
            break;
        }
        s.write_all(&buf[..n]).map_err(e)?;
        ENVOYES.fetch_add(n as u64, Ordering::Relaxed);
    }
    s.write_all(pied.as_bytes()).map_err(e)?;
    s.flush().map_err(e)?;
    Ok(code_reponse(&mut s)?.0)
}

pub fn envoyer(fichier: &str, brut: &str) -> Value {
    let Some(c) = cible_locale(brut) else {
        return json!({ "ok": false, "error": "adresse hors du reseau local" });
    };
    let p = Path::new(fichier);
    let Ok(m) = std::fs::metadata(p) else {
        return json!({ "ok": false, "error": "fichier illisible" });
    };
    let nom = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "video.mp4".into());
    let chemins: Vec<String> =
        if c.chemin != "/" { vec![c.chemin.clone()] } else { CHEMINS.iter().map(|s| s.to_string()).collect() };
    let mut essais = Vec::new();
    for ch in &chemins {
        for champ in CHAMPS {
            match poster(&c, ch, champ, p, &nom) {
                Ok(code) if (200..300).contains(&code) => {
                    return json!({ "ok": true, "via": format!("http://{}:{}{} (champ {})", c.hote, c.port, ch, champ), "taille": m.len() });
                }
                Ok(code) => essais.push(format!("{ch}/{champ}: HTTP {code}")),
                Err(e) => essais.push(format!("{ch}/{champ}: {e}")),
            }
        }
    }
    essais.truncate(4);
    json!({ "ok": false, "error": essais.join(" | ") })
}

/// Noms des fichiers deja presents dans VLC (liens de sa page d'accueil).
pub fn lister(brut: &str) -> Result<Vec<String>, String> {
    let c = cible_locale(brut).ok_or("adresse hors du reseau local")?;
    let mut s = connecter(&c, Duration::from_secs(4))?;
    write!(s, "GET / HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", c.hote).map_err(|e| e.to_string())?;
    let mut tout = Vec::new();
    let _ = s.take(4 << 20).read_to_end(&mut tout);
    let t = String::from_utf8_lossy(&tout);
    let mut noms: Vec<String> = Vec::new();
    for morceau in t.split("href=").skip(1) {
        let mut it = morceau.chars();
        let q = it.next().unwrap_or('"');
        if q != '"' && q != '\'' {
            continue;
        }
        let lien: String = it.take_while(|ch| *ch != q).collect();
        if lien.starts_with('?') || lien.starts_with('#') || lien.contains("://") {
            continue;
        }
        let chemin = lien.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
        let nom = crate::outils::decoder(chemin.rsplit('/').next().unwrap_or("")).replace("&amp;", "&");
        if nom.is_empty() || !nom.contains('.') || nom.ends_with(".css") || nom.ends_with(".js") || nom.ends_with(".png") || nom.ends_with(".ico") {
            continue;
        }
        if !noms.iter().any(|n| n.eq_ignore_ascii_case(&nom)) {
            noms.push(nom);
        }
    }
    Ok(noms)
}

/// Adresse IPv4 locale de ce PC (aucun paquet n'est envoye).
fn ip_locale() -> Option<std::net::Ipv4Addr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.168.1.1:80").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

/// Cherche VLC (partage Wi-Fi) sur le reseau local : ports 80 et 8080.
pub fn rechercher() -> Option<String> {
    let ip = ip_locale()?;
    let o = ip.octets();
    let trouve = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let hotes: Vec<u8> = (1..=254).filter(|h| *h != o[3]).collect();
    for lot in hotes.chunks(64) {
        let mut fils = Vec::new();
        for h in lot {
            let t = trouve.clone();
            let base = format!("{}.{}.{}.{}", o[0], o[1], o[2], h);
            fils.push(std::thread::spawn(move || {
                for port in [80u16, 8080] {
                    let adr: std::net::SocketAddr = format!("{base}:{port}").parse().unwrap();
                    let Ok(mut s) = TcpStream::connect_timeout(&adr, Duration::from_millis(350)) else { continue };
                    let _ = s.set_read_timeout(Some(Duration::from_millis(1200)));
                    if write!(s, "GET / HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n").is_err() {
                        continue;
                    }
                    if let Ok((_, txt)) = code_reponse(&mut s) {
                        let t2 = txt.to_lowercase();
                        if t2.contains("vlc") || t2.contains("upload") {
                            let url = if port == 80 { format!("http://{base}/") } else { format!("http://{base}:{port}/") };
                            *t.lock().unwrap() = Some(url);
                            return;
                        }
                    }
                }
            }));
        }
        for f in fils {
            let _ = f.join();
        }
        if trouve.lock().unwrap().is_some() {
            break;
        }
    }
    trouve.lock().unwrap().clone()
}
