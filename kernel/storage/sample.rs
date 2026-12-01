//! The files every new Syllaslop disk starts with. Used by
//! `tools/mkdisk.rs` for the boot image and by the host tests.

use super::fat::{Disk, Fs};

const README: &[u8] = b"Welcome to SyllaslopOS!\r\n\r\nThis disk is a FAT32 volume. Open the Files program to look around:\r\n\r\n  Documents  notes and a to-do list you can edit\r\n  Music      sound for the Media Player\r\n  Sites      web pages Wander can open from disk (file:///Sites/index.html)\r\n  Pictures   photos for the Image Viewer (and your wallpaper)\r\n  Downloads  where Wander saves what you download\r\n\r\nEverything here can be edited, renamed by saving under a new name, or deleted.\r\n";

const TODO: &[u8] = b"# To do\n\n- [x] Boot\n- [x] Draw a desktop\n- [x] Talk to the network\n- [x] Read and write FAT32\n- [ ] Write the next great hobby OS feature\n";

const WELCOME: &[u8] = b"Notes\n=====\n\nThe Text Editor saves with the Save button (or F2).\nArrow keys move, Home and End jump along a line,\nPage Up and Page Down move by a screen.\n";

const SITE: &[u8] = b"<html><head><title>A page on the disk</title>\n<style>body{background:#fdf8ee} h1{color:#2a4f86} .note{background:#fff;border:1px solid #d8d0c0;padding:8px}</style></head>\n<body><h1>Hello from the disk</h1>\n<p class=note>This page was read from the FAT32 volume with a <code>file://</code> address.</p>\n<p><a href=\"about:home\">Wander's start page</a> | <a href=\"second.html\">Another disk page</a> | <a href=\"gallery.html\">Gallery</a></p></body></html>\n";

const GALLERY: &[u8] = b"<html><head><title>Gallery</title><style>body{background:#1d1d24;color:#e8e6df} h1{color:#f0c36b}</style></head>\n<body><h1>Gallery</h1><p>PNG and JPEG pictures from the disk, decoded by Wander.</p>\n<p><img src=\"/Pictures/High Tatras.png\" width=\"320\" alt=\"High Tatras\"> <img src=\"orion-small.png\" alt=\"Orion\"> <img src=\"/Pictures/High Tatras (JPEG).jpg\" width=\"200\" alt=\"High Tatras, as a JPEG\"></p>\n<p><img src=\"missing.png\" alt=\"a missing picture\"></p><p><a href=\"index.html\">Back</a></p></body></html>\n";

const SECOND: &[u8] = b"<html><head><title>Second page</title></head><body><h2>Relative links work</h2><p><a href=\"index.html\">Back to the first page</a></p></body></html>\n";

const BOOKMARKS: &[u8] = b"about:home Wander start page\nhttp://frogfind.com/ FrogFind\nhttp://68k.news/ 68k.news\nfile:///Sites/index.html A page on the disk\n";

/// A sine table-free tone: a few notes with soft attack and decay, as
/// 22050 Hz mono 16-bit PCM in a WAV container.
fn chime(notes: &[(u32, u32)]) -> std::vec::Vec<u8> {
    let rate = 22050u32;
    let mut pcm = std::vec::Vec::new();
    for &(freq, ms) in notes {
        let samples = rate * ms / 1000;
        for i in 0..samples {
            let t = i as f64 / rate as f64;
            let env = (1.0 - i as f64 / samples as f64).powf(2.0) * (i as f64 / 200.0).min(1.0);
            let f = freq as f64;
            let v = (2.0 * core::f64::consts::PI * f * t).sin() * 0.6
                + (2.0 * core::f64::consts::PI * f * 2.0 * t).sin() * 0.25
                + (2.0 * core::f64::consts::PI * f * 3.0 * t).sin() * 0.1;
            let s = (v * env * 12000.0) as i16;
            pcm.extend_from_slice(&s.to_le_bytes());
        }
    }
    let mut wav = std::vec::Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

pub fn populate<D: Disk>(fs: &mut Fs<D>) {
    let root = fs.root;
    let _ = fs.write_file(root, b"README.TXT", README);
    if let Ok(docs) = fs.mkdir(root, b"Documents") {
        let _ = fs.write_file(docs.cluster, b"To do.md", TODO);
        let _ = fs.write_file(docs.cluster, b"Welcome notes.txt", WELCOME);
    }
    if let Ok(music) = fs.mkdir(root, b"Music") {
        let c = [523, 659, 784, 1047, 784, 1047];
        let chime_notes: std::vec::Vec<(u32, u32)> = c.iter().map(|&f| (f, 260)).chain([(1319, 900)]).collect();
        let _ = fs.write_file(music.cluster, b"Syllaslop Chime.wav", &chime(&chime_notes));
        let _ = fs.write_file(music.cluster, b"Orbit Lounge.mod", include_bytes!("../../assets/music/Orbit Lounge.mod"));
        let arp: std::vec::Vec<(u32, u32)> = [262, 330, 392, 494, 587, 494, 392, 330]
            .iter()
            .cycle()
            .take(32)
            .map(|&f| (f, 180))
            .collect();
        let _ = fs.write_file(music.cluster, b"Night Arpeggio.wav", &chime(&arp));
    }
    if let Ok(sites) = fs.mkdir(root, b"Sites") {
        let _ = fs.write_file(sites.cluster, b"index.html", SITE);
        let _ = fs.write_file(sites.cluster, b"second.html", SECOND);
        let _ = fs.write_file(sites.cluster, b"gallery.html", GALLERY);
        let _ = fs.write_file(sites.cluster, b"orion-small.png", include_bytes!("../../assets/pictures/orion-small.png"));
    }
    if let Ok(pictures) = fs.mkdir(root, b"Pictures") {
        let _ = fs.write_file(pictures.cluster, b"Orion Nebula.png", include_bytes!("../../assets/pictures/Orion Nebula.png"));
        let _ = fs.write_file(pictures.cluster, b"High Tatras.png", include_bytes!("../../assets/pictures/High Tatras.png"));
        let _ = fs.write_file(pictures.cluster, b"High Tatras (JPEG).jpg", include_bytes!("../../assets/pictures/High Tatras (JPEG).jpg"));
    }
    let _ = fs.mkdir(root, b"Downloads");
    if let Ok(wander) = fs.mkdir(root, b"Wander") {
        let _ = fs.write_file(wander.cluster, b"bookmarks.txt", BOOKMARKS);
    }
}
