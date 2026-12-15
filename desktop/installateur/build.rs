// Prepare CutLocal-Setup.exe : tout ce qu'il faut installer, compresse dans
// l'executable (CutLocal.exe, outils IA de Topaz, scripts d'inscription et de
// desinstallation), plus l'icone et le manifeste Windows.
//
// Format avant compression, pour chaque fichier :
//   u32 longueur du chemin | chemin (utf-8, avec /) | u64 taille | contenu

use std::fs;
use std::path::{Path, PathBuf};

#[allow(dead_code)]
mod icone {
    include!("../src/icone.rs");
}
include!("../ico.rs");

fn lister(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let mut e: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
    e.sort_by_key(|x| x.file_name());
    for x in e {
        let p = x.path();
        if p.is_dir() {
            lister(&p, base, out);
        } else {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.push((rel, p));
        }
    }
}

fn main() {
    let ici = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let desktop = ici.parent().unwrap().to_path_buf();
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    let exe = desktop.join("target").join("release").join("cutlocal.exe");
    let outils = desktop.join("outils");
    for p in [&exe, &outils, &desktop.join("inscrire.ps1"), &desktop.join("desinstaller.ps1"), &desktop.join("Cargo.toml")] {
        println!("cargo:rerun-if-changed={}", p.display());
    }
    if !exe.is_file() {
        panic!("Compilez d'abord CutLocal : cargo build --release -p cutlocal");
    }
    if !outils.join("realesrgan").is_dir() || !outils.join("rife").is_dir() {
        panic!("Outils IA introuvables dans desktop\\outils (realesrgan, rife)");
    }

    let mut fichiers = vec![
        ("CutLocal.exe".to_string(), exe.clone()),
        ("inscrire.ps1".to_string(), desktop.join("inscrire.ps1")),
        ("desinstaller.ps1".to_string(), desktop.join("desinstaller.ps1")),
    ];
    let mut o = Vec::new();
    lister(&outils, &desktop, &mut o);
    fichiers.extend(o);

    let mut brut = Vec::new();
    for (rel, p) in &fichiers {
        let d = fs::read(p).unwrap();
        brut.extend_from_slice(&(rel.len() as u32).to_le_bytes());
        brut.extend_from_slice(rel.as_bytes());
        brut.extend_from_slice(&(d.len() as u64).to_le_bytes());
        brut.extend_from_slice(&d);
    }
    let compresse = miniz_oxide::deflate::compress_to_vec(&brut, 9);
    fs::write(out.join("charge.bin"), &compresse).unwrap();
    println!("cargo:rustc-env=TAILLE_INSTALLEE={}", brut.len());

    // version de CutLocal (celle de desktop/Cargo.toml)
    let toml = fs::read_to_string(desktop.join("Cargo.toml")).unwrap();
    let version = toml
        .lines()
        .find_map(|l| l.strip_prefix("version = \"").map(|v| v.trim_end_matches('"').to_string()))
        .unwrap_or_else(|| "2.0.0".into());
    println!("cargo:rustc-env=VERSION_CUTLOCAL={version}");

    let ico = out.join("installation.ico");
    ecrire_ico(&ico);
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap());
    res.set("ProductName", "CutLocal");
    res.set("FileDescription", "Installation de CutLocal");
    res.set("ProductVersion", &version);
    // « asInvoker » : sans cela, Windows devine un installateur (nom en
    // « Setup ») et demande les droits administrateur, inutiles ici.
    res.set_manifest(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security>
  </trustInfo>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
  </windowsSettings></application>
</assembly>"#,
    );
    res.compile().unwrap();
}
