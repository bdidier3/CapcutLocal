// CutLocal-Setup.exe : installe CutLocal pour l'utilisateur courant, sans
// droits administrateur, a partir de ce seul fichier.
//
//   1. demande confirmation ;
//   2. ferme CutLocal s'il tourne, puis depose l'application et les outils
//      IA de Topaz dans %LOCALAPPDATA%\Programs\CutLocal ;
//   3. cree les raccourcis et l'entree de « Programmes et fonctionnalites »
//      (inscrire.ps1, le meme script que l'installation de developpement) ;
//   4. verifie ce que CutLocal attend de Windows (moteur web, ffmpeg, yt-dlp)
//      et propose d'installer ce qui manque avec winget.
//
// `--silencieux` : aucune question (installe, ne propose rien, ne lance pas).
#![windows_subsystem = "windows"]

use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

static CHARGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/charge.bin"));
const VERSION: &str = env!("VERSION_CUTLOCAL");
const TAILLE: &str = env!("TAILLE_INSTALLEE");
const SANS_FENETRE: u32 = 0x0800_0000;
const TITRE: &str = "Installation de CutLocal";

/// Question Oui / Non (OK / Annuler pour la toute premiere).
fn question(texte: &str, boutons: MessageButtons) -> bool {
    let r = MessageDialog::new()
        .set_title(TITRE)
        .set_description(texte)
        .set_level(MessageLevel::Info)
        .set_buttons(boutons)
        .show();
    matches!(r, MessageDialogResult::Ok | MessageDialogResult::Yes)
}

fn message(texte: &str, niveau: MessageLevel) {
    MessageDialog::new()
        .set_title(TITRE)
        .set_description(texte)
        .set_level(niveau)
        .set_buttons(MessageButtons::Ok)
        .show();
}

fn cache(programme: &str) -> Command {
    let mut c = Command::new(programme);
    c.creation_flags(SANS_FENETRE);
    c
}

/// Le programme est-il trouvable dans le PATH (celui du registre compris,
/// pour voir ce que winget vient d'installer) ?
fn present(programme: &str) -> bool {
    cache("where").arg(programme).output().map(|o| o.status.success()).unwrap_or(false)
        || cache("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "$env:Path = [Environment]::GetEnvironmentVariable('Path','User') + ';' + [Environment]::GetEnvironmentVariable('Path','Machine'); if (Get-Command {programme} -ErrorAction SilentlyContinue) {{ exit 0 }} else {{ exit 1 }}"
            ))
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
}

/// Moteur web de Windows (WebView2), livre avec Windows 11 et Edge.
fn webview2_present() -> bool {
    let id = r"Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    [
        format!(r"HKLM\SOFTWARE\WOW6432Node\{id}"),
        format!(r"HKLM\SOFTWARE\{id}"),
        format!(r"HKCU\Software\{id}"),
    ]
    .iter()
    .any(|cle| {
        cache("reg")
            .args(["query", cle, "/v", "pv"])
            .output()
            .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).contains("0.0.0.0"))
            .unwrap_or(false)
    })
}

fn deposer(dest: &Path) -> Result<(), String> {
    let brut = miniz_oxide::inflate::decompress_to_vec(CHARGE).map_err(|e| format!("archive abimee ({e:?})"))?;
    let mut i = 0usize;
    let lire = |i: &mut usize, n: usize| -> Result<&[u8], String> {
        let s = brut.get(*i..*i + n).ok_or("archive incomplete")?;
        *i += n;
        Ok(s)
    };
    while i < brut.len() {
        let n = u32::from_le_bytes(lire(&mut i, 4)?.try_into().unwrap()) as usize;
        let rel = String::from_utf8_lossy(lire(&mut i, n)?).into_owned();
        let t = u64::from_le_bytes(lire(&mut i, 8)?.try_into().unwrap()) as usize;
        let contenu = lire(&mut i, t)?;
        if rel.split('/').any(|p| p == ".." || p.is_empty()) {
            return Err(format!("chemin refuse : {rel}"));
        }
        let cible = dest.join(rel.replace('/', "\\"));
        if let Some(p) = cible.parent() {
            fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        fs::write(&cible, contenu).map_err(|e| format!("{}: {e}", cible.display()))?;
    }
    Ok(())
}

fn installer(dest: &Path) -> Result<(), String> {
    // l'application ne doit pas tourner pendant la copie
    let _ = cache("taskkill").args(["/IM", "CutLocal.exe", "/F"]).status();
    std::thread::sleep(std::time::Duration::from_millis(700));
    fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    deposer(dest)?;
    let ok = cache("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(dest.join("inscrire.ps1"))
        .arg("-Dossier")
        .arg(dest)
        .args(["-Version", VERSION])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = fs::remove_file(dest.join("inscrire.ps1"));
    if !ok {
        return Err("raccourcis et inscription dans Windows impossibles".into());
    }
    Ok(())
}

/// Installe un composant avec winget, dans une fenetre visible.
fn winget(id: &str) -> bool {
    Command::new("winget")
        .args(["install", "--id", id, "-e", "--source", "winget"])
        .args(["--accept-package-agreements", "--accept-source-agreements"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn main() {
    let silencieux = std::env::args().any(|a| a == "--silencieux");
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    let dest = local.join("Programs").join("CutLocal");
    let mo = TAILLE.parse::<u64>().unwrap_or(0) / (1024 * 1024);

    if !silencieux
        && !question(
            &format!(
                "Installer CutLocal {VERSION} sur cet ordinateur ?\n\n\
                 Montage video, Topaz, AUTO YTB, TikTok et VLC iPhone, dans une seule application.\n\n\
                 Dossier : {}\nPlace utilisee : {mo} Mo\n\nAucun droit administrateur n'est necessaire.",
                dest.display()
            ),
            MessageButtons::OkCancel,
        )
    {
        return;
    }

    if let Err(e) = installer(&dest) {
        if !silencieux {
            message(&format!("L'installation a echoue.\n\n{e}"), MessageLevel::Error);
        }
        std::process::exit(1);
    }
    if silencieux {
        return;
    }

    // Ce que CutLocal attend de Windows
    let manquants: Vec<(&str, &str, &str)> = [
        ("Moteur web Microsoft (WebView2)", "Microsoft.EdgeWebView2Runtime", "indispensable pour ouvrir CutLocal"),
        ("ffmpeg", "Gyan.FFmpeg", "lecture et export des videos, Topaz"),
        ("yt-dlp", "yt-dlp.yt-dlp", "telechargement des TikTok"),
    ]
    .into_iter()
    .filter(|(nom, _, _)| match *nom {
        "ffmpeg" => !present("ffmpeg"),
        "yt-dlp" => !present("yt-dlp"),
        _ => !webview2_present(),
    })
    .collect();

    let mut a_faire = Vec::new();
    if !manquants.is_empty() {
        let liste: String = manquants.iter().map(|(n, _, r)| format!("  •  {n} : {r}\n")).collect();
        if question(
            &format!(
                "CutLocal est installe.\n\nIl manque sur cet ordinateur :\n\n{liste}\n\
                 Les installer maintenant ? (gratuit, depuis le catalogue officiel de Windows ; \
                 une fenetre montre l'avancement)"
            ),
            MessageButtons::YesNo,
        ) {
            for (nom, id, _) in &manquants {
                if !winget(id) {
                    a_faire.push(*nom);
                }
            }
        } else {
            a_faire = manquants.iter().map(|(n, _, _)| *n).collect();
        }
    }

    let mut fin = String::from("CutLocal est pret.\n\nRaccourcis : Bureau et menu Demarrer.\nDesinstallation : Parametres > Applications, ou Programmes et fonctionnalites.");
    if !a_faire.is_empty() {
        fin.push_str(&format!("\n\nA installer plus tard : {}.\n(Relancez CutLocal-Setup.exe pour les proposer de nouveau.)", a_faire.join(", ")));
    }
    fin.push_str("\n\nAUTO YTB demande en plus son propre dossier (avec vos comptes), a copier depuis l'ancien ordinateur.");
    if question(&format!("{fin}\n\nOuvrir CutLocal maintenant ?"), MessageButtons::YesNo) {
        // par l'Explorateur : CutLocal voit le PATH a jour (ffmpeg, yt-dlp juste installes)
        let _ = Command::new("explorer.exe").arg(dest.join("CutLocal.exe")).spawn();
    }
}
