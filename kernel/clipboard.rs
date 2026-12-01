//! The system clipboard: one piece of text shared by every program
//! (Ctrl+C copies, Ctrl+X cuts, Ctrl+V pastes).

pub const CAPACITY: usize = 8192;

struct Clip {
    bytes: [u8; CAPACITY],
    len: usize,
}

#[cfg(not(test))]
static mut CLIP: Clip = Clip { bytes: [0; CAPACITY], len: 0 };

#[cfg(not(test))]
fn with<R>(f: impl FnOnce(&mut Clip) -> R) -> R {
    // SAFETY: the desktop and console run on one thread.
    f(unsafe { &mut *core::ptr::addr_of_mut!(CLIP) })
}

// Host tests run in parallel threads: give each its own clipboard.
#[cfg(test)]
std::thread_local!(static CLIP: core::cell::RefCell<Clip> = const { core::cell::RefCell::new(Clip { bytes: [0; CAPACITY], len: 0 }) });

#[cfg(test)]
fn with<R>(f: impl FnOnce(&mut Clip) -> R) -> R {
    CLIP.with(|c| f(&mut c.borrow_mut()))
}

/// Replace the clipboard with `text` (cut short at the capacity).
pub fn set(text: &[u8]) {
    with(|c| {
        c.len = text.len().min(CAPACITY);
        c.bytes[..c.len].copy_from_slice(&text[..c.len]);
    });
}

/// Copy the clipboard into `out`; returns how many bytes it holds there.
pub fn get(out: &mut [u8]) -> usize {
    with(|c| {
        let n = c.len.min(out.len());
        out[..n].copy_from_slice(&c.bytes[..n]);
        n
    })
}
