//! Storage: the FAT32 volume on the first IDE disk. Programs reach it
//! through `with_fs`, which hands out the one mounted volume.
//!
//! On the host there is no disk; each test thread gets a RAM disk
//! formatted and filled with the same sample files the boot image has.

pub mod fat;
#[cfg(not(target_os = "none"))]
pub mod sample;
#[cfg(target_os = "none")]
mod ata;

pub use fat::{Entry, Error, NAME_MAX};

#[cfg(target_os = "none")]
pub type Volume = fat::Fs<ata::Ata>;
#[cfg(not(target_os = "none"))]
pub type Volume = fat::Fs<RamDisk>;

/// Join `dir` and `name` into `out` as a path; returns its length.
pub fn join(dir: &[u8], name: &[u8], out: &mut [u8]) -> usize {
    let mut n = 0;
    let mut put = |bytes: &[u8], n: &mut usize| {
        for &b in bytes {
            if *n < out.len() {
                out[*n] = b;
                *n += 1;
            }
        }
    };
    put(dir, &mut n);
    if !dir.ends_with(b"/") {
        put(b"/", &mut n);
    }
    put(name, &mut n);
    n
}

/// The folder part of `path` (`/a/b.txt` gives `/a`, `/x` gives `/`).
pub fn parent(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/') {
        Some(0) | None => b"/",
        Some(i) => &path[..i],
    }
}

#[cfg(target_os = "none")]
pub fn with_fs<T>(f: impl FnOnce(&mut Volume) -> T) -> Option<T> {
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicU8, Ordering};
    struct Cell(UnsafeCell<Option<Volume>>);
    // SAFETY: STATE serialises access on the single desktop CPU.
    unsafe impl Sync for Cell {}
    static FS: Cell = Cell(UnsafeCell::new(None));
    /// 0 unmounted, 1 busy, 2 ready, 3 absent.
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {
            let fs = ata::Ata::probe().and_then(fat::Fs::mount);
            let ok = fs.is_some();
            // SAFETY: STATE is 1, so nobody else is looking.
            unsafe { *FS.0.get() = fs };
            STATE.store(if ok { 2 } else { 3 }, Ordering::Release);
            if !ok {
                return None;
            }
        }
        Err(2) => {}
        Err(_) => return None,
    }
    if STATE.compare_exchange(2, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return None;
    }
    // SAFETY: STATE went from 2 to 1 here, so this is the only access.
    let result = unsafe { (*FS.0.get()).as_mut().map(f) };
    STATE.store(2, Ordering::Release);
    result
}

#[cfg(not(target_os = "none"))]
pub struct RamDisk(pub std::vec::Vec<u8>);

#[cfg(not(target_os = "none"))]
impl fat::Disk for RamDisk {
    fn read(&mut self, lba: u32, buf: &mut [u8; fat::SECTOR]) -> bool {
        let at = lba as usize * fat::SECTOR;
        match self.0.get(at..at + fat::SECTOR) {
            Some(s) => {
                buf.copy_from_slice(s);
                true
            }
            None => false,
        }
    }
    fn write(&mut self, lba: u32, buf: &[u8; fat::SECTOR]) -> bool {
        let at = lba as usize * fat::SECTOR;
        match self.0.get_mut(at..at + fat::SECTOR) {
            Some(s) => {
                s.copy_from_slice(buf);
                true
            }
            None => false,
        }
    }
    fn sectors(&self) -> u32 {
        (self.0.len() / fat::SECTOR) as u32
    }
}

#[cfg(not(target_os = "none"))]
pub fn with_fs<T>(f: impl FnOnce(&mut Volume) -> T) -> Option<T> {
    use std::cell::RefCell;
    std::thread_local! {
        static FS: RefCell<Option<Volume>> = const { RefCell::new(None) };
    }
    FS.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let mut disk = RamDisk(std::vec![0u8; 24 * 1024 * 1024]);
            fat::format(&mut disk, b"SYLLASLOP");
            let mut fs = fat::Fs::mount(disk)?;
            sample::populate(&mut fs);
            *slot = Some(fs);
        }
        slot.as_mut().map(f)
    })
}

#[cfg(test)]
mod tests {
    use super::fat::*;
    use super::*;

    fn fresh() -> Fs<RamDisk> {
        let mut disk = RamDisk(std::vec![0u8; 16 * 1024 * 1024]);
        assert!(format(&mut disk, b"TEST"));
        Fs::mount(disk).unwrap()
    }

    #[test]
    fn files_round_trip_with_long_and_short_names() {
        let mut fs = fresh();
        let root = fs.root;
        let big: std::vec::Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        fs.write_file(root, b"README.TXT", b"hello").unwrap();
        fs.write_file(root, b"A rather long file name.markdown", &big).unwrap();
        let e = fs.open(b"/a RATHER long FILE name.markdown").unwrap();
        assert_eq!(e.name(), b"A rather long file name.markdown");
        assert_eq!(e.size, 5000);
        let mut buf = std::vec![0u8; 6000];
        assert_eq!(fs.read(&e, 0, &mut buf).unwrap(), 5000);
        assert_eq!(&buf[..5000], &big[..]);
        assert_eq!(fs.read(&e, 4990, &mut buf[..20]).unwrap(), 10);
        assert_eq!(&buf[..10], &big[4990..]);
        let short = fs.open(b"/readme.txt").unwrap();
        assert_eq!(short.name(), b"README.TXT");
        // Overwrite frees the old clusters.
        let free = fs.free_bytes();
        fs.write_file(root, b"A rather long file name.markdown", b"tiny").unwrap();
        assert!(fs.free_bytes() > free);
        assert_eq!(fs.open(b"/A rather long file name.markdown").unwrap().size, 4);
    }

    #[test]
    fn folders_nest_list_and_delete() {
        let mut fs = fresh();
        let root = fs.root;
        let docs = fs.mkdir(root, b"Documents").unwrap();
        fs.mkdir(root, b"Music").unwrap();
        for i in 0..40u8 {
            let name = std::format!("note number {i:02}.txt");
            fs.write_file(docs.cluster, name.as_bytes(), &[b'x'; 700]).unwrap();
        }
        let mut out = [fs.root_entry(); 64];
        let n = fs.list(docs.cluster, &mut out).unwrap();
        assert_eq!(n, 40);
        assert_eq!(out[0].name(), b"note number 00.txt");
        assert_eq!(out[39].name(), b"note number 39.txt");
        let n = fs.list(root, &mut out).unwrap();
        assert_eq!((n, out[0].name(), out[1].name()), (2, &b"Documents"[..], &b"Music"[..]));
        assert_eq!(fs.remove(&docs), Err(Error::NotEmpty));
        for i in 0..40u8 {
            let e = fs.open(std::format!("/Documents/note number {i:02}.txt").as_bytes()).unwrap();
            fs.remove(&e).unwrap();
        }
        let folder = fs.open(b"/Documents").unwrap();
        fs.remove(&folder).unwrap();
        assert!(matches!(fs.open(b"/Documents"), Err(Error::NotFound)));
        assert!(fs.write_file(root, b"bad/name", b"").is_err());
        assert_eq!(fs.mkdir(root, b"Music").unwrap_err(), Error::Exists);
    }

    #[test]
    fn rename_moves_and_atomically_replaces_files() {
        let mut fs = fresh();
        let root = fs.root_entry().cluster;
        let a = fs.write_file(root, b"draft.txt", b"new-version").unwrap();
        let _ = fs.write_file(root, b"target.txt", b"old-version").unwrap();
        // Atomic replace of target.txt with draft.txt
        let replaced = fs.rename(&a, root, b"target.txt").unwrap();
        assert!(fs.find(root, b"draft.txt").is_err());
        let mut buf = [0u8; 32];
        let n = fs.read(&replaced, 0, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"new-version");
        // Simple rename to a new name
        let renamed = fs.rename(&replaced, root, b"final.txt").unwrap();
        assert!(fs.find(root, b"target.txt").is_err());
        let n2 = fs.read(&renamed, 0, &mut buf).unwrap();
        assert_eq!(&buf[..n2], b"new-version");
    }

    #[test]
    fn the_sample_volume_has_its_files() {
        with_fs(|fs| {
            let readme = fs.open(b"/README.TXT").unwrap();
            assert!(readme.size > 100);
            let wav = fs.open(b"/Music/Syllaslop Chime.wav").unwrap();
            assert!(wav.size > 44);
            assert_eq!(join(b"/Music", b"x.wav", &mut [0u8; 32]), 12);
            assert_eq!(parent(b"/Music/x.wav"), b"/Music");
            assert_eq!(parent(b"/x.wav"), b"/");
        })
        .unwrap();
    }
}
