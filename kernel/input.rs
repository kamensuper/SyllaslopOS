use crate::io::{inb, outb};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Char(u8),
    /// Ctrl+D: end of input for a running program.
    Eof,
    Enter,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Escape,
    PageUp,
    PageDown,
    Clear,
    Palette,
    SearchHistory,
    Erase,
    EraseWord,
    EraseToEnd,
    WordLeft,
    WordRight,
    /// Ctrl+Esc or a Windows key: the desktop launcher.
    Menu,
    /// Alt+Tab: bring the next window forward.
    NextWindow,
    /// Alt+F4: close the focused window.
    CloseWindow,
    Function(u8),
    /// Ctrl+C: copy to the clipboard (the console treats it as Erase).
    Copy,
    /// Ctrl+X: cut to the clipboard.
    Cut,
    /// Ctrl+V: paste from the clipboard.
    Paste,
    /// Ctrl+O: open a file.
    Open,
    /// Ctrl+S: save (as).
    Save,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Buttons {
    pub left: bool,
    pub right: bool,
    pub middle: bool,
}

/// One PS/2 mouse report. `dy` grows downward, as screen rows do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Motion {
    pub dx: i32,
    pub dy: i32,
    pub buttons: Buttons,
    /// Wheel notches, positive toward the user (scroll down).
    pub wheel: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Key(Key),
    Pointer(Motion),
}

const STATUS: u16 = 0x64;
const DATA: u16 = 0x60;
const WAIT_LIMIT: usize = 10_000;
/// Status bit set when the output byte came from the auxiliary port.
const AUX_DATA: u8 = 0x20;
const ACK: u8 = 0xfa;

pub struct Keyboard {
    decoder: Set1,
    mouse: Option<Packets>,
}

impl Keyboard {
    /// The boot CPU owns the BIOS i8042 keyboard port. Keep IRQ delivery
    /// masked and leave the auxiliary port's configuration unchanged.
    pub unsafe fn init() -> Option<Self> {
        for _ in 0..32 {
            if inb(STATUS) & 1 == 0 {
                break;
            }
            inb(DATA);
        }
        if !command(0x20) {
            return None;
        }
        let status = (0..WAIT_LIMIT).find_map(|_| {
            let status = inb(STATUS);
            (status & 1 != 0 && status & AUX_DATA == 0).then_some(status)
        })?;
        let config = inb(DATA);
        if status & 0xc0 != 0 || !command(0x60) || !write_ready() {
            return None;
        }
        outb(DATA, (config | 0x40) & !1);
        if !command(0xae) {
            return None;
        }
        Some(Self {
            decoder: Set1::default(),
            mouse: None,
        })
    }

    /// Enable the auxiliary port and put a PS/2 mouse in stream mode.
    /// IRQ12 stays masked; packets are polled with the keyboard bytes.
    /// Returns whether a mouse acknowledged.
    pub fn enable_mouse(&mut self) -> bool {
        // SAFETY: this instance owns the i8042 controller. CPL0, IRQs masked.
        let ready = unsafe {
            command(0xa8)
                && read_config().is_some_and(|config| write_config(config & !0x22))
                && auxiliary(0xf6)
        };
        if !ready {
            return false;
        }
        // IntelliMouse: the sample rates 200, 100, 80 in a row switch a
        // wheel mouse to 4-byte packets, after which it reports ID 3.
        // SAFETY: as above.
        let wheel = unsafe {
            [200u8, 100, 80].iter().all(|&rate| auxiliary(0xf3) && auxiliary(rate))
                && auxiliary(0xf2)
                && aux_byte() == Some(3)
        };
        // SAFETY: as above.
        if !unsafe { auxiliary(0xf4) } {
            return false;
        }
        self.mouse = Some(Packets { wheel, ..Packets::default() });
        true
    }

    pub fn poll(&mut self) -> Option<Key> {
        match self.poll_event()? {
            Event::Key(key) => Some(key),
            Event::Pointer(_) => None,
        }
    }

    pub fn poll_event(&mut self) -> Option<Event> {
        // SAFETY: initialization reserves the i8042 ports; CPL0, IRQs off.
        let (status, byte) = unsafe {
            let status = inb(STATUS);
            if status & 1 == 0 || status == 0xff {
                return None;
            }
            (status, inb(DATA))
        };
        if status & 0xc0 != 0 {
            self.decoder = Set1::default();
            if let Some(mouse) = self.mouse.as_mut() {
                *mouse = Packets::default();
            }
            return None;
        }
        if status & AUX_DATA != 0 {
            return self.mouse.as_mut()?.feed(byte).map(Event::Pointer);
        }
        self.decoder.feed(byte).map(Event::Key)
    }

    /// Whether the key with this scan code is held down. Extended (E0)
    /// codes are passed as `0x100 | code`.
    pub fn held(&self, code: u16) -> bool {
        self.decoder.held(code)
    }

    pub fn reset_machine(&mut self) -> bool {
        // SAFETY: the i8042 command port belongs to this keyboard instance.
        unsafe { command(0xfe) }
    }
}

unsafe fn write_ready() -> bool {
    (0..WAIT_LIMIT).any(|_| inb(STATUS) & 2 == 0)
}

unsafe fn command(value: u8) -> bool {
    if !write_ready() {
        return false;
    }
    outb(STATUS, value);
    true
}

unsafe fn read_config() -> Option<u8> {
    if !command(0x20) {
        return None;
    }
    (0..WAIT_LIMIT).find_map(|_| (inb(STATUS) & 1 != 0).then(|| inb(DATA)))
}

unsafe fn write_config(value: u8) -> bool {
    if !command(0x60) || !write_ready() {
        return false;
    }
    outb(DATA, value);
    true
}

/// Send one byte to the auxiliary device and wait for its acknowledgement.
/// Keyboard bytes that arrive meanwhile are dropped.
unsafe fn auxiliary(byte: u8) -> bool {
    if !command(0xd4) || !write_ready() {
        return false;
    }
    outb(DATA, byte);
    (0..WAIT_LIMIT).any(|_| {
        let status = inb(STATUS);
        status & 1 != 0 && inb(DATA) == ACK && status & AUX_DATA != 0
    })
}

/// Read one byte from the auxiliary device.
unsafe fn aux_byte() -> Option<u8> {
    (0..WAIT_LIMIT).find_map(|_| {
        let status = inb(STATUS);
        (status & 1 != 0 && status & AUX_DATA != 0).then(|| inb(DATA))
    })
}

/// Reassembles PS/2 mouse packets: 3 bytes, or 4 with a wheel. A first
/// byte without the always-one bit 3 is dropped, which resynchronizes a
/// torn stream.
#[derive(Default)]
struct Packets {
    bytes: [u8; 4],
    len: usize,
    wheel: bool,
}

impl Packets {
    fn feed(&mut self, byte: u8) -> Option<Motion> {
        if self.len == 0 && byte & 0x08 == 0 {
            return None;
        }
        self.bytes[self.len] = byte;
        self.len += 1;
        if self.len < 3 + usize::from(self.wheel) {
            return None;
        }
        self.len = 0;
        let [flags, x, y, z] = self.bytes;
        // The low nibble of the fourth byte is a signed 4-bit count.
        let wheel = if self.wheel { i32::from(((z & 0x0f) as i8) << 4 >> 4) } else { 0 };
        if flags & 0xc0 != 0 {
            return None;
        }
        let signed = |value: u8, negative: bool| i32::from(value) - if negative { 256 } else { 0 };
        Some(Motion {
            dx: signed(x, flags & 0x10 != 0),
            dy: -signed(y, flags & 0x20 != 0),
            buttons: Buttons {
                left: flags & 1 != 0,
                right: flags & 2 != 0,
                middle: flags & 4 != 0,
            },
            wheel,
        })
    }
}

#[derive(Default)]
struct Set1 {
    /// Keys held down, by scan code; extended codes sit 128 higher.
    down: [u64; 4],
    extended: bool,
    pause_left: u8,
    shifts: u8,
    controls: u8,
    alts: u8,
    caps: bool,
    caps_down: bool,
}

impl Set1 {
    fn held(&self, code: u16) -> bool {
        let index = usize::from(code & 0x7f) + if code & 0x100 != 0 { 128 } else { 0 };
        self.down[index / 64] & (1 << (index % 64)) != 0
    }

    fn feed(&mut self, byte: u8) -> Option<Key> {
        if self.pause_left != 0 {
            self.pause_left -= 1;
            return None;
        }
        match byte {
            0xe0 => {
                self.extended = true;
                return None;
            }
            0xe1 => {
                self.extended = false;
                self.pause_left = 5;
                return None;
            }
            _ => {}
        }
        let extended = core::mem::take(&mut self.extended);
        let release = byte & 0x80 != 0;
        let code = byte & 0x7f;
        let index = usize::from(code) + if extended { 128 } else { 0 };
        let bit = 1u64 << (index % 64);
        if release {
            self.down[index / 64] &= !bit;
        } else {
            self.down[index / 64] |= bit;
        }
        match (extended, code) {
            (false, 0x2a | 0x36) => {
                set_modifier(&mut self.shifts, if code == 0x2a { 1 } else { 2 }, release);
                return None;
            }
            (_, 0x1d) => {
                set_modifier(&mut self.controls, if extended { 2 } else { 1 }, release);
                return None;
            }
            (_, 0x38) => {
                set_modifier(&mut self.alts, if extended { 2 } else { 1 }, release);
                return None;
            }
            (false, 0x3a) => {
                if !release && !self.caps_down {
                    self.caps = !self.caps;
                }
                self.caps_down = !release;
                return None;
            }
            _ if release => return None,
            _ => {}
        }

        let control = self.controls != 0;
        let alt = self.alts != 0;
        if extended {
            return Some(match code {
                0x1c => Key::Enter,
                0x47 => Key::Home,
                0x48 => Key::Up,
                0x49 => Key::PageUp,
                0x4b if control => Key::WordLeft,
                0x4d if control => Key::WordRight,
                0x4b => Key::Left,
                0x4d => Key::Right,
                0x4f => Key::End,
                0x50 => Key::Down,
                0x51 => Key::PageDown,
                0x53 => Key::Delete,
                0x5b | 0x5c => Key::Menu,
                _ => return None,
            });
        }
        let shifted = self.shifts != 0;
        let pair = |start: usize, lower: &[u8], upper: &[u8]| {
            let index = code as usize - start;
            let byte = lower[index];
            let use_upper = shifted ^ (byte.is_ascii_lowercase() && self.caps);
            if use_upper {
                upper[index]
            } else {
                byte
            }
        };
        let ascii = match code {
            0x01 if control => return Some(Key::Menu),
            0x01 => return Some(Key::Escape),
            0x0e if control => return Some(Key::EraseWord),
            0x0e => return Some(Key::Backspace),
            0x0f if alt => return Some(Key::NextWindow),
            0x0f => return Some(Key::Tab),
            0x1c => return Some(Key::Enter),
            0x3e if alt => return Some(Key::CloseWindow),
            0x3b..=0x3e => return Some(Key::Function(code - 0x3a)),
            0x02..=0x0d => pair(2, b"1234567890-=", b"!@#$%^&*()_+"),
            0x10..=0x1b => pair(0x10, b"qwertyuiop[]", b"QWERTYUIOP{}"),
            0x1e..=0x29 => pair(0x1e, b"asdfghjkl;'\x60", b"ASDFGHJKL:\"~"),
            0x2b => {
                if shifted {
                    b'|'
                } else {
                    b'\\'
                }
            }
            0x2c..=0x35 => pair(0x2c, b"zxcvbnm,./", b"ZXCVBNM<>?"),
            0x39 => b' ',
            _ => return None,
        };
        if control {
            return match ascii.to_ascii_lowercase() {
                b'a' => Some(Key::Home),
                b'e' => Some(Key::End),
                b'w' => Some(Key::EraseWord),
                b'k' => Some(Key::EraseToEnd),
                b'l' => Some(Key::Clear),
                b'p' => Some(Key::Palette),
                b'r' => Some(Key::SearchHistory),
                b'u' => Some(Key::Erase),
                b'd' => Some(Key::Eof),
                b'c' => Some(Key::Copy),
                b'x' => Some(Key::Cut),
                b'v' => Some(Key::Paste),
                b'o' => Some(Key::Open),
                b's' => Some(Key::Save),
                _ => None,
            };
        }
        Some(Key::Char(ascii))
    }
}

fn set_modifier(bits: &mut u8, mask: u8, release: bool) {
    if release {
        *bits &= !mask;
    } else {
        *bits |= mask;
    }
}

/// Decodes COM1 bytes from a VT-style terminal. Escape, CSI and SS3
/// sequences are consumed through their final byte, including the ones
/// this console assigns no meaning.
#[derive(Default)]
pub struct SerialKeys {
    state: Sequence,
    parameters: [u8; 2],
    field: usize,
    cr: bool,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Sequence {
    #[default]
    Ground,
    Escape,
    Control,
}

impl SerialKeys {
    pub fn feed(&mut self, byte: u8) -> Option<Key> {
        let after_cr = core::mem::replace(&mut self.cr, byte == b'\r');
        if byte == 0x1b {
            self.state = Sequence::Escape;
            self.parameters = [0; 2];
            self.field = 0;
            return None;
        }
        match core::mem::take(&mut self.state) {
            Sequence::Escape => match byte {
                b'[' | b'O' => {
                    self.state = Sequence::Control;
                    return None;
                }
                b'b' => return Some(Key::WordLeft),
                b'f' => return Some(Key::WordRight),
                0x7f => return Some(Key::EraseWord),
                _ => {}
            },
            Sequence::Control => match byte {
                // Parameter and intermediate bytes extend the sequence.
                0x20..=0x3f => {
                    self.state = Sequence::Control;
                    if byte == b';' {
                        self.field += 1;
                    } else if let Some(value) = self.parameters.get_mut(self.field) {
                        *value = if byte.is_ascii_digit() {
                            value.saturating_mul(10).saturating_add(byte - b'0')
                        } else {
                            u8::MAX
                        };
                    }
                    return None;
                }
                0x40..=0x7e => return self.control(byte),
                // Any other byte abandons the sequence and is read normally.
                _ => {}
            },
            Sequence::Ground => {}
        }
        match byte {
            b'\r' => Some(Key::Enter),
            b'\n' if !after_cr => Some(Key::Enter),
            0x08 | 0x7f => Some(Key::Backspace),
            b'\t' => Some(Key::Tab),
            0x01 => Some(Key::Home),
            0x05 => Some(Key::End),
            0x0b => Some(Key::EraseToEnd),
            0x0c => Some(Key::Clear),
            0x10 => Some(Key::Palette),
            0x12 => Some(Key::SearchHistory),
            0x17 => Some(Key::EraseWord),
            // Ctrl+C is Copy, as from the keyboard: it copies a Terminal
            // selection, and otherwise abandons the line.
            0x03 => Some(Key::Copy),
            0x15 => Some(Key::Erase),
            0x04 => Some(Key::Eof),
            0x16 => Some(Key::Paste),
            0x0f => Some(Key::Open),
            0x13 => Some(Key::Save),
            0x18 => Some(Key::Cut),
            0x1d => Some(Key::Escape),
            b' '..=b'~' => Some(Key::Char(byte)),
            _ => None,
        }
    }

    fn control(&self, last: u8) -> Option<Key> {
        let [first, modifier] = self.parameters;
        // xterm reports Alt as modifier 3 and Ctrl as modifier 5.
        let word = matches!(modifier, 3 | 5);
        Some(match (last, first) {
            (b'A', 0 | 1) => Key::Up,
            (b'B', 0 | 1) => Key::Down,
            (b'C', 0 | 1) if word => Key::WordRight,
            (b'D', 0 | 1) if word => Key::WordLeft,
            (b'C', 0 | 1) => Key::Right,
            (b'D', 0 | 1) => Key::Left,
            (b'H', 0 | 1) | (b'~', 1 | 7) => Key::Home,
            (b'F', 0 | 1) | (b'~', 4 | 8) => Key::End,
            (b'~', 3) => Key::Delete,
            (b'~', 5) => Key::PageUp,
            (b'~', 6) => Key::PageDown,
            (b'P'..=b'S', 0 | 1) => Key::Function(last - b'P' + 1),
            (b'~', 11..=14) => Key::Function(first - 10),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_track_each_modifier_and_extended_release() {
        let mut keys = Set1::default();
        for b in [0x2a, 0x36, 0xaa] {
            assert_eq!(keys.feed(b), None);
        }
        assert_eq!(keys.feed(0x10), Some(Key::Char(b'Q')));
        assert_eq!(keys.feed(0xb6), None);
        assert_eq!(keys.feed(0x10), Some(Key::Char(b'q')));
        assert_eq!(keys.feed(0xe0), None);
        assert_eq!(keys.feed(0x48), Some(Key::Up));
        assert_eq!(keys.feed(0xe0), None);
        assert_eq!(keys.feed(0xc8), None);
        for b in [0x1d, 0xe0, 0x1d, 0x9d] {
            assert_eq!(keys.feed(b), None);
        }
        assert_eq!(keys.feed(0x26), Some(Key::Clear));
    }

    #[test]
    fn held_keys_follow_make_and_break_codes() {
        let mut keys = Set1::default();
        keys.feed(0x11);
        keys.feed(0xe0);
        keys.feed(0x4b);
        keys.feed(0x1d);
        assert!(keys.held(0x11) && keys.held(0x14b) && keys.held(0x1d));
        assert!(!keys.held(0x4b));
        keys.feed(0x91);
        keys.feed(0xe0);
        keys.feed(0xcb);
        assert!(!keys.held(0x11) && !keys.held(0x14b) && keys.held(0x1d));
    }

    #[test]
    fn serial_handles_split_sequences_and_crlf() {
        let mut keys = SerialKeys::default();
        for b in [0x1b, b'[', b'3'] {
            assert_eq!(keys.feed(b), None);
        }
        assert_eq!(keys.feed(b'~'), Some(Key::Delete));
        assert_eq!(keys.feed(b'\r'), Some(Key::Enter));
        assert_eq!(keys.feed(b'\n'), None);
        assert_eq!(keys.feed(0x1d), Some(Key::Escape));
    }

    #[test]
    fn serial_consumes_whole_control_sequences() {
        let mut keys = SerialKeys::default();
        let mut feed =
            |bytes: &[u8]| -> Vec<Key> { bytes.iter().filter_map(|&b| keys.feed(b)).collect() };
        // Modified and unknown sequences never leak parameter bytes as text.
        assert_eq!(feed(b"\x1b[1;5C"), [Key::WordRight]);
        assert_eq!(feed(b"\x1b[1;5D"), [Key::WordLeft]);
        assert_eq!(feed(b"\x1b[1;2A"), [Key::Up]);
        assert_eq!(feed(b"\x1b[3;5~"), [Key::Delete]);
        assert_eq!(feed(b"\x1b[200~"), []);
        assert_eq!(feed(b"\x1b[?25h"), []);
        assert_eq!(feed(b"\x1b[15;2~x"), [Key::Char(b'x')]);
        // A control byte abandons the sequence and keeps its own meaning.
        assert_eq!(feed(b"\x1b[1;\rx"), [Key::Enter, Key::Char(b'x')]);
        assert_eq!(
            feed(b"\x1bb\x1bf\x1b\x7f"),
            [Key::WordLeft, Key::WordRight, Key::EraseWord]
        );
        assert_eq!(
            feed(b"\x01\x05\x17\x0b"),
            [Key::Home, Key::End, Key::EraseWord, Key::EraseToEnd]
        );
    }

    #[test]
    fn control_chords_edit_the_line() {
        let mut keys = Set1::default();
        assert_eq!(keys.feed(0x1d), None);
        for (code, key) in [
            (0x1e, Key::Home),
            (0x12, Key::End),
            (0x11, Key::EraseWord),
            (0x25, Key::EraseToEnd),
            (0x0e, Key::EraseWord),
        ] {
            assert_eq!(keys.feed(code), Some(key));
        }
        for (code, key) in [(0x4b, Key::WordLeft), (0x4d, Key::WordRight)] {
            assert_eq!(keys.feed(0xe0), None);
            assert_eq!(keys.feed(code), Some(key));
        }
        assert_eq!(keys.feed(0x9d), None);
        assert_eq!(keys.feed(0xe0), None);
        assert_eq!(keys.feed(0x4b), Some(Key::Left));
    }

    #[test]
    fn ctrl_c_x_v_reach_the_clipboard() {
        let mut keys = Set1::default();
        assert_eq!(keys.feed(0x1d), None);
        assert_eq!(keys.feed(0x2e), Some(Key::Copy));
        assert_eq!(keys.feed(0x2d), Some(Key::Cut));
        assert_eq!(keys.feed(0x2f), Some(Key::Paste));
        assert_eq!(keys.feed(0x9d), None);
        assert_eq!(keys.feed(0x2e), Some(Key::Char(b'c')));
    }

    #[test]
    fn desktop_chords_reach_the_window_manager() {
        let mut keys = Set1::default();
        assert_eq!(keys.feed(0x1d), None);
        assert_eq!(keys.feed(0x01), Some(Key::Menu));
        assert_eq!(keys.feed(0x9d), None);
        assert_eq!(keys.feed(0x01), Some(Key::Escape));
        assert_eq!(keys.feed(0x38), None);
        assert_eq!(keys.feed(0x0f), Some(Key::NextWindow));
        assert_eq!(keys.feed(0x3e), Some(Key::CloseWindow));
        assert_eq!(keys.feed(0xb8), None);
        assert_eq!(keys.feed(0x0f), Some(Key::Tab));
        assert_eq!(keys.feed(0x3e), Some(Key::Function(4)));
        assert_eq!(keys.feed(0xe0), None);
        assert_eq!(keys.feed(0x5b), Some(Key::Menu));
    }

    #[test]
    fn wheel_packets_carry_a_signed_count() {
        let mut packets = Packets { wheel: true, ..Packets::default() };
        let mut feed = |bytes: &[u8]| bytes.iter().find_map(|&b| packets.feed(b));
        assert_eq!(feed(&[0x08, 0, 0]), None);
        assert_eq!(feed(&[0x01]).map(|m| m.wheel), Some(1));
        assert_eq!(feed(&[0x08, 0, 0, 0x0f]).map(|m| m.wheel), Some(-1));
        assert_eq!(feed(&[0x08, 0, 0, 0x0e]).map(|m| m.wheel), Some(-2));
        assert_eq!(feed(&[0x09, 1, 0, 0x00]).map(|m| (m.wheel, m.dx, m.buttons.left)), Some((0, 1, true)));
    }

    #[test]
    fn packets_decode_motion_buttons_and_resync() {
        let mut packets = Packets::default();
        let mut feed = |bytes: &[u8]| bytes.iter().find_map(|&b| packets.feed(b));
        // A first byte without bit 3 is not a packet start and is dropped.
        assert_eq!(feed(&[0x00]), None);
        assert_eq!(
            feed(&[0x09, 5, 3]),
            Some(Motion {
                dx: 5,
                dy: -3,
                buttons: Buttons {
                    left: true,
                    ..Buttons::default()
                }, wheel: 0,
            })
        );
        // Sign bits: left 5, down 2 on screen.
        assert_eq!(
            feed(&[0x38, 0xfb, 0xfe]),
            Some(Motion {
                dx: -5,
                dy: 2,
                buttons: Buttons::default(),
                wheel: 0,
            })
        );
        // Overflowed packets are discarded.
        assert_eq!(feed(&[0x48, 1, 1]), None);
        assert_eq!(
            feed(&[0x0e, 0, 0]),
            Some(Motion {
                dx: 0,
                dy: 0,
                buttons: Buttons {
                    left: false,
                    right: true,
                    middle: true,
                }, wheel: 0,
            })
        );
    }
}
