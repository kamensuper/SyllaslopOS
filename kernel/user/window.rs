//! Windows for ring-3 programs. A program asks for one with `win_create`;
//! the desktop opens it as a `Program::User` window, draws its surface
//! (filled by `win_blit`) and queues its input for `win_event`. The table
//! holds 8 windows; each surface is MAX_W x MAX_H BGRX, carved from the
//! arena on first use and kept for the slot.

pub const MAX: usize = 8;
pub const MAX_W: u32 = 1024;
pub const MAX_H: u32 = 768;
const QUEUE: usize = 32;
const SURFACE: usize = (MAX_W * MAX_H * 4) as usize;

/// One input event, as the program receives it (16 bytes).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct Event {
    pub kind: u32,
    pub a: i32,
    pub b: i32,
    pub c: u32,
}

/// A key: `a` is the character, or 8 Backspace, 13 Enter, 27 Escape,
/// 127 Delete.
pub const EV_KEY: u32 = 1;
/// A mouse button went down at (a, b) in the window's content; c is the
/// button: 1 left, 2 right.
pub const EV_DOWN: u32 = 2;
/// The button went up at (a, b); after an EV_DOWN, wherever the pointer is
/// (a, b may lie outside the content). c as for EV_DOWN.
pub const EV_UP: u32 = 3;
/// The pointer moved to (a, b): c = 0 hovering over the content, or the
/// button held since an EV_DOWN (a drag, possibly outside the content).
/// Moves not yet read are merged: only the newest position is kept.
pub const EV_MOVE: u32 = 4;
/// The window's content area was resized to (a, b). Unread resizes merge.
pub const EV_RESIZE: u32 = 5;

/// A ring of events; when full the newest is dropped.
#[derive(Clone, Copy)]
pub struct Queue {
    ev: [Event; QUEUE],
    head: usize,
    len: usize,
}

impl Queue {
    pub const EMPTY: Self = Self { ev: [Event { kind: 0, a: 0, b: 0, c: 0 }; QUEUE], head: 0, len: 0 };

    pub fn push(&mut self, e: Event) -> bool {
        if (e.kind == EV_MOVE || e.kind == EV_RESIZE) && self.len > 0 {
            let last = &mut self.ev[(self.head + self.len - 1) % QUEUE];
            if last.kind == e.kind {
                *last = e;
                return true;
            }
        }
        if self.len == QUEUE {
            return false;
        }
        self.ev[(self.head + self.len) % QUEUE] = e;
        self.len += 1;
        true
    }

    pub fn pop(&mut self) -> Option<Event> {
        if self.len == 0 {
            return None;
        }
        let e = self.ev[self.head];
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1;
        Some(e)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[derive(Clone, Copy)]
struct Slot {
    used: bool,
    pid: u32,
    w: u32,
    h: u32,
    title: [u8; 32],
    title_len: usize,
    surface: usize,
    queue: Queue,
    /// The desktop has a window for it.
    shown: bool,
    dirty: bool,
}

impl Slot {
    const EMPTY: Self = Self { used: false, pid: 0, w: 0, h: 0, title: [0; 32], title_len: 0, surface: 0, queue: Queue::EMPTY, shown: false, dirty: false };
}

static mut SLOTS: [Slot; MAX] = [Slot::EMPTY; MAX];

fn slots() -> &'static mut [Slot; MAX] {
    // SAFETY: one CPU; the kernel never re-enters this module.
    unsafe { &mut *core::ptr::addr_of_mut!(SLOTS) }
}

fn owned(slot: usize, pid: u32) -> Option<&'static mut Slot> {
    slots().get_mut(slot).filter(|s| s.used && s.pid == pid)
}

/// A window of `w` x `h` for process `pid`; its slot, or an error message.
pub fn create(pid: u32, w: u32, h: u32, title: &[u8]) -> Result<usize, &'static str> {
    if w == 0 || h == 0 || w > MAX_W || h > MAX_H {
        return Err("bad window size");
    }
    let i = slots().iter().position(|s| !s.used && !s.shown).ok_or("too many program windows")?;
    let s = &mut slots()[i];
    if s.surface == 0 {
        s.surface = crate::arena::ram().slice::<u8>(SURFACE).ok_or("no memory for the window")?.as_mut_ptr() as usize;
    }
    let n = title.len().min(32);
    *s = Slot { used: true, pid, w, h, title: [0; 32], title_len: n, surface: s.surface, queue: Queue::EMPTY, shown: false, dirty: true };
    s.title[..n].copy_from_slice(&title[..n]);
    surface_mut(i)[..(w * h * 4) as usize].fill(0xff);
    Ok(i)
}

fn surface_mut(slot: usize) -> &'static mut [u8] {
    let s = &slots()[slot];
    // SAFETY: SURFACE bytes of arena memory owned by the slot.
    unsafe { core::slice::from_raw_parts_mut(s.surface as *mut u8, SURFACE) }
}

/// The bytes a blit by `pid` to `slot` goes into (w * h * 4). If `size` is
/// non-zero, it packs `(w as u64) | ((h as u64) << 32)` to resize the surface.
pub fn blit_target(slot: usize, pid: u32, size: u64) -> Option<&'static mut [u8]> {
    let s = owned(slot, pid)?;
    if size != 0 {
        let w = size as u32;
        let h = (size >> 32) as u32;
        if w == 0 || h == 0 || w > MAX_W || h > MAX_H {
            return None;
        }
        s.w = w;
        s.h = h;
    }
    s.dirty = true;
    let n = (s.w * s.h * 4) as usize;
    Some(&mut surface_mut(slot)[..n])
}

/// Tell window `slot` that its desktop content area is now `w` x `h`.
pub fn request_resize(slot: usize, w: u32, h: u32) {
    let Some(s) = slots().get_mut(slot).filter(|s| s.used) else {
        return;
    };
    let w = w.clamp(1, MAX_W);
    let h = h.clamp(1, MAX_H);
    s.queue.push(Event { kind: EV_RESIZE, a: w as i32, b: h as i32, c: 0 });
}

/// The next event for `pid`'s window: Ok(Some), Ok(None) (wait), or Err
/// when the window is gone.
pub fn next_event(slot: usize, pid: u32) -> Result<Option<Event>, ()> {
    match owned(slot, pid) {
        Some(s) => Ok(s.queue.pop()),
        None => Err(()),
    }
}

/// Whether a program waiting on `slot` can run again.
pub fn ready(slot: usize, pid: u32) -> bool {
    owned(slot, pid).is_none_or(|s| !s.queue.is_empty())
}

pub fn close(slot: usize, pid: u32) -> bool {
    match owned(slot, pid) {
        Some(s) => {
            s.used = false;
            true
        }
        None => false,
    }
}

/// Process `pid` ended: its windows go.
pub fn close_owned(pid: u32) {
    for s in slots().iter_mut() {
        if s.used && s.pid == pid {
            s.used = false;
        }
    }
}

// The desktop's side.

/// A window waiting to be opened, now marked shown.
pub fn take_new() -> Option<usize> {
    let i = slots().iter().position(|s| s.used && !s.shown)?;
    slots()[i].shown = true;
    Some(i)
}

/// A shown window whose program closed it or ended.
pub fn take_gone() -> Option<usize> {
    let i = slots().iter().position(|s| !s.used && s.shown)?;
    slots()[i].shown = false;
    Some(i)
}

/// The desktop closed window `slot`: the program loses it.
/// A picture path a program asked to have as the wallpaper (WALLPAPER),
/// waiting for the desktop.
static mut WALLPAPER: ([u8; 256], usize) = ([0; 256], 0);

pub fn request_wallpaper(path: &[u8]) {
    let n = path.len().min(256);
    // SAFETY: system calls and the desktop run on CPU 0, one at a time.
    unsafe {
        let w = &mut *core::ptr::addr_of_mut!(WALLPAPER);
        w.0[..n].copy_from_slice(&path[..n]);
        w.1 = n;
    }
}

/// The desktop's side: the waiting wallpaper request, if any.
pub fn take_wallpaper() -> Option<([u8; 256], usize)> {
    // SAFETY: as in `request_wallpaper`.
    unsafe {
        let w = &mut *core::ptr::addr_of_mut!(WALLPAPER);
        let n = core::mem::take(&mut w.1);
        (n > 0).then_some((w.0, n))
    }
}

/// Files programs asked the desktop to open (OPEN_DOC), oldest first.
static mut OPENS: [([u8; 256], usize); 4] = [([0; 256], 0); 4];

/// Queue `path` for the desktop; false when 4 are already waiting.
pub fn request_open(path: &[u8]) -> bool {
    // SAFETY: system calls and the desktop run on CPU 0, one at a time.
    let q = unsafe { &mut *core::ptr::addr_of_mut!(OPENS) };
    let Some(slot) = q.iter_mut().find(|s| s.1 == 0) else {
        return false;
    };
    let n = path.len().min(256);
    slot.0[..n].copy_from_slice(&path[..n]);
    slot.1 = n.max(1);
    true
}

/// The desktop's side: the oldest waiting OPEN_DOC path.
pub fn take_open() -> Option<([u8; 256], usize)> {
    // SAFETY: as in `request_open`.
    let q = unsafe { &mut *core::ptr::addr_of_mut!(OPENS) };
    let first = q[0];
    if first.1 == 0 {
        return None;
    }
    q.copy_within(1.., 0);
    q[3].1 = 0;
    Some(first)
}

pub fn closed_by_user(slot: usize) -> Option<u32> {
    let s = slots().get_mut(slot)?;
    s.shown = false;
    s.used.then(|| {
        s.used = false;
        s.pid
    })
}

pub fn size(slot: usize) -> (u32, u32) {
    slots().get(slot).map_or((0, 0), |s| (s.w, s.h))
}

pub fn title(slot: usize) -> &'static [u8] {
    slots().get(slot).map_or(&b""[..], |s| &s.title[..s.title_len])
}

/// The window's pixels (BGRX rows of w * 4 bytes), if it is in use.
pub fn pixels(slot: usize) -> Option<&'static [u8]> {
    let s = slots().get(slot).filter(|s| s.used && s.surface != 0)?;
    let n = (s.w * s.h * 4) as usize;
    Some(&surface_mut(slot)[..n])
}

/// Whether a blit came in since the last call.
pub fn take_dirty(slot: usize) -> bool {
    slots().get_mut(slot).is_some_and(|s| core::mem::take(&mut s.dirty) && s.used)
}

pub fn push(slot: usize, e: Event) {
    if let Some(s) = slots().get_mut(slot).filter(|s| s.used) {
        s.queue.push(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_keeps_order_and_drops_when_full() {
        let mut q = Queue::EMPTY;
        assert!(q.pop().is_none());
        for i in 0..QUEUE as i32 {
            assert!(q.push(Event { kind: EV_KEY, a: i, b: 0, c: 0 }));
        }
        assert!(!q.push(Event { kind: EV_KEY, a: 99, b: 0, c: 0 }), "full");
        for i in 0..QUEUE as i32 {
            assert_eq!(q.pop().unwrap().a, i);
        }
        assert!(q.is_empty());
        q.push(Event { kind: EV_DOWN, a: 5, b: 6, c: 1 });
        assert_eq!(q.pop(), Some(Event { kind: EV_DOWN, a: 5, b: 6, c: 1 }));
    }

    #[test]
    fn moves_not_yet_read_merge() {
        let mut q = Queue::EMPTY;
        q.push(Event { kind: EV_DOWN, a: 1, b: 1, c: 1 });
        for i in 0..100 {
            assert!(q.push(Event { kind: EV_MOVE, a: i, b: i, c: 1 }));
        }
        q.push(Event { kind: EV_UP, a: 99, b: 99, c: 1 });
        assert_eq!(q.pop().map(|e| e.kind), Some(EV_DOWN));
        assert_eq!(q.pop(), Some(Event { kind: EV_MOVE, a: 99, b: 99, c: 1 }));
        assert_eq!(q.pop().map(|e| e.kind), Some(EV_UP));
        assert_eq!(q.pop(), None);
    }

    #[test]
    fn windows_belong_to_their_process() {
        let a = create(7, 100, 50, b"calc").unwrap();
        assert_eq!(take_new(), Some(a));
        assert_eq!(size(a), (100, 50));
        assert_eq!(title(a), b"calc");
        assert!(blit_target(a, 8, 0).is_none(), "another process");
        assert_eq!(blit_target(a, 7, 0).unwrap().len(), 100 * 50 * 4);
        assert_eq!(blit_target(a, 7, 320 | (240u64 << 32)).unwrap().len(), 320 * 240 * 4);
        assert_eq!(size(a), (320, 240));
        assert!(take_dirty(a));
        assert!(!ready(a, 7), "no events yet");
        push(a, Event { kind: EV_KEY, a: b'5' as i32, b: 0, c: 0 });
        assert!(ready(a, 7));
        assert_eq!(next_event(a, 7).unwrap().unwrap().a, b'5' as i32);
        assert_eq!(next_event(a, 8), Err(()));
        close_owned(7);
        assert_eq!(take_gone(), Some(a));
        assert!(ready(a, 7), "a waiter wakes when its window goes");
        assert!(create(1, 0, 10, b"").is_err());
        assert!(create(1, MAX_W + 1, 10, b"").is_err());
    }
}
