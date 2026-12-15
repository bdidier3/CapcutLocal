// Icone de CutLocal, dessinee par le programme lui-meme : un carre bleu aux
// coins arrondis et un triangle « lecture » blanc, le meme dessin que l'icone
// de l'onglet du navigateur (app/index.html). Partage entre build.rs (fichier
// .ico de l'executable) et la fenetre (icone de la barre des taches).

/// Image RGBA de `taille` x `taille` pixels.
pub fn dessiner(taille: u32) -> Vec<u8> {
    let t = taille as f32;
    let k = t / 32.0; // le dessin d'origine fait 32 unites de cote
    let rayon = 8.0 * k;
    let (ax, ay) = (12.0 * k, 9.5 * k);
    let (bx, by) = (12.0 * k, 22.5 * k);
    let (cx, cy) = (22.0 * k, 16.0 * k);
    let mut out = vec![0u8; (taille * taille * 4) as usize];
    const S: u32 = 4; // sur-echantillonnage 4x4 : bords lisses
    for y in 0..taille {
        for x in 0..taille {
            let (mut fond, mut blanc) = (0u32, 0u32);
            for sy in 0..S {
                for sx in 0..S {
                    let px = x as f32 + (sx as f32 + 0.5) / S as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / S as f32;
                    if !dans_carre_arrondi(px, py, t, rayon) {
                        continue;
                    }
                    fond += 1;
                    if dans_triangle(px, py, ax, ay, bx, by, cx, cy) {
                        blanc += 1;
                    }
                }
            }
            let n = (S * S) as f32;
            let a = fond as f32 / n;
            if a == 0.0 {
                continue;
            }
            let w = blanc as f32 / fond as f32;
            let i = ((y * taille + x) * 4) as usize;
            out[i] = (0x4f as f32 * (1.0 - w) + 255.0 * w) as u8;
            out[i + 1] = (0x7c as f32 * (1.0 - w) + 255.0 * w) as u8;
            out[i + 2] = (0xff as f32 * (1.0 - w) + 255.0 * w) as u8;
            out[i + 3] = (a * 255.0).round() as u8;
        }
    }
    out
}

fn dans_carre_arrondi(x: f32, y: f32, t: f32, r: f32) -> bool {
    let cx = x.clamp(r, t - r);
    let cy = y.clamp(r, t - r);
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= r * r
}

#[allow(clippy::too_many_arguments)]
fn dans_triangle(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> bool {
    let s = |x1: f32, y1: f32, x2: f32, y2: f32| (px - x2) * (y1 - y2) - (x1 - x2) * (py - y2);
    let d1 = s(ax, ay, bx, by);
    let d2 = s(bx, by, cx, cy);
    let d3 = s(cx, cy, ax, ay);
    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(neg && pos)
}
