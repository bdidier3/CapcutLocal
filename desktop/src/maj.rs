//! Mise a jour de CutLocal depuis GitHub (bouton « Mettre a jour »), comme
//! TicketTwirling.
//!
//! Chaque push sur GitHub construit CutLocal.exe et le publie en « Release »
//! (.github/workflows/publier.yml, version 2.0.<numero>). Toute l'application
//! tient dans CutLocal.exe : mettre a jour, c'est remplacer ce seul fichier.
//! Projets, cache, reglages et outils IA ne sont jamais touches.
//!
//! Etapes, chacune pouvant echouer sans rien casser :
//! 1. lire la derniere version publiee ;
//! 2. telecharger le nouvel exe a cote de l'actuel (`CutLocal.nouveau.exe`) ;
//! 3. le verifier : taille, empreinte SHA-256 donnee par GitHub, et qu'il
//!    demarre en annoncant la bonne version (`--version`) ;
//! 4. echanger les fichiers (l'actuel devient `CutLocal.ancien.exe`, remis en
//!    place si quoi que ce soit echoue), puis redemarrer sur la nouvelle.

use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use serde_json::{Value, json};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Depot GitHub ou sont publiees les versions.
pub const DEPOT: &str = "bdidier3/CapcutLocal";
/// Donnee par GitHub a la compilation (CUTLOCAL_VERSION), sinon celle de Cargo.toml.
pub const VERSION: &str = match option_env!("CUTLOCAL_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
const FICHIER: &str = "CutLocal.exe";
const SANS_FENETRE: u32 = 0x0800_0000;
const AIDE: &str = "Installer la derniere version de CutLocal (vos projets sont conserves)";

struct Publiee {
    version: String,
    notes: String,
    url: String,
    taille: u64,
    sha256: Option<String>,
}

/// Etat du bouton, lu par la page.
struct Bouton {
    texte: String,
    occupe: bool,
    dispo: bool,
    aide: String,
}

static BOUTON: Mutex<Option<Bouton>> = Mutex::new(None);
static EN_COURS: AtomicBool = AtomicBool::new(false);

fn regler(texte: &str, occupe: bool, dispo: bool, aide: &str) {
    *BOUTON.lock().unwrap() = Some(Bouton { texte: texte.into(), occupe, dispo, aide: aide.into() });
}

pub fn etat() -> Value {
    let b = BOUTON.lock().unwrap();
    match b.as_ref() {
        Some(b) => json!({ "texte": b.texte, "occupe": b.occupe, "dispo": b.dispo, "aide": b.aide, "version": VERSION }),
        None => json!({ "texte": "Mettre à jour", "occupe": false, "dispo": false, "aide": AIDE, "version": VERSION }),
    }
}

fn cache(programme: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(programme);
    c.creation_flags(SANS_FENETRE).stdin(Stdio::null());
    c
}

/// curl.exe est fourni par Windows 10 et 11.
fn curl() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32").join("curl.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("curl.exe"))
}

fn adresse_api() -> String {
    // CUTLOCAL_MAJ_API : autre adresse (tests)
    std::env::var("CUTLOCAL_MAJ_API").unwrap_or_else(|_| format!("https://api.github.com/repos/{DEPOT}/releases/latest"))
}

fn cle_version(v: &str) -> [u64; 3] {
    let mut k = [0u64; 3];
    for (i, p) in v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).take(3).enumerate() {
        k[i] = p.parse().unwrap_or(0);
    }
    k
}

fn plus_recente(distante: &str, locale: &str) -> bool {
    cle_version(distante) > cle_version(locale)
}

/// Derniere version publiee ; None si aucune.
fn derniere() -> Result<Option<Publiee>, String> {
    let out = cache(curl())
        .args(["-sS", "-L", "--max-time", "20", "-w", "\n%{http_code}"])
        .args(["-H", "Accept: application/vnd.github+json", "-H", "User-Agent: CutLocal"])
        .arg(adresse_api())
        .output()
        .map_err(|e| format!("curl introuvable : {e}"))?;
    let texte = String::from_utf8_lossy(&out.stdout);
    let (corps, code) = texte.rsplit_once('\n').unwrap_or(("", ""));
    match code.trim() {
        "200" => {}
        "404" => return Ok(None),
        "000" | "" => return Err(format!("pas de connexion a GitHub ({})", String::from_utf8_lossy(&out.stderr).trim())),
        autre => return Err(format!("GitHub a repondu {autre}")),
    }
    let j: Value = serde_json::from_str(corps).map_err(|e| format!("reponse de GitHub illisible : {e}"))?;
    let version = j["tag_name"].as_str().unwrap_or("").trim_start_matches(['v', 'V']).to_string();
    if version.is_empty() {
        return Err("version publiee sans numero".into());
    }
    let a = j["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(FICHIER))))
        .ok_or_else(|| format!("la version {version} publiee ne contient pas {FICHIER}"))?;
    Ok(Some(Publiee {
        version,
        notes: j["body"].as_str().unwrap_or("").trim().to_string(),
        url: a["browser_download_url"].as_str().unwrap_or("").to_string(),
        taille: a["size"].as_u64().unwrap_or(0),
        sha256: a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(|h| h.to_ascii_lowercase()),
    }))
}

fn voisin(exe: &Path, suffixe: &str) -> PathBuf {
    let base = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("CutLocal");
    exe.with_file_name(format!("{base}.{suffixe}.exe"))
}

/// Empreinte SHA-256 par certutil (fourni par Windows).
fn sha256(p: &Path) -> Result<String, String> {
    let o = cache("certutil").arg("-hashfile").arg(p).arg("SHA256").output().map_err(|e| e.to_string())?;
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(|l| l.trim().replace(' ', "").to_ascii_lowercase())
        .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| "empreinte illisible".into())
}

/// Lance `exe --version` (au plus 20 s) et renvoie ce qu'il annonce.
fn version_de(exe: &Path) -> Result<String, String> {
    let mut c = cache(exe).arg("--version").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let debut = Instant::now();
    while c.try_wait().map_err(|e| e.to_string())?.is_none() {
        if debut.elapsed() > Duration::from_secs(20) {
            let _ = c.kill();
            return Err("aucune reponse".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut s = String::new();
    if let Some(mut o) = c.stdout.take() {
        let _ = o.read_to_string(&mut s);
    }
    Ok(s.trim().to_string())
}

/// Telecharge et verifie le nouvel exe ; renvoie son chemin.
fn telecharger(p: &Publiee, avancement: &dyn Fn(u32)) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dest = voisin(&exe, "nouveau");
    let _ = std::fs::remove_file(&dest);
    let echec = |m: String| {
        let _ = std::fs::remove_file(&dest);
        Err(m)
    };
    let mut c = cache(curl())
        .args(["-sS", "-L", "-f", "--max-time", "900", "-H", "User-Agent: CutLocal", "-o"])
        .arg(&dest)
        .arg(&p.url)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl introuvable : {e}"))?;
    let st = loop {
        if let Some(st) = c.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if p.taille > 0 {
            let n = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
            avancement(((n * 100) / p.taille).min(99) as u32);
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    if !st.success() {
        let mut e = String::new();
        if let Some(mut s) = c.stderr.take() {
            let _ = s.read_to_string(&mut e);
        }
        return echec(format!("telechargement interrompu ({})", e.trim()));
    }
    avancement(100);
    // rien n'est remplace tant que tout n'est pas verifie
    let n = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    if p.taille > 0 && n != p.taille {
        return echec(format!("fichier incomplet ({n} octets au lieu de {})", p.taille));
    }
    let mut tete = [0u8; 2];
    if std::fs::File::open(&dest).and_then(|mut f| f.read_exact(&mut tete)).is_err() || &tete != b"MZ" {
        return echec("le fichier telecharge n'est pas un programme Windows".into());
    }
    if let Some(attendu) = &p.sha256 {
        if sha256(&dest)? != *attendu {
            return echec("empreinte SHA-256 differente de celle publiee : fichier abime".into());
        }
    }
    match version_de(&dest) {
        Ok(v) if v == p.version => Ok(dest),
        Ok(v) => echec(format!("le programme telecharge annonce la version « {v} » au lieu de {}", p.version)),
        Err(e) => echec(format!("le programme telecharge ne demarre pas : {e}")),
    }
}

/// Met le nouvel exe a la place de l'actuel puis le lance (il attend que
/// celui-ci soit ferme). Si quelque chose echoue, tout est remis en place.
fn installer_et_relancer(nouveau: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut ancien = voisin(&exe, "ancien");
    if ancien.exists() && std::fs::remove_file(&ancien).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        ancien = voisin(&exe, &format!("ancien-{t}"));
    }
    // Windows autorise a renommer un programme en cours d'execution
    std::fs::rename(&exe, &ancien).map_err(|e| format!("impossible de renommer le programme actuel : {e}"))?;
    if let Err(e) = std::fs::rename(nouveau, &exe) {
        let _ = std::fs::rename(&ancien, &exe);
        return Err(format!("impossible de mettre la nouvelle version en place : {e}"));
    }
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--apres-maj").collect();
    if let Err(e) = Command::new(&exe).args(&args).arg("--apres-maj").spawn() {
        let _ = std::fs::rename(&exe, nouveau);
        let _ = std::fs::rename(&ancien, &exe);
        return Err(format!("la nouvelle version ne se lance pas : {e}"));
    }
    Ok(())
}

/// Au demarrage : supprime l'ancienne version laissee par une mise a jour.
pub fn nettoyer() {
    let Ok(exe) = std::env::current_exe() else { return };
    let base = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("CutLocal").to_string();
    if let Some(Ok(rd)) = exe.parent().map(std::fs::read_dir) {
        for f in rd.flatten() {
            let n = f.file_name().to_string_lossy().to_string();
            if n.starts_with(&format!("{base}.ancien")) || n == format!("{base}.nouveau.exe") {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}

fn boite(texte: &str, niveau: MessageLevel, boutons: MessageButtons) -> bool {
    let r = MessageDialog::new().set_title("CutLocal").set_description(texte).set_level(niveau).set_buttons(boutons).show();
    matches!(r, MessageDialogResult::Ok | MessageDialogResult::Yes)
}

/// Verification discrete au demarrage : le bouton se colore s'il y a du nouveau.
pub fn verifier_au_demarrage() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(4));
        if let Ok(Some(p)) = derniere() {
            if plus_recente(&p.version, VERSION) && !EN_COURS.load(Ordering::SeqCst) {
                regler(
                    &format!("Mise à jour {} disponible", p.version),
                    false,
                    true,
                    &format!("Version installee : {VERSION}. Cliquez pour installer la version {}.", p.version),
                );
            }
        }
    });
}

/// Apres une mise a jour : la nouvelle version le dit.
pub fn annoncer() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(1500));
        boite(&format!("CutLocal a ete mis a jour (version {VERSION}).\n\nVos projets sont conserves."), MessageLevel::Info, MessageButtons::Ok);
    });
}

/// Le bouton « Mettre a jour » : tout se passe hors de la fenetre, qui reste utilisable.
pub fn lancer() -> Value {
    if EN_COURS.swap(true, Ordering::SeqCst) {
        return json!({ "ok": true });
    }
    std::thread::spawn(|| {
        let repos = |dispo: bool| {
            regler("Mettre à jour", false, dispo, AIDE);
            EN_COURS.store(false, Ordering::SeqCst);
        };
        regler("Recherche…", true, false, AIDE);
        let p = match derniere() {
            Err(e) => {
                boite(
                    &format!("Impossible de verifier les mises a jour.\n\n{e}\n\nVerifiez la connexion Internet. CutLocal continue de fonctionner normalement."),
                    MessageLevel::Error,
                    MessageButtons::Ok,
                );
                return repos(false);
            }
            Ok(Some(p)) if plus_recente(&p.version, VERSION) => p,
            Ok(_) => {
                boite(&format!("CutLocal est deja a jour (version {VERSION})."), MessageLevel::Info, MessageButtons::Ok);
                return repos(false);
            }
        };
        let notes = if p.notes.is_empty() {
            String::new()
        } else {
            let mut n: String = p.notes.chars().take(700).collect();
            if p.notes.chars().count() > 700 {
                n.push('…');
            }
            format!("Nouveautes :\n{n}\n\n")
        };
        if !boite(
            &format!(
                "Une nouvelle version est disponible : {} (vous avez la {VERSION}).\n\n{notes}\
                 Mettre a jour maintenant ? CutLocal redemarrera tout seul en quelques secondes.\n\n\
                 Vos projets, reglages et outils restent sur ce PC.",
                p.version
            ),
            MessageLevel::Info,
            MessageButtons::YesNo,
        ) {
            return repos(true);
        }
        let avancement = |n: u32| regler(&format!("Téléchargement… {n} %"), true, false, AIDE);
        let nouveau = match telecharger(&p, &avancement) {
            Ok(x) => x,
            Err(e) => {
                boite(&format!("La mise a jour n'a pas pu etre telechargee.\n\n{e}\n\nRien n'a ete modifie."), MessageLevel::Error, MessageButtons::Ok);
                return repos(true);
            }
        };
        regler("Installation…", true, false, AIDE);
        match installer_et_relancer(&nouveau) {
            // fermeture propre (projet enregistre), la nouvelle version prend le relais
            Ok(()) => {
                if let Some(r) = crate::REVEIL.get() {
                    let _ = r.lock().unwrap().send_event(Some(crate::QUITTER.into()));
                }
            }
            Err(e) => {
                let _ = std::fs::remove_file(&nouveau);
                boite(
                    &format!("La nouvelle version n'a pas pu etre installee.\n\n{e}\n\nLa version actuelle est conservee, rien n'a ete modifie."),
                    MessageLevel::Error,
                    MessageButtons::Ok,
                );
                repos(true);
            }
        }
    });
    json!({ "ok": true })
}

#[cfg(test)]
mod tests {
    use super::plus_recente;
    #[test]
    fn versions() {
        assert!(plus_recente("v2.0.1", "2.0.0"));
        assert!(plus_recente("2.0.10", "2.0.9"));
        assert!(!plus_recente("v2.0.0", "2.0.0"));
        assert!(!plus_recente("2.0.3", "2.1.0"));
    }
}
