//! term: standalone ring-3 GUI Terminal (/bin/term). Runs /bin/<cmd> programs
//! over kernel pipes in an obsidian-black + lavender window with native EV_RESIZE.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

const W: u32 = 640;
const H: u32 = 420;
const BG: u32 = 0x0b0b10;
const BAR: u32 = 0x13131d;
const BORDER: u32 = 0x262638;
const INK: u32 = 0xe8e6f4;
const MUTED: u32 = 0x8b88a2;
const ACCENT: u32 = 0xb4a0ff;

const MAX_LINES: usize = 64;
const LINE_W: usize = 96;

static mut LOG: [[u8; LINE_W]; MAX_LINES] = [[0; LINE_W]; MAX_LINES];
static mut LOG_LEN: [usize; MAX_LINES] = [0; MAX_LINES];

fn push_line(count: &mut usize, text: &[u8]) {
    let log = unsafe { &mut *core::ptr::addr_of_mut!(LOG) };
    let lens = unsafe { &mut *core::ptr::addr_of_mut!(LOG_LEN) };
    if *count >= MAX_LINES {
        for i in 1..MAX_LINES {
            log[i - 1] = log[i];
            lens[i - 1] = lens[i];
        }
        *count = MAX_LINES - 1;
    }
    let n = text.len().min(LINE_W);
    log[*count][..n].copy_from_slice(&text[..n]);
    lens[*count] = n;
    *count += 1;
}

fn run_cmd(count: &mut usize, line: &[u8]) {
    let mut prompt = [0u8; LINE_W];
    prompt[0] = b'$'; prompt[1] = b' ';
    let pn = line.len().min(LINE_W - 2);
    prompt[2..2 + pn].copy_from_slice(&line[..pn]);
    push_line(count, &prompt[..2 + pn]);

    // Split whitespace into argv[0..8]
    let mut argv: [&[u8]; 8] = [b""; 8];
    let mut argc = 0usize;
    for part in line.split(|&c| c == b' ' || c == b'\t') {
        if !part.is_empty() && argc < argv.len() {
            argv[argc] = part;
            argc += 1;
        }
    }
    if argc == 0 { return; }
    if argv[0] == b"clear" { *count = 0; return; }
    if argv[0] == b"cd" {
        let dir = if argc > 1 { argv[1] } else { b"/" };
        if syl::chdir(dir) < 0 { push_line(count, b"cd: no such directory"); }
        return;
    }
    if argv[0] == b"pwd" {
        let mut buf = [0u8; 128];
        if let Some(p) = syl::getcwd(&mut buf) { push_line(count, p); }
        return;
    }

    // Resolve /bin/<cmd> unless already starts with '/'
    let mut path = [0u8; 128];
    let plen = if argv[0].starts_with(b"/") {
        let n = argv[0].len().min(127);
        path[..n].copy_from_slice(&argv[0][..n]);
        n
    } else {
        let pref = b"/bin/";
        let n = argv[0].len().min(122);
        path[..5].copy_from_slice(pref);
        path[5..5 + n].copy_from_slice(&argv[0][..n]);
        5 + n
    };

    let pid = syl::spawn(&path[..plen], &argv[..argc]);
    if pid < 0 {
        push_line(count, b"command not found (try: ls via sh, fetch, media, doom, wander, files)");
        return;
    }
    let _ = syl::wait(pid);
}

fn main(_args: syl::Args) -> i32 {
    let mut win = match syl::Window::open(W, H, b"Terminal (ring-3)") {
        Ok(w) => w,
        Err(_) => return 1,
    };

    let mut count = 0usize;
    push_line(&mut count, b"SyllaslopOS ring-3 Terminal (/bin/term)");
    push_line(&mut count, b"Type any /bin program (e.g. fetch, media, doom, wander, files, calc, clear).");

    let mut input = [0u8; 92];
    let mut ilen = 0usize;
    let mut ev = syl::Event::default();

    loop {
        let (cw, ch) = (win.w, win.h);
        {
            let mut cv = win.canvas();
            cv.clear(BG);
            let log = unsafe { &*core::ptr::addr_of!(LOG) };
            let lens = unsafe { &*core::ptr::addr_of!(LOG_LEN) };
            let visible = (ch.saturating_sub(42) / 18) as usize;
            let start = count.saturating_sub(visible);
            for (row, i) in (start..count).enumerate() {
                let txt = &log[i][..lens[i]];
                let col = if txt.starts_with(b"$ ") { ACCENT } else { INK };
                cv.text(10, 8 + (row as i32) * 18, txt, col, 1);
            }
            let py = ch.saturating_sub(30) as i32;
            cv.fill_rect(0, py, cw, 30, BAR);
            cv.fill_rect(0, py, cw, 1, BORDER);
            cv.text(10, py + 7, b"$ ", ACCENT, 1);
            cv.text(26, py + 7, &input[..ilen], INK, 1);
            let cx = 26 + (ilen as i32) * (syl::FONT_W as i32);
            cv.fill_rect(cx, py + 7, 7, 14, MUTED);
        }
        win.present();

        if syl::win_event(win.id, &mut ev) != 1 {
            break;
        }
        match ev.kind {
            syl::EV_RESIZE => win.resize(ev.a as u32, ev.b as u32, 360, 240),
            syl::EV_KEY => match ev.a {
                0x1b => break,
                0x08 | 0x7f => { if ilen > 0 { ilen -= 1; } }
                0x0d | 0x0a => {
                    let mut cmd = [0u8; 92];
                    cmd[..ilen].copy_from_slice(&input[..ilen]);
                    let n = ilen;
                    ilen = 0;
                    run_cmd(&mut count, &cmd[..n]);
                }
                c if (0x20..=0x7e).contains(&c) && ilen < input.len() => {
                    input[ilen] = c as u8;
                    ilen += 1;
                }
                _ => {}
            },
            _ => {}
        }
    }
    0
}
