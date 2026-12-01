//! Build the SyllaslopOS data disk: a FAT32 image with the sample files,
//! made by the kernel's own FAT32 code so the two can never disagree.
//! Usage: mkdisk <output> [size in MiB, default 64]
#![allow(dead_code)]

#[path = "../kernel/storage/fat.rs"]
mod fat;
#[path = "../kernel/storage/sample.rs"]
mod sample;

struct Image(Vec<u8>);

impl fat::Disk for Image {
    fn read(&mut self, lba: u32, buf: &mut [u8; fat::SECTOR]) -> bool {
        let at = lba as usize * fat::SECTOR;
        self.0.get(at..at + fat::SECTOR).map(|s| buf.copy_from_slice(s)).is_some()
    }
    fn write(&mut self, lba: u32, buf: &[u8; fat::SECTOR]) -> bool {
        let at = lba as usize * fat::SECTOR;
        self.0.get_mut(at..at + fat::SECTOR).map(|s| s.copy_from_slice(buf)).is_some()
    }
    fn sectors(&self) -> u32 {
        (self.0.len() / fat::SECTOR) as u32
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let output = args.next().expect("usage: mkdisk <output> [MiB]");
    let mib: usize = args.next().map_or(64, |s| s.parse().expect("size in MiB"));
    let mut image = Image(vec![0; mib * 1024 * 1024]);
    assert!(fat::format(&mut image, b"SYLLASLOP"), "format failed");
    let mut fs = fat::Fs::mount(image).expect("mount failed");
    sample::populate(&mut fs);
    std::fs::write(&output, &fs.disk.0).expect("write failed");
    println!("{output}: {mib} MiB FAT32 with the sample files");
}
