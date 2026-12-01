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

/// Copy every file in `dir` into /bin on the volume, replacing old copies.
fn install(fs: &mut fat::Fs<Image>, dir: &str) -> usize {
    let root = fs.root;
    let bin = match fs.find(root, b"bin") {
        Ok(e) => e.cluster,
        Err(_) => fs.mkdir(root, b"bin").expect("mkdir /bin").cluster,
    };
    let mut names: Vec<_> = std::fs::read_dir(dir).expect("read the programs folder").flatten().collect();
    names.sort_by_key(|e| e.file_name());
    let mut n = 0;
    for e in names {
        let name = e.file_name().into_string().expect("program name");
        if !e.path().is_file() || name.contains('.') {
            continue;
        }
        let data = std::fs::read(e.path()).expect("read program");
        fs.write_file(bin, name.as_bytes(), &data).expect("write program");
        n += 1;
    }
    n
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // mkdisk --install <image> <programs folder>: add programs to an existing disk.
    if args.first().map(String::as_str) == Some("--install") {
        let (image, dir) = (&args[1], &args[2]);
        let disk = Image(std::fs::read(image).expect("read the disk image"));
        let mut fs = fat::Fs::mount(disk).expect("mount failed");
        let n = install(&mut fs, dir);
        std::fs::write(image, &fs.disk.0).expect("write failed");
        println!("{image}: installed {n} programs in /bin");
        return;
    }
    let output = args.first().expect("usage: mkdisk <output> [MiB] | mkdisk --install <image> <dir>").clone();
    let mib: usize = args.get(1).map_or(64, |s| s.parse().expect("size in MiB"));
    let mut image = Image(vec![0; mib * 1024 * 1024]);
    assert!(fat::format(&mut image, b"SYLLASLOP"), "format failed");
    let mut fs = fat::Fs::mount(image).expect("mount failed");
    sample::populate(&mut fs);
    std::fs::write(&output, &fs.disk.0).expect("write failed");
    println!("{output}: {mib} MiB FAT32 with the sample files");
}
