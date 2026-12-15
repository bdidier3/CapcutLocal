// Partage par build.rs et installateur/build.rs : ecrit le .ico de CutLocal.
// (inclus avec include!, a cote d'un module « icone »)

/// Fichier .ico : images BMP 32 bits (BGRA, de bas en haut) + masque vide.
fn ecrire_ico(dest: &Path) {
    let tailles = [16u32, 24, 32, 48, 64, 128, 256];
    let mut images = Vec::new();
    for &t in &tailles {
        let rgba = icone::dessiner(t);
        let mut d = Vec::new();
        d.extend_from_slice(&40u32.to_le_bytes());
        d.extend_from_slice(&(t as i32).to_le_bytes());
        d.extend_from_slice(&((t * 2) as i32).to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&32u16.to_le_bytes());
        d.extend_from_slice(&[0u8; 24]);
        for y in (0..t).rev() {
            for x in 0..t {
                let i = ((y * t + x) * 4) as usize;
                d.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        let ligne_masque = (t.div_ceil(32) * 4) as usize;
        d.extend(std::iter::repeat_n(0u8, ligne_masque * t as usize));
        images.push((t, d));
    }
    let mut f = Vec::new();
    f.extend_from_slice(&0u16.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut decalage = 6 + 16 * images.len() as u32;
    for (t, d) in &images {
        let c = if *t >= 256 { 0 } else { *t as u8 };
        f.extend_from_slice(&[c, c, 0, 0]);
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&32u16.to_le_bytes());
        f.extend_from_slice(&(d.len() as u32).to_le_bytes());
        f.extend_from_slice(&decalage.to_le_bytes());
        decalage += d.len() as u32;
    }
    for (_, d) in &images {
        f.extend_from_slice(d);
    }
    fs::write(dest, f).unwrap();
}
