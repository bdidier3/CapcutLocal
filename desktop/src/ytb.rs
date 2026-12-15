// AUTO_YTB : son moteur (Python, comptes YouTube / Facebook, base SQLite)
// tourne en arriere-plan, sans fenetre, seulement quand on ouvre l'onglet.
// Son interface est affichee dans l'onglet et arretee a la fermeture de
// CutLocal.

use crate::outils;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const PORT: u16 = 8765;
static PROC: Mutex<Option<Child>> = Mutex::new(None);
static DEMARRAGE: Mutex<()> = Mutex::new(());

pub fn dossier() -> Option<PathBuf> {
    let d = crate::dialogues::bureau().join("Logiciel").join("AUTO_YTB");
    d.join("run.py").is_file().then_some(d)
}

/// Le serveur repond-il deja (lance par nous ou par LANCER.bat) ?
fn repond() -> bool {
    let adr = std::net::SocketAddr::from(([127, 0, 0, 1], PORT));
    let Ok(mut s) = TcpStream::connect_timeout(&adr, Duration::from_millis(300)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    if write!(s, "GET /api/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").is_err() {
        return false;
    }
    let mut b = [0u8; 16];
    s.read(&mut b).map(|n| n >= 12 && b.starts_with(b"HTTP/1.")).unwrap_or(false)
}

pub fn demarrer() -> Value {
    let _g = DEMARRAGE.lock().unwrap();
    if repond() {
        return json!({ "ok": true, "url": format!("http://127.0.0.1:{PORT}/") });
    }
    let Some(d) = dossier() else {
        return json!({ "ok": false, "error": "Dossier AUTO_YTB introuvable (Bureau\\Logiciel\\AUTO_YTB)" });
    };
    let py = d.join(".venv").join("Scripts").join("pythonw.exe");
    if !py.is_file() {
        return json!({ "ok": false, "error": "AUTO_YTB n'est pas installe : lancez une fois LANCER.bat" });
    }
    {
        let mut p = PROC.lock().unwrap();
        let vivant = p.as_mut().map(|c| matches!(c.try_wait(), Ok(None))).unwrap_or(false);
        if !vivant {
            let mut c = outils::commande(&py.to_string_lossy());
            // sans run.py : il ouvrirait le navigateur
            c.args(["-c", "import asyncio, run; asyncio.run(run.main())"])
                .current_dir(&d)
                .env("PYTHONIOENCODING", "utf-8")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            match c.spawn() {
                Ok(enfant) => *p = Some(enfant),
                Err(e) => return json!({ "ok": false, "error": format!("Demarrage impossible : {e}") }),
            }
        }
    }
    let debut = Instant::now();
    while debut.elapsed() < Duration::from_secs(25) {
        if repond() {
            return json!({ "ok": true, "url": format!("http://127.0.0.1:{PORT}/") });
        }
        let mort = PROC.lock().unwrap().as_mut().map(|c| !matches!(c.try_wait(), Ok(None))).unwrap_or(true);
        if mort {
            return json!({ "ok": false, "error": "Le moteur AUTO_YTB s'est arrete au demarrage (lancez LANCER.bat pour voir l'erreur)" });
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    json!({ "ok": false, "error": "AUTO_YTB ne repond pas" })
}

/// A la fermeture de CutLocal : arreter le moteur que nous avons lance.
pub fn arreter() {
    if let Some(mut c) = PROC.lock().unwrap().take() {
        // le python du venv relance le vrai python : arreter tout l'arbre
        let pid = c.id().to_string();
        let _ = outils::executer("taskkill", &["/T", "/F", "/PID", &pid], Duration::from_secs(5));
        let _ = c.kill();
        let _ = c.wait();
    }
}
