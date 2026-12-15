// Boites de dialogue natives de Windows (ouvrir, enregistrer, dossier).
//
// Elles sont rattachees a la fenetre de CutLocal : elles s'ouvrent devant,
// et non plus derriere comme quand un PowerShell lointain les affichait.

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use rfd::FileDialog;
use std::num::NonZeroIsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

/// Fenetre principale (HWND), renseignee au demarrage.
pub static FENETRE: AtomicIsize = AtomicIsize::new(0);

struct Parent(isize);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let h = NonZeroIsize::new(self.0).ok_or(HandleError::Unavailable)?;
        let raw = RawWindowHandle::Win32(Win32WindowHandle::new(h));
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for Parent {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

fn base() -> FileDialog {
    let h = FENETRE.load(Ordering::Relaxed);
    let d = FileDialog::new();
    if h != 0 { d.set_parent(&Parent(h)) } else { d }
}

fn dossier_si_existe(d: FileDialog, dir: &str) -> FileDialog {
    if !dir.is_empty() && Path::new(dir).is_dir() { d.set_directory(dir) } else { d }
}

pub const EXT_VIDEO: &[&str] =
    &["mp4", "mov", "m4v", "mkv", "webm", "avi", "wmv", "mts", "m2ts", "mpg", "mpeg", "3gp", "flv"];
pub const EXT_AUDIO: &[&str] = &["mp3", "wav", "m4a", "aac", "flac", "ogg", "opus"];
pub const EXT_IMAGE: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];

pub fn ouvrir_fichiers(dir: &str) -> Vec<PathBuf> {
    let mut tous: Vec<&str> = Vec::new();
    tous.extend_from_slice(EXT_VIDEO);
    tous.extend_from_slice(EXT_AUDIO);
    tous.extend_from_slice(EXT_IMAGE);
    let d = base()
        .set_title("Importer des medias")
        .add_filter("Videos, sons et images", &tous)
        .add_filter("Videos", EXT_VIDEO)
        .add_filter("Audio", EXT_AUDIO)
        .add_filter("Images", EXT_IMAGE)
        .add_filter("Tous les fichiers", &["*"]);
    dossier_si_existe(d, dir).pick_files().unwrap_or_default()
}

pub fn enregistrer(nom: &str, dir: &str) -> Option<PathBuf> {
    let nom = if nom.is_empty() { "export.mp4" } else { nom };
    let dir = if dir.is_empty() || !Path::new(dir).is_dir() {
        bureau().to_string_lossy().into_owned()
    } else {
        dir.to_string()
    };
    let d = base()
        .set_title("Exporter la video")
        .add_filter("Video MP4", &["mp4"])
        .add_filter("Tous les fichiers", &["*"])
        .set_file_name(nom);
    let mut p = dossier_si_existe(d, &dir).save_file()?;
    if p.extension().is_none() {
        p.set_extension("mp4");
    }
    Some(p)
}

pub fn choisir_dossier() -> Option<PathBuf> {
    base().set_title("Choisir un dossier").pick_folder()
}

pub fn choisir_cookies() -> Option<PathBuf> {
    let tel = std::env::var("USERPROFILE").map(|h| format!("{h}\\Downloads")).unwrap_or_default();
    let d = base()
        .set_title("Choisir le fichier de cookies")
        .add_filter("Fichier de cookies", &["txt"])
        .add_filter("Tous les fichiers", &["*"]);
    dossier_si_existe(d, &tel).pick_file()
}

/// Chemin reel du Bureau (meme synchronise par OneDrive).
pub fn bureau() -> PathBuf {
    let home = std::env::var("USERPROFILE").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("C:\\"));
    let mut cands = vec![home.join("Desktop"), home.join("Bureau")];
    if let Ok(od) = std::env::var("OneDrive") {
        cands.push(PathBuf::from(&od).join("Desktop"));
        cands.push(PathBuf::from(&od).join("Bureau"));
    }
    cands.into_iter().find(|d| d.is_dir()).unwrap_or(home)
}
