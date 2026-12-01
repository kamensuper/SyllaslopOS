//! Appearance's Date & Time page: the time zone (a fixed offset from UTC,
//! changed in 15-minute steps), 12- or 24-hour time, seconds, and whether
//! the Dock shows the date. Every change is saved at once.

use super::canvas::{self, Painter, Style, FACE};
use super::prefs::{self, Prefs};
use super::theme::{self, INK, SOFT_LINE};
use crate::graphics::{Color, Rect, SMALL};

pub fn minus(body: Rect) -> Rect {
    Rect::new(body.x + 120, body.y + 10, 28, 22)
}

pub fn zone_label(body: Rect) -> Rect {
    Rect::new(body.x + 152, body.y + 10, 92, 22)
}

pub fn plus(body: Rect) -> Rect {
    Rect::new(body.x + 248, body.y + 10, 28, 22)
}

/// Back to Moscow time, the default.
pub fn reset(body: Rect) -> Rect {
    Rect::new(body.x + 284, body.y + 10, 104, 22)
}

pub fn sync_button(body: Rect) -> Rect {
    Rect::new(body.x + 14, body.y + 200, 96, 24)
}

pub fn check(body: Rect, i: usize) -> Rect {
    Rect::new(body.x + 14, body.y + 56 + i as u32 * 26, body.w.saturating_sub(28), 22)
}

const CHECKS: [&[u8]; 3] = [b"24-hour clock", b"Show seconds", b"Show the date in the Dock"];

fn flag(p: &Prefs, i: usize) -> bool {
    [!p.hour12, p.seconds, p.show_date][i]
}

/// Apply a click; returns true when something changed (and was saved).
pub fn click(body: Rect, x: u32, y: u32) -> bool {
    if sync_button(body).contains(x, y) {
        let _ = crate::time::sync();
        return true;
    }
    let mut p = prefs::get();
    let before = p;
    if minus(body).contains(x, y) {
        p.set_offset(p.offset() - 15);
    } else if plus(body).contains(x, y) {
        p.set_offset(p.offset() + 15);
    } else if reset(body).contains(x, y) {
        p.set_offset(crate::time::DEFAULT_OFFSET);
    }
    for i in 0..CHECKS.len() {
        if check(body, i).contains(x, y) {
            match i {
                0 => p.hour12 = !p.hour12,
                1 => p.seconds = !p.seconds,
                _ => p.show_date = !p.show_date,
            }
        }
    }
    if p != before {
        prefs::save(p);
        return true;
    }
    false
}

pub fn draw(painter: &mut Painter<'_>, body: Rect, style: &Style) {
    let p = prefs::get();
    painter.fill(body, FACE);
    let plain = |_: u32| FACE;
    painter.label(Rect::new(body.x + 14, body.y + 14, 104, SMALL.h), b"Time zone", &SMALL, INK, None, false, &plain);
    painter.button(minus(body), b"-", FACE, INK, false);
    painter.button(plus(body), b"+", FACE, INK, false);
    painter.button(reset(body), b"Moscow (UTC+3)", FACE, INK, false);
    let label = zone_label(body);
    painter.fill(label, Color(255, 255, 255));
    painter.outline(label, SOFT_LINE);
    let mut buf = [0u8; 16];
    let mut zone = crate::time::Out::new(&mut buf);
    let _ = crate::time::write_zone(&mut zone, p.offset());
    painter.text(canvas::centred(label, zone.text(), &SMALL), zone.text(), &SMALL, 1, INK, Color(255, 255, 255));

    for (i, text) in CHECKS.iter().enumerate() {
        let r = check(body, i);
        let b = Rect::new(r.x, r.y + 3, 16, 16);
        theme::rounded(painter, b, SOFT_LINE, Color(255, 255, 255), Color(240, 238, 232));
        if flag(&p, i) {
            painter.line((b.x as i32 + 3, b.y as i32 + 8), (b.x as i32 + 6, b.y as i32 + 12), 2, style.select);
            painter.line((b.x as i32 + 6, b.y as i32 + 12), (b.x as i32 + 12, b.y as i32 + 4), 2, style.select);
        }
        painter.label(Rect::new(r.x + 24, r.y + 3, r.w.saturating_sub(24), SMALL.h), text, &SMALL, INK, None, false, &plain);
    }

    // What the clock reads with these settings, right now.
    let mut line_buf = [0u8; 64];
    let mut now = crate::time::Out::new(&mut line_buf);
    match crate::time::local(p.offset()) {
        Some(t) => {
            let _ = core::fmt::Write::write_str(&mut now, "Now: ");
            let _ = crate::time::write_long_date(&mut now, &t);
            let _ = core::fmt::Write::write_str(&mut now, ", ");
            let _ = crate::time::write_time(&mut now, &t, p.hour12, p.seconds);
        }
        None => {
            let _ = core::fmt::Write::write_str(&mut now, "The clock cannot be read yet.");
        }
    }
    let y = check(body, CHECKS.len()).y + 10;
    painter.label(Rect::new(body.x + 14, y, body.w.saturating_sub(28), SMALL.h), now.text(), &SMALL, INK, None, true, &plain);
    let note: &[u8] = b"A fixed offset from UTC: it does not change for summer time.";
    painter.label(Rect::new(body.x + 14, y + 22, body.w.saturating_sub(28), SMALL.h), note, &SMALL, Color(110, 110, 120), None, false, &plain);

    // Internet time.
    let sync = sync_button(body);
    painter.button(sync, b"Sync now", FACE, INK, false);
    let mut status_buf = [0u8; 96];
    let mut status = crate::time::Out::new(&mut status_buf);
    let _ = match (crate::time::since_sync(), crate::time::sync_error()) {
        (Some(ms), _) if ms < 60_000 => core::fmt::Write::write_str(&mut status, "Synced just now from pool.ntp.org"),
        (Some(ms), _) => core::fmt::Write::write_fmt(&mut status, format_args!("Synced {} min ago from pool.ntp.org", ms / 60_000)),
        (None, Some(problem)) => core::fmt::Write::write_fmt(&mut status, format_args!("Not synced: {problem}")),
        (None, None) => core::fmt::Write::write_str(&mut status, "Not synced: using the PC clock"),
    };
    painter.label(Rect::new(sync.right() + 10, sync.y + 5, body.right().saturating_sub(sync.right() + 24), SMALL.h), status.text(), &SMALL, INK, None, false, &plain);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zone_steps_by_quarter_hours_and_the_switches_toggle() {
        let body = Rect::new(0, 34, 480, 360);
        prefs::set(Prefs::DEFAULT);
        assert_eq!(prefs::get().offset(), 180);
        let m = minus(body);
        assert!(click(body, m.x + 4, m.y + 4));
        assert_eq!(prefs::get().offset(), 165, "UTC+2:45");
        let pl = plus(body);
        for _ in 0..5 {
            click(body, pl.x + 4, pl.y + 4);
        }
        assert_eq!(prefs::get().offset(), 240, "UTC+4");
        let r = reset(body);
        click(body, r.x + 4, r.y + 4);
        assert_eq!(prefs::get().offset(), 180);
        // The ends hold: UTC+14 is as far east as zones go.
        let mut p = prefs::get();
        p.set_offset(14 * 60);
        prefs::set(p);
        assert!(!click(body, pl.x + 4, pl.y + 4), "no change past UTC+14");
        for i in 0..3 {
            let c = check(body, i);
            assert!(click(body, c.x + 30, c.y + 8));
        }
        let p = prefs::get();
        assert!(p.hour12 && p.seconds && !p.show_date);
        prefs::set(Prefs::DEFAULT);
    }
}
