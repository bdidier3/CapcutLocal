// Petits outils partages : jeton, empreintes, decodage d'adresse, base64,
// lancement de programmes sans fenetre, ouverture avec l'application par defaut.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const PRIORITE_BASSE: u32 = 0x0000_4000; // BELOW_NORMAL_PRIORITY_CLASS

/// Jeton aleatoire de 32 caracteres hexadecimaux.
pub fn jeton() -> String {
    let mut s = String::new();
    for i in 0..2u64 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos());
        h.write_u32(std::process::id());
        s.push_str(&format!("{:016x}", h.finish()));
    }
    s
}

/// Empreinte stable (FNV-1a 64 bits, deux passes) rendue en hexadecimal.
pub fn empreinte(texte: &str, longueur: usize) -> String {
    let mut s = String::new();
    for graine in [0xcbf2_9ce4_8422_2325u64, 0x8422_2325_cbf2_9ce4u64] {
        let mut h = graine;
        for b in texte.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        s.push_str(&format!("{h:016x}"));
    }
    s.truncate(longueur);
    s
}

pub fn maintenant_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as f64
}

pub fn ms(t: std::io::Result<SystemTime>) -> f64 {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Decode un composant d'adresse (%xx et « + »), comme URLSearchParams.
pub fn decoder(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match h {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn base64_decoder(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut n) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((acc >> n) as u8);
            acc &= (1 << n) - 1;
        }
    }
    out
}

/// Commande sans fenetre de console (l'application n'en a pas).
pub fn commande(programme: &str) -> Command {
    let mut c = Command::new(programme);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c.stdin(Stdio::null());
    c
}

#[cfg(windows)]
pub fn avec_drapeaux(c: &mut Command, drapeaux: u32) {
    c.creation_flags(CREATE_NO_WINDOW | drapeaux);
}

/// Lance et attend, au plus `delai`. Renvoie (code, sortie standard).
pub fn executer(programme: &str, args: &[&str], delai: Duration) -> Option<(i32, String)> {
    let mut c = commande(programme);
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut enfant = c.spawn().ok()?;
    let mut sortie = enfant.stdout.take()?;
    let lecteur = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = std::io::Read::read_to_end(&mut sortie, &mut s);
        s
    });
    let debut = Instant::now();
    loop {
        match enfant.try_wait() {
            Ok(Some(st)) => {
                let s = lecteur.join().unwrap_or_default();
                return Some((st.code().unwrap_or(-1), String::from_utf8_lossy(&s).into_owned()));
            }
            Ok(None) if debut.elapsed() < delai => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = enfant.kill();
                let _ = enfant.wait();
                return None;
            }
        }
    }
}

#[cfg(windows)]
mod win {
    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn AllowSetForegroundWindow(pid: u32) -> i32;
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn ShellExecuteW(
            hwnd: isize,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
}

fn large(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Autorise la prochaine fenetre ouverte (Explorateur...) a passer devant.
pub fn ceder_premier_plan() {
    #[cfg(windows)]
    unsafe {
        win::AllowSetForegroundWindow(u32::MAX);
    }
}

/// Ouvre un fichier, un dossier ou une adresse avec l'application par defaut.
pub fn ouvrir_cible(cible: &str) -> bool {
    if cible.is_empty() {
        return false;
    }
    ceder_premier_plan();
    #[cfg(windows)]
    unsafe {
        let op = large("open");
        let f = large(cible);
        let r = win::ShellExecuteW(0, op.as_ptr(), f.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
        r > 32
    }
    #[cfg(not(windows))]
    {
        Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(cible).spawn().is_ok()
    }
}

/// Ouvre un dossier dans l'Explorateur.
pub fn ouvrir_dossier(dir: &Path) {
    ceder_premier_plan();
    let _ = Command::new("explorer.exe").arg(dir).spawn();
}

/// Ouvre le dossier d'un fichier, celui-ci deja selectionne.
pub fn reveler(cible: &Path) {
    ceder_premier_plan();
    #[cfg(windows)]
    {
        // explorer attend exactement : /select,"C:\chemin\fichier"
        let mut c = Command::new("explorer.exe");
        c.raw_arg(format!("/select,\"{}\"", cible.display()));
        let _ = c.spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(d) = cible.parent() {
            ouvrir_cible(&d.to_string_lossy());
        }
    }
}

/// Journal de l'application (erreurs), a cote des donnees.
pub fn journal(msg: &str) {
    use std::io::Write;
    if let Some(dir) = crate::DOSSIER_BASE.get() {
        let p = dir.join("cutlocal.log");
        // on repart de zero au-dela d'un Mo
        if std::fs::metadata(&p).map(|m| m.len() > 1_048_576).unwrap_or(false) {
            let _ = std::fs::remove_file(&p);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "[{}] {}", maintenant_ms() as u64 / 1000, msg);
        }
    }
}
