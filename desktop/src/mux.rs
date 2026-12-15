// Muxeur MP4 (ISO BMFF) en flux, traduction fidele de server/mp4mux.js.
//
//   ftyp  -> ecrit tout de suite
//   mdat  -> taille 64 bits, les echantillons y sont ecrits au fil de l'eau
//   moov  -> construit a la fin depuis les tables accumulees
//
// On ne garde en memoire que quelques octets par echantillon.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;

fn u8s(v: &[u8]) -> Vec<u8> {
    v.to_vec()
}
fn u16b(v: u32) -> Vec<u8> {
    (v as u16).to_be_bytes().to_vec()
}
fn u32b(v: u32) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}
fn u64b(v: u64) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}
fn cc(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

fn boite(kind: &str, parts: &[&[u8]]) -> Vec<u8> {
    let corps: usize = parts.iter().map(|p| p.len()).sum();
    let mut b = Vec::with_capacity(corps + 8);
    b.extend_from_slice(&((corps + 8) as u32).to_be_bytes());
    b.extend_from_slice(kind.as_bytes());
    for p in parts {
        b.extend_from_slice(p);
    }
    b
}

fn boite_pleine(kind: &str, version: u8, flags: u32, parts: &[&[u8]]) -> Vec<u8> {
    let tete = [version, (flags >> 16) as u8, (flags >> 8) as u8, flags as u8];
    let mut tout: Vec<&[u8]> = vec![&tete];
    tout.extend_from_slice(parts);
    boite(kind, &tout)
}

fn matrice_unite() -> Vec<u8> {
    let mut m = Vec::new();
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        m.extend_from_slice(&v.to_be_bytes());
    }
    m
}

const MAC_EPOCH_OFFSET: u64 = 2_082_844_800;
const ASC_RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

fn asc_defaut(rate: u32, canaux: u32) -> Vec<u8> {
    let idx = ASC_RATES.iter().position(|&r| r == rate).unwrap_or(3) as u32;
    let ch = canaux.clamp(1, 7);
    let bits = (2u32 << 11) | (idx << 7) | (ch << 3);
    vec![(bits >> 8) as u8, bits as u8]
}

fn esds(asc: &[u8], rate: u32, canaux: u32) -> Vec<u8> {
    let dsi = if asc.is_empty() { asc_defaut(rate, canaux) } else { asc.to_vec() };
    let tag = |t: u8, p: &[u8]| -> Vec<u8> {
        let l = p.len() as u32;
        let mut v = vec![
            t,
            0x80 | ((l >> 21) & 0x7f) as u8,
            0x80 | ((l >> 14) & 0x7f) as u8,
            0x80 | ((l >> 7) & 0x7f) as u8,
            (l & 0x7f) as u8,
        ];
        v.extend_from_slice(p);
        v
    };
    let dec_specific = tag(0x05, &dsi);
    let mut dc = vec![0x40, 0x15, 0, 0, 0];
    dc.extend(u32b(0));
    dc.extend(u32b(0));
    dc.extend(dec_specific);
    let dec_config = tag(0x04, &dc);
    let sl = tag(0x06, &[0x02]);
    let mut es = u16b(1);
    es.push(0);
    es.extend(dec_config);
    es.extend(sl);
    let es = tag(0x03, &es);
    boite_pleine("esds", 0, 0, &[&es])
}

pub struct ConfigVideo {
    pub codec: String,
    pub largeur: u32,
    pub hauteur: u32,
    pub timescale: u32,
    pub description: Vec<u8>,
}

pub struct ConfigAudio {
    pub frequence: u32,
    pub canaux: u32,
    pub description: Vec<u8>,
}

struct Echantillon {
    taille: u32,
    duree: u32,
    sync: bool,
}

struct Bloc {
    offset: u64,
    nombre: u32,
    octets: u64,
}

struct Piste {
    id: u32,
    video: bool,
    timescale: u32,
    echantillons: Vec<Echantillon>,
    blocs: Vec<Bloc>,
    duree: u64,
}

impl Piste {
    fn ajouter(&mut self, offset: u64, taille: u32, duree: u32, sync: bool) {
        match self.blocs.last_mut() {
            Some(b) if b.offset + b.octets == offset => {
                b.nombre += 1;
                b.octets += taille as u64;
            }
            _ => self.blocs.push(Bloc { offset, nombre: 1, octets: taille as u64 }),
        }
        self.echantillons.push(Echantillon { taille, duree, sync });
        self.duree += duree as u64;
    }
}

pub struct Muxeur {
    pub chemin: PathBuf,
    f: Option<BufWriter<File>>,
    pos: u64,
    debut_mdat: u64,
    video: Option<(Piste, ConfigVideo)>,
    audio: Option<(Piste, ConfigAudio)>,
    creation_ms: u64,
}

impl Muxeur {
    pub fn new(
        chemin: PathBuf,
        video: Option<ConfigVideo>,
        audio: Option<ConfigAudio>,
        creation_ms: u64,
    ) -> std::io::Result<Self> {
        let f = BufWriter::with_capacity(4 << 20, File::create(&chemin)?);
        let mut id = 0;
        let video = video.map(|c| {
            id += 1;
            (Piste { id, video: true, timescale: c.timescale, echantillons: vec![], blocs: vec![], duree: 0 }, c)
        });
        let audio = audio.map(|c| {
            id += 1;
            (Piste { id, video: false, timescale: c.frequence, echantillons: vec![], blocs: vec![], duree: 0 }, c)
        });
        let mut m = Muxeur { chemin, f: Some(f), pos: 0, debut_mdat: 0, video, audio, creation_ms };
        m.entete()?;
        Ok(m)
    }

    fn ecrire(&mut self, b: &[u8]) -> std::io::Result<()> {
        self.f.as_mut().ok_or_else(|| std::io::Error::other("fichier ferme"))?.write_all(b)?;
        self.pos += b.len() as u64;
        Ok(())
    }

    fn entete(&mut self) -> std::io::Result<()> {
        let mut marques = vec!["isom", "iso2", "mp41", "mp42"];
        if let Some((_, c)) = &self.video {
            match c.codec.as_str() {
                "avc" => marques.push("avc1"),
                "hevc" => marques.push("hvc1"),
                "av1" => marques.push("av01"),
                _ => {}
            }
        }
        let mut corps = cc("isom");
        corps.extend(u32b(512));
        for m in &marques {
            corps.extend(cc(m));
        }
        let ftyp = boite("ftyp", &[&corps]);
        self.ecrire(&ftyp)?;
        self.debut_mdat = self.pos;
        let mut mdat = u32b(1);
        mdat.extend(cc("mdat"));
        mdat.extend(u64b(0));
        self.ecrire(&mdat)
    }

    pub fn ajouter_video(&mut self, data: &[u8], duree: u32, sync: bool) -> Result<(), String> {
        if self.video.is_none() {
            return Err("pas de piste video".into());
        }
        let off = self.pos;
        self.ecrire(data).map_err(|e| e.to_string())?;
        self.video.as_mut().unwrap().0.ajouter(off, data.len() as u32, duree, sync);
        Ok(())
    }

    pub fn ajouter_audio(&mut self, data: &[u8], duree: u32) -> Result<(), String> {
        if self.audio.is_none() {
            return Err("pas de piste audio".into());
        }
        let off = self.pos;
        self.ecrire(data).map_err(|e| e.to_string())?;
        self.audio.as_mut().unwrap().0.ajouter(off, data.len() as u32, duree, true);
        Ok(())
    }

    pub fn octets(&self) -> u64 {
        self.pos
    }

    pub fn finaliser(&mut self) -> Result<u64, String> {
        let moov = self.moov()?;
        let mut f = self.f.take().ok_or("deja ferme")?;
        let taille_mdat = self.pos - self.debut_mdat;
        let e = |e: std::io::Error| e.to_string();
        f.seek(SeekFrom::Start(self.debut_mdat + 8)).map_err(e)?;
        f.write_all(&taille_mdat.to_be_bytes()).map_err(e)?;
        f.seek(SeekFrom::Start(self.pos)).map_err(e)?;
        f.write_all(&moov).map_err(e)?;
        f.flush().map_err(e)?;
        self.pos += moov.len() as u64;
        Ok(self.pos)
    }

    pub fn abandonner(&mut self) {
        if self.f.take().is_some() {
            let _ = std::fs::remove_file(&self.chemin);
        }
    }

    fn moov(&self) -> Result<Vec<u8>, String> {
        const TS: u64 = 1000;
        let pistes: Vec<&Piste> = self
            .video
            .iter()
            .map(|(p, _)| p)
            .chain(self.audio.iter().map(|(p, _)| p))
            .collect();
        let mut plus_longue = 0f64;
        for p in &pistes {
            plus_longue = plus_longue.max(p.duree as f64 / p.timescale as f64);
        }
        let duree_film = (plus_longue * TS as f64).round() as u32;
        let cree = (self.creation_ms / 1000 + MAC_EPOCH_OFFSET) as u32;
        let mut corps = Vec::new();
        for v in [cree, cree, TS as u32, duree_film, 0x0001_0000] {
            corps.extend(u32b(v));
        }
        corps.extend(u16b(0x0100));
        corps.extend(u16b(0));
        corps.extend(u32b(0));
        corps.extend(u32b(0));
        corps.extend(matrice_unite());
        for _ in 0..6 {
            corps.extend(u32b(0));
        }
        corps.extend(u32b(pistes.len() as u32 + 1));
        let mvhd = boite_pleine("mvhd", 0, 0, &[&corps]);
        let mut traks = Vec::new();
        if let Some((p, c)) = &self.video {
            traks.push(self.trak(p, cree, TS, self.stsd_video(c)?, c.largeur, c.hauteur));
        }
        if let Some((p, c)) = &self.audio {
            traks.push(self.trak(p, cree, TS, self.stsd_audio(c), 0, 0));
        }
        let mut parts: Vec<&[u8]> = vec![&mvhd];
        for t in &traks {
            parts.push(t);
        }
        Ok(boite("moov", &parts))
    }

    fn trak(&self, t: &Piste, cree: u32, ts: u64, stsd: Vec<u8>, l: u32, h: u32) -> Vec<u8> {
        let duree_film = ((t.duree as f64 / t.timescale as f64) * ts as f64).round() as u32;
        let mut c = Vec::new();
        for v in [cree, cree, t.id, 0, duree_film, 0, 0] {
            c.extend(u32b(v));
        }
        c.extend(u16b(0));
        c.extend(u16b(0));
        c.extend(u16b(if t.video { 0 } else { 0x0100 }));
        c.extend(u16b(0));
        c.extend(matrice_unite());
        c.extend(u32b(l.wrapping_mul(65536)));
        c.extend(u32b(h.wrapping_mul(65536)));
        let tkhd = boite_pleine("tkhd", 0, 3, &[&c]);

        let mut m = Vec::new();
        for v in [cree, cree, t.timescale, t.duree as u32] {
            m.extend(u32b(v));
        }
        m.extend(u16b(0x55c4));
        m.extend(u16b(0));
        let mdhd = boite_pleine("mdhd", 0, 0, &[&m]);

        let mut hd = u32b(0);
        hd.extend(cc(if t.video { "vide" } else { "soun" }));
        hd.extend(u32b(0));
        hd.extend(u32b(0));
        hd.extend(u32b(0));
        hd.extend_from_slice(if t.video { b"VideoHandler\0" } else { b"SoundHandler\0" });
        let hdlr = boite_pleine("hdlr", 0, 0, &[&hd]);

        let url = boite_pleine("url ", 0, 1, &[]);
        let dref = boite_pleine("dref", 0, 0, &[&u32b(1), &url]);
        let dinf = boite("dinf", &[&dref]);
        let en_tete_media = if t.video {
            boite_pleine("vmhd", 0, 1, &[&[0u8; 8]])
        } else {
            boite_pleine("smhd", 0, 0, &[&[0u8; 4]])
        };
        let stbl = self.stbl(t, stsd);
        let minf = boite("minf", &[&en_tete_media, &dinf, &stbl]);
        let mdia = boite("mdia", &[&mdhd, &hdlr, &minf]);
        boite("trak", &[&tkhd, &mdia])
    }

    fn stsd_video(&self, c: &ConfigVideo) -> Result<Vec<u8>, String> {
        let (fmt, cfg) = match c.codec.as_str() {
            "avc" => ("avc1", "avcC"),
            "hevc" => ("hvc1", "hvcC"),
            "av1" => ("av01", "av1C"),
            "vp9" => ("vp09", "vpcC"),
            autre => return Err(format!("codec video non gere: {autre}")),
        };
        let cfg_box = boite(cfg, &[&c.description]);
        let mut pasp = u32b(1);
        pasp.extend(u32b(1));
        let pasp = boite("pasp", &[&pasp]);
        let mut e = u8s(&[0, 0, 0, 0, 0, 0]);
        e.extend(u16b(1));
        e.extend(u16b(0));
        e.extend(u16b(0));
        e.extend(u32b(0));
        e.extend(u32b(0));
        e.extend(u32b(0));
        e.extend(u16b(c.largeur));
        e.extend(u16b(c.hauteur));
        e.extend(u32b(0x0048_0000));
        e.extend(u32b(0x0048_0000));
        e.extend(u32b(0));
        e.extend(u16b(1));
        e.extend([0u8; 32]);
        e.extend(u16b(0x0018));
        e.extend(u16b(0xffff));
        e.extend(cfg_box);
        e.extend(pasp);
        let entree = boite(fmt, &[&e]);
        Ok(boite_pleine("stsd", 0, 0, &[&u32b(1), &entree]))
    }

    fn stsd_audio(&self, c: &ConfigAudio) -> Vec<u8> {
        let mut e = u8s(&[0, 0, 0, 0, 0, 0]);
        e.extend(u16b(1));
        e.extend(u16b(0));
        e.extend(u16b(0));
        e.extend(u32b(0));
        e.extend(u16b(c.canaux));
        e.extend(u16b(16));
        e.extend(u16b(0));
        e.extend(u16b(0));
        e.extend(u32b(c.frequence.min(65535) << 16));
        e.extend(esds(&c.description, c.frequence, c.canaux));
        let entree = boite("mp4a", &[&e]);
        boite_pleine("stsd", 0, 0, &[&u32b(1), &entree])
    }

    fn stbl(&self, t: &Piste, stsd: Vec<u8>) -> Vec<u8> {
        let n = t.echantillons.len();
        // stts : durees en series
        let mut stts: Vec<(u32, u32)> = Vec::new();
        for s in &t.echantillons {
            match stts.last_mut() {
                Some(r) if r.1 == s.duree => r.0 += 1,
                _ => stts.push((1, s.duree)),
            }
        }
        let mut b = u32b(stts.len() as u32);
        for (c, d) in &stts {
            b.extend(u32b(*c));
            b.extend(u32b(*d));
        }
        let stts_b = boite_pleine("stts", 0, 0, &[&b]);

        let uniforme = n > 0 && t.echantillons.iter().all(|s| s.taille == t.echantillons[0].taille);
        let mut b = Vec::new();
        if uniforme {
            b.extend(u32b(t.echantillons[0].taille));
            b.extend(u32b(n as u32));
        } else {
            b.extend(u32b(0));
            b.extend(u32b(n as u32));
            for s in &t.echantillons {
                b.extend(u32b(s.taille));
            }
        }
        let stsz_b = boite_pleine("stsz", 0, 0, &[&b]);

        let mut stsc: Vec<(u32, u32)> = Vec::new();
        for (i, c) in t.blocs.iter().enumerate() {
            if let Some(d) = stsc.last()
                && d.1 == c.nombre
            {
                continue;
            }
            stsc.push((i as u32 + 1, c.nombre));
        }
        let mut b = u32b(stsc.len() as u32);
        for (f, s) in &stsc {
            b.extend(u32b(*f));
            b.extend(u32b(*s));
            b.extend(u32b(1));
        }
        let stsc_b = boite_pleine("stsc", 0, 0, &[&b]);

        let mut b = u32b(t.blocs.len() as u32);
        for c in &t.blocs {
            b.extend(u64b(c.offset));
        }
        let co64_b = boite_pleine("co64", 0, 0, &[&b]);

        let mut parts: Vec<Vec<u8>> = vec![stsd, stts_b, stsc_b, stsz_b, co64_b];
        if !t.echantillons.iter().all(|s| s.sync) {
            let sync: Vec<u32> =
                t.echantillons.iter().enumerate().filter(|(_, s)| s.sync).map(|(i, _)| i as u32 + 1).collect();
            let mut b = u32b(sync.len() as u32);
            for v in sync {
                b.extend(u32b(v));
            }
            parts.push(boite_pleine("stss", 0, 0, &[&b]));
        }
        let refs: Vec<&[u8]> = parts.iter().map(|p| p.as_slice()).collect();
        boite("stbl", &refs)
    }
}

impl Drop for Muxeur {
    fn drop(&mut self) {
        // fermeture sans finalisation : fichier incomplet, on le retire
        self.abandonner();
    }
}
