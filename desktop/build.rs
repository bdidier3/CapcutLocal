// Prepare deux choses avant la compilation :
//   1. l'interface (dossier app/) embarquee dans l'executable : un seul
//      fichier a distribuer, rien a decompresser ;
//   2. l'icone de l'executable (fichier .ico), dessinee par src/icone.rs.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[allow(dead_code)]
mod icone {
    include!("src/icone.rs");
}

fn lister(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let mut entrees: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
    entrees.sort_by_key(|e| e.file_name());
    for e in entrees {
        let p = e.path();
        if p.is_dir() {
            lister(&p, base, out);
        } else {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.push((rel, p));
        }
    }
}

include!("ico.rs");

fn main() {
    let manifeste = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let app = manifeste.join("..").join("app").canonicalize().expect("dossier app/ introuvable");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    println!("cargo:rerun-if-changed=../app");
    println!("cargo:rerun-if-changed=src/icone.rs");
    println!("cargo:rerun-if-changed=ico.rs");

    let mut fichiers = Vec::new();
    lister(&app, &app, &mut fichiers);
    let mut s = String::from("pub static FICHIERS: &[(&str, &[u8])] = &[\n");
    for (rel, p) in &fichiers {
        if rel == "selftest.html" || rel == "js/selftest.js" {
            continue;
        }
        let chemin = p.to_string_lossy().replace("\\\\?\\", "");
        s.push_str(&format!("    ({:?}, include_bytes!({:?})),\n", rel, chemin));
    }
    s.push_str("];\n");
    fs::File::create(out_dir.join("interface.rs")).unwrap().write_all(s.as_bytes()).unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ico = out_dir.join("cutlocal.ico");
        ecrire_ico(&ico);
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico.to_str().unwrap());
        res.set("ProductName", "CutLocal");
        res.set("FileDescription", "CutLocal");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icone de l'executable non integree : {e}");
        }
    }
}
