//! Desktop preferences: the choices Appearance's Customize page makes,
//! saved to /Settings/desktop.cfg so they survive a restart. Layout code
//! (the Dock, the work area) reads them through `get`.

use crate::graphics::Color;
use crate::storage;

/// Colours offered for accents and custom backgrounds.
pub const PALETTE: [Color; 12] = [
    Color(52, 96, 196),
    Color(30, 140, 150),
    Color(46, 140, 80),
    Color(140, 170, 40),
    Color(230, 160, 40),
    Color(220, 96, 46),
    Color(200, 50, 70),
    Color(170, 60, 150),
    Color(100, 70, 180),
    Color(24, 30, 52),
    Color(110, 116, 128),
    Color(236, 232, 222),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub dock_bottom: bool,
    /// 0 follows the window scheme; 1 + i uses PALETTE[i].
    pub accent: u8,
    pub custom_wall: bool,
    pub wall_top: u8,
    pub wall_bottom: u8,
    /// 0 smooth, 1 three bands, 2 eight steps.
    pub pattern: u8,
    pub icons: bool,
    pub seconds: bool,
    /// The chosen built-in wallpaper (index into Wallpaper::ALL).
    pub wallpaper: u8,
    /// How a photographic wallpaper meets the screen (photo::Scale::ALL).
    pub scale: u8,
    /// The time zone: quarter hours east of UTC, plus 48 (0 = UTC-12:00,
    /// 48 = UTC, 60 = UTC+3, 104 = UTC+14:00). See `offset`.
    pub zone: u8,
    pub hour12: bool,
    /// Show the date beside the time in the Dock.
    pub show_date: bool,
}

impl Prefs {
    pub const DEFAULT: Self = Self {
        dock_bottom: false,
        accent: 0,
        custom_wall: false,
        wall_top: 1,
        wall_bottom: 9,
        pattern: 0,
        icons: true,
        seconds: false,
        wallpaper: 3,
        scale: 0,
        zone: 60,
        hour12: false,
        show_date: true,
    };

    /// The time zone in minutes east of UTC.
    pub fn offset(&self) -> i32 {
        crate::time::clamp_offset((i32::from(self.zone) - 48) * 15)
    }

    /// Set the time zone from minutes east of UTC.
    pub fn set_offset(&mut self, minutes: i32) {
        self.zone = (crate::time::clamp_offset(minutes) / 15 + 48) as u8;
    }

    /// The custom background colour `level` of the way down.
    pub fn wall(&self, level: u8) -> Color {
        let (a, b) = (PALETTE[self.wall_top as usize % 12], PALETTE[self.wall_bottom as usize % 12]);
        let level = match self.pattern {
            1 => [0u8, 128, 255][(level as usize * 3 / 256).min(2)],
            2 => ((level as u32 / 32) * 255 / 7) as u8,
            _ => level,
        };
        crate::graphics::mix(a, b, level)
    }

    fn encode(&self, out: &mut [u8]) -> usize {
        let fields: [(&[u8], u8); 13] = [
            (b"dock_bottom", self.dock_bottom as u8),
            (b"accent", self.accent),
            (b"custom_wall", self.custom_wall as u8),
            (b"wall_top", self.wall_top),
            (b"wall_bottom", self.wall_bottom),
            (b"pattern", self.pattern),
            (b"icons", self.icons as u8),
            (b"seconds", self.seconds as u8),
            (b"wallpaper", self.wallpaper),
            (b"scale", self.scale),
            (b"zone", self.zone),
            (b"hour12", self.hour12 as u8),
            (b"show_date", self.show_date as u8),
        ];
        let mut n = 0;
        for (key, value) in fields {
            for &b in key.iter().chain(b"=") {
                out[n] = b;
                n += 1;
            }
            n += crate::web::format_number(value as i64, &mut out[n..]);
            out[n] = b'\n';
            n += 1;
        }
        n
    }

    fn decode(text: &[u8]) -> Self {
        let mut p = Self::DEFAULT;
        for line in text.split(|&b| b == b'\n') {
            let Some(eq) = line.iter().position(|&b| b == b'=') else { continue };
            let v = line[eq + 1..].iter().take_while(|b| b.is_ascii_digit()).fold(0u32, |a, &d| a * 10 + (d - b'0') as u32).min(255) as u8;
            match &line[..eq] {
                b"dock_bottom" => p.dock_bottom = v != 0,
                b"accent" => p.accent = v.min(12),
                b"custom_wall" => p.custom_wall = v != 0,
                b"wall_top" => p.wall_top = v % 12,
                b"wall_bottom" => p.wall_bottom = v % 12,
                b"pattern" => p.pattern = v.min(2),
                b"icons" => p.icons = v != 0,
                b"seconds" => p.seconds = v != 0,
                b"wallpaper" => p.wallpaper = v,
                b"scale" => p.scale = v,
                b"zone" => p.zone = v.min(104),
                b"hour12" => p.hour12 = v != 0,
                b"show_date" => p.show_date = v != 0,
                _ => {}
            }
        }
        p
    }
}

#[cfg(target_os = "none")]
mod cell {
    use super::Prefs;
    use core::cell::UnsafeCell;
    struct Cell(UnsafeCell<Prefs>);
    // SAFETY: only the single desktop thread touches preferences.
    unsafe impl Sync for Cell {}
    static PREFS: Cell = Cell(UnsafeCell::new(Prefs::DEFAULT));
    pub fn get() -> Prefs {
        unsafe { *PREFS.0.get() }
    }
    pub fn set(p: Prefs) {
        unsafe { *PREFS.0.get() = p }
    }
}

#[cfg(not(target_os = "none"))]
mod cell {
    use super::Prefs;
    std::thread_local! {
        static PREFS: std::cell::Cell<Prefs> = const { std::cell::Cell::new(Prefs::DEFAULT) };
    }
    pub fn get() -> Prefs {
        PREFS.with(|p| p.get())
    }
    pub fn set(p: Prefs) {
        PREFS.with(|c| c.set(p))
    }
}

pub use cell::{get, set};

/// Read the saved preferences, if there are any.
pub fn load() -> Prefs {
    let mut buf = [0u8; 512];
    let text = storage::with_fs(|fs| {
        let e = fs.open(b"/Settings/desktop.cfg")?;
        fs.read(&e, 0, &mut buf)
    });
    let p = match text {
        Some(Ok(n)) => Prefs::decode(&buf[..n]),
        _ => Prefs::DEFAULT,
    };
    set(p);
    p
}

/// Make `p` current and save it.
pub fn save(p: Prefs) {
    set(p);
    let mut buf = [0u8; 512];
    let n = p.encode(&mut buf);
    let _ = storage::with_fs(|fs| {
        let root = fs.root;
        let dir = match fs.find(root, b"Settings") {
            Ok(d) => d,
            Err(_) => fs.mkdir(root, b"Settings")?,
        };
        fs.write_file(dir.cluster, b"desktop.cfg", &buf[..n])
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_through_the_disk() {
        let mut p = Prefs::DEFAULT;
        p.dock_bottom = true;
        p.accent = 5;
        p.custom_wall = true;
        p.pattern = 2;
        p.seconds = true;
        save(p);
        set(Prefs::DEFAULT);
        assert_eq!(load(), p);
        assert_eq!(get(), p);
        set(Prefs::DEFAULT);
    }
}
