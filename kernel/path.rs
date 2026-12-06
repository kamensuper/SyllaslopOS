//! Absolute paths on the storage volume: the bounded `Path` value, `resolve`
//! for `.` and `..`, and `canonical` for the spelling stored on disk.
//!
//! The process model (working folders, program loading, the file system
//! calls) and the console tools share these, so they belong to the kernel
//! and not to either user interface.

use crate::storage::{self, Entry, Error, Volume};

/// Longest path in bytes, including the leading `/`.
pub const PATH_MAX: usize = 160;

/// An absolute, normalised path such as `/Music/song.wav`.
#[derive(Clone, Copy)]
pub struct Path {
    buf: [u8; PATH_MAX],
    len: usize,
}

impl Path {
    pub const ROOT: Self = {
        let mut buf = [0u8; PATH_MAX];
        buf[0] = b'/';
        Self { buf, len: 1 }
    };

    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Whether this is `/`, the one path with no name and no parent.
    pub fn is_root(&self) -> bool {
        self.len == 1
    }

    /// Append one name; false, leaving the path as it was, when the result
    /// would be longer than `PATH_MAX`.
    pub fn push(&mut self, part: &[u8]) -> bool {
        let slash = usize::from(self.len > 1);
        if self.len + slash + part.len() > PATH_MAX {
            return false;
        }
        if slash == 1 {
            self.buf[self.len] = b'/';
            self.len += 1;
        }
        self.buf[self.len..self.len + part.len()].copy_from_slice(part);
        self.len += part.len();
        true
    }

    fn pop(&mut self) {
        self.len = storage::parent(self.bytes()).len();
    }

    /// The last part (empty for the root).
    pub fn name(&self) -> &[u8] {
        let b = self.bytes();
        match b.iter().rposition(|&c| c == b'/') {
            Some(i) => &b[i + 1..],
            None => b,
        }
    }

    pub fn parent(&self) -> Self {
        let mut p = *self;
        p.pop();
        p
    }
}

/// `arg` taken relative to `cwd`, with `.` and `..` resolved.
pub fn resolve(cwd: &Path, arg: &[u8]) -> Option<Path> {
    let mut p = if arg.first() == Some(&b'/') { Path::ROOT } else { *cwd };
    for part in arg.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
        match part {
            b"." => {}
            b".." => p.pop(),
            _ => {
                if !p.push(part) {
                    return None;
                }
            }
        }
    }
    Some(p)
}

/// Follow `path` from the root, returning it with each name spelled as
/// on disk (FAT names ignore case) and the entry it names.
pub fn canonical(fs: &mut Volume, path: &Path) -> Result<(Path, Entry), Error> {
    let mut out = Path::ROOT;
    let mut entry = fs.root_entry();
    for part in path.bytes().split(|&b| b == b'/').filter(|p| !p.is_empty()) {
        if !entry.dir {
            return Err(Error::NotADirectory);
        }
        entry = fs.find(entry.cluster, part)?;
        if !out.push(entry.name()) {
            return Err(Error::BadName);
        }
    }
    Ok((out, entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_resolve_relative_to_a_folder() {
        let cwd = resolve(&Path::ROOT, b"/Music/Loops").unwrap();
        assert_eq!(resolve(&cwd, b"..").unwrap().bytes(), b"/Music");
        assert_eq!(resolve(&cwd, b"../../..").unwrap().bytes(), b"/");
        assert_eq!(resolve(&cwd, b"./a//b/").unwrap().bytes(), b"/Music/Loops/a/b");
        assert_eq!(resolve(&cwd, b"/x/../y").unwrap().bytes(), b"/y");
        assert_eq!(cwd.name(), b"Loops");
        assert_eq!(cwd.parent().bytes(), b"/Music");
        assert_eq!(Path::ROOT.name(), b"");
        assert_eq!(Path::ROOT.parent().bytes(), b"/");
        assert!(Path::ROOT.is_root());
        assert!(resolve(&cwd, b"/Music/..").unwrap().is_root());
        assert!(!cwd.is_root());
    }

    #[test]
    fn a_path_never_grows_past_its_limit() {
        // "/" plus 159 bytes fills the buffer exactly.
        let longest = [b'a'; PATH_MAX - 1];
        let mut p = Path::ROOT;
        assert!(p.push(&longest));
        assert_eq!(p.bytes().len(), PATH_MAX);
        assert!(!p.push(b"b"), "a further name needs a slash and a byte");
        assert_eq!(p.bytes().len(), PATH_MAX, "a refused push leaves the path alone");

        let mut q = Path::ROOT;
        assert!(!q.push(&[b'a'; PATH_MAX]), "one byte too long");
        assert_eq!(q.bytes(), b"/");

        // Two names: the second needs its slash counted.
        let mut r = Path::ROOT;
        assert!(r.push(&[b'a'; 100]));
        assert!(!r.push(&[b'b'; 59]), "101 + 1 + 59 is one past the limit");
        assert!(r.push(&[b'b'; 58]));
        assert_eq!(r.bytes().len(), PATH_MAX);

        assert!(resolve(&Path::ROOT, &[b'a'; PATH_MAX]).is_none());
        assert!(resolve(&p, b"b").is_none());
        assert_eq!(resolve(&p, b"..").unwrap().bytes(), b"/");
    }
}
