//! wander: ring-3 Web Browser (/bin/wander). Fetches HTTP/HTTPS pages via
//! nr::NET_GET or local HTML/text files via nr::OPEN/READ, parses headings,
//! paragraphs, and clickable links, and renders in obsidian + lavender.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

const W: u32 = 760;
const H: u32 = 520;
const BG: u32 = 0x0d0d13;
const BAR: u32 = 0x14141f;
const FIELD: u32 = 0x1b1b29;
const BORDER: u32 = 0x2a2a3e;
const INK: u32 = 0xe8e6f4;
const MUTED: u32 = 0x8b88a2;
const ACCENT: u32 = 0xb4a0ff;
const LINK: u32 = 0x93c5fd;
const ERR: u32 = 0xfda4af;

const HOME_HTML: &[u8] = b"<h1>Wander // SyllaslopOS Ring-3 Browser</h1>\
<p>Running in isolated ring-3 userspace over the kernel e1000 + TLS 1.3 stack (nr::NET_GET).</p>\
<h2>Quick Links</h2>\
<p><a href=\"https://example.com/\">https://example.com/</a> - Minimal HTTPS test page</p>\
<p><a href=\"http://neverssl.com/\">http://neverssl.com/</a> - Plain HTTP test page</p>\
<p><a href=\"/README.txt\">/README.txt</a> - Local disk file test</p>\
<h2>Controls</h2>\
<p>Click the address bar to type a URL and hit Enter. Click blue links to navigate. Up/Down scrolls, Esc/q quits.</p>";

static mut RAW_BUF: [u8; 256 * 1024] = [0u8; 256 * 1024];

#[derive(Clone, Copy)]
enum LineKind { Text, Heading, Link(usize) }

#[derive(Clone, Copy)]
struct DocLine {
    kind: LineKind,
    text: [u8; 96],
    len: usize,
}
impl DocLine {
    const EMPTY: Self = Self { kind: LineKind::Text, text: [0; 96], len: 0 };
}

#[derive(Clone, Copy)]
struct LinkTarget {
    href: [u8; 160],
    len: usize,
}
impl LinkTarget {
    const EMPTY: Self = Self { href: [0; 160], len: 0 };
}

const MAX_LINES: usize = 320;
const MAX_LINKS: usize = 64;
static mut LINES: [DocLine; MAX_LINES] = [DocLine::EMPTY; MAX_LINES];
static mut LINKS: [LinkTarget; MAX_LINKS] = [LinkTarget::EMPTY; MAX_LINKS];

fn parse_html(raw: &[u8], cols: usize) -> (usize, usize) {
    let lines = unsafe { &mut *core::ptr::addr_of_mut!(LINES) };
    let links = unsafe { &mut *core::ptr::addr_of_mut!(LINKS) };
    let (mut nlines, mut nlinks) = (0usize, 0usize);
    let max_c = cols.clamp(24, 94);

    let mut cur = [0u8; 96];
    let mut clen = 0usize;
    let mut kind = LineKind::Text;
    let mut in_skip = false; // <script> / <style>

    let flush = |lines: &mut [DocLine; MAX_LINES], nlines: &mut usize, cur: &mut [u8; 96], clen: &mut usize, k: LineKind| {
        if *clen == 0 || *nlines >= MAX_LINES { *clen = 0; return; }
        let l = &mut lines[*nlines];
        l.kind = k;
        l.text[..*clen].copy_from_slice(&cur[..*clen]);
        l.len = *clen;
        *nlines += 1;
        *clen = 0;
    };

    let mut i = 0usize;
    while i < raw.len() && nlines < MAX_LINES {
        if raw[i] == b'<' {
            let start = i + 1;
            while i < raw.len() && raw[i] != b'>' { i += 1; }
            let tag = &raw[start..i.min(raw.len())];
            if i < raw.len() { i += 1; }
            let tname = tag.split(|&c| c == b' ' || c == b'\t' || c == b'\n').next().unwrap_or(b"");
            if tname.eq_ignore_ascii_case(b"script") || tname.eq_ignore_ascii_case(b"style") {
                in_skip = true;
            } else if tname.eq_ignore_ascii_case(b"/script") || tname.eq_ignore_ascii_case(b"/style") {
                in_skip = false;
            } else if tname.eq_ignore_ascii_case(b"h1") || tname.eq_ignore_ascii_case(b"h2") || tname.eq_ignore_ascii_case(b"h3") {
                flush(lines, &mut nlines, &mut cur, &mut clen, kind);
                kind = LineKind::Heading;
            } else if tname.eq_ignore_ascii_case(b"/h1") || tname.eq_ignore_ascii_case(b"/h2") || tname.eq_ignore_ascii_case(b"/h3")
                || tname.eq_ignore_ascii_case(b"p") || tname.eq_ignore_ascii_case(b"/p")
                || tname.eq_ignore_ascii_case(b"br") || tname.eq_ignore_ascii_case(b"li")
                || tname.eq_ignore_ascii_case(b"div") || tname.eq_ignore_ascii_case(b"/div") {
                flush(lines, &mut nlines, &mut cur, &mut clen, kind);
                kind = LineKind::Text;
            } else if tname.eq_ignore_ascii_case(b"a") && nlinks < MAX_LINKS {
                // Extract href="..."
                if let Some(pos) = tag.windows(5).position(|w| w.eq_ignore_ascii_case(b"href=")) {
                    let rest = &tag[pos + 5..];
                    let (q, body) = if rest.starts_with(b"\"") { (b'"', &rest[1..]) }
                        else if rest.starts_with(b"'") { (b'\'', &rest[1..]) }
                        else { (b' ', rest) };
                    let end = body.iter().position(|&c| c == q).unwrap_or(body.len());
                    let href = &body[..end.min(160)];
                    if !href.is_empty() {
                        flush(lines, &mut nlines, &mut cur, &mut clen, kind);
                        let id = nlinks;
                        links[id].href[..href.len()].copy_from_slice(href);
                        links[id].len = href.len();
                        nlinks += 1;
                        kind = LineKind::Link(id);
                    }
                }
            } else if tname.eq_ignore_ascii_case(b"/a") {
                flush(lines, &mut nlines, &mut cur, &mut clen, kind);
                kind = LineKind::Text;
            }
            continue;
        }
        if in_skip { i += 1; continue; }
        let mut ch = raw[i];
        i += 1;
        if ch == b'\r' || ch == b'\n' || ch == b'\t' { ch = b' '; }
        if ch == b' ' && (clen == 0 || cur[clen - 1] == b' ') { continue; }
        if ch < 0x20 || ch > 0x7e { continue; }
        if clen >= max_c {
            flush(lines, &mut nlines, &mut cur, &mut clen, kind);
        }
        cur[clen] = ch;
        clen += 1;
    }
    flush(lines, &mut nlines, &mut cur, &mut clen, kind);
    (nlines, nlinks)
}

fn load_url(url: &[u8]) -> (usize, &'static [u8]) {
    let raw = unsafe { &mut *core::ptr::addr_of_mut!(RAW_BUF) };
    if url.is_empty() || url == b"about:home" {
        let n = HOME_HTML.len();
        raw[..n].copy_from_slice(HOME_HTML);
        return (n, b"Home");
    }
    if url.starts_with(b"/") {
        let fd = syl::open(url);
        if fd < 0 {
            let msg = b"<h1>File Not Found</h1><p>Could not open local file.</p>";
            raw[..msg.len()].copy_from_slice(msg);
            return (msg.len(), b"File error");
        }
        let mut total = 0usize;
        while total < raw.len() {
            let r = syl::read(fd as u64, &mut raw[total..]);
            if r <= 0 { break; }
            total += r as usize;
        }
        let _ = syl::close(fd as u64);
        return (total, b"Local file");
    }
    let n = syl::net_get(url, raw);
    if n < 0 {
        let msg = b"<h1>Network Error</h1><p>Could not fetch URL via nr::NET_GET (check e1000 / URL).</p>";
        raw[..msg.len()].copy_from_slice(msg);
        return (msg.len(), b"Fetch failed");
    }
    (n as usize, b"Loaded")
}

fn draw(
    cv: &mut syl::Canvas,
    cw: u32,
    ch: u32,
    url: &[u8],
    editing: bool,
    status: &[u8],
    nlines: usize,
    scroll: usize,
) {
    cv.clear(BG);
    // Top toolbar
    cv.fill_rect(0, 0, cw, 40, BAR);
    cv.fill_rect(0, 39, cw, 1, BORDER);

    // Home + Go buttons
    cv.fill_rect(8, 7, 52, 26, FIELD);
    cv.text(18, 13, b"Home", ACCENT, 1);

    let ax = 68i32;
    let aw = cw.saturating_sub(140).max(120);
    cv.fill_rect(ax, 7, aw, 26, FIELD);
    cv.fill_rect(ax, 7, aw, 1, if editing { ACCENT } else { BORDER });
    cv.fill_rect(ax, 32, aw, 1, if editing { ACCENT } else { BORDER });
    let max_u = (aw.saturating_sub(16) / syl::FONT_W) as usize;
    let u_slice = if url.len() > max_u { &url[url.len() - max_u..] } else { url };
    cv.text(ax + 8, 13, u_slice, INK, 1);

    let gx = ax + aw as i32 + 8;
    cv.fill_rect(gx, 7, 56, 26, 0x261f42);
    cv.text(gx + 18, 13, b"Go", ACCENT, 1);

    // Document viewport
    let lines = unsafe { &*core::ptr::addr_of!(LINES) };
    let rows = (ch.saturating_sub(68) / 20) as usize;
    for r in 0..rows {
        let idx = scroll + r;
        if idx >= nlines { break; }
        let l = &lines[idx];
        let y = 48 + (r as i32) * 20;
        let color = match l.kind {
            LineKind::Heading => ACCENT,
            LineKind::Link(_) => LINK,
            LineKind::Text => INK,
        };
        cv.text(14, y, &l.text[..l.len], color, 1);
    }

    // Status bar
    let sy = ch.saturating_sub(22) as i32;
    cv.fill_rect(0, sy, cw, 22, BAR);
    cv.fill_rect(0, sy, cw, 1, BORDER);
    cv.text(10, sy + 4, status, if status == b"Fetch failed" { ERR } else { MUTED }, 1);
}

fn main(args: syl::Args) -> i32 {
    let mut win = match syl::Window::open(W, H, b"Wander") {
        Ok(w) => w,
        Err(_) => return 1,
    };

    let mut url = [0u8; 160];
    let initial = args.get(1).unwrap_or(b"about:home");
    let mut ulen = initial.len().min(url.len());
    url[..ulen].copy_from_slice(&initial[..ulen]);

    let (mut raw_len, mut status) = load_url(&url[..ulen]);
    let cols = ((win.w.saturating_sub(28)) / syl::FONT_W) as usize;
    let raw = unsafe { &*core::ptr::addr_of!(RAW_BUF) };
    let (mut nlines, mut _nlinks) = parse_html(&raw[..raw_len], cols);
    let mut scroll = 0usize;
    let mut editing = false;

    let mut ev = syl::Event::default();
    loop {
        let (cw, ch) = (win.w, win.h);
        {
            let mut cv = win.canvas();
            draw(&mut cv, cw, ch, &url[..ulen], editing, status, nlines, scroll);
        }
        win.present();

        if syl::win_event(win.id, &mut ev) != 1 {
            break;
        }
        match ev.kind {
            syl::EV_RESIZE => {
                win.resize(ev.a as u32, ev.b as u32, 420, 300);
                let c = ((win.w.saturating_sub(28)) / syl::FONT_W) as usize;
                let (nl, nlk) = parse_html(&raw[..raw_len], c);
                nlines = nl; _nlinks = nlk;
            }
            syl::EV_DOWN => {
                let (x, y) = (ev.a, ev.b);
                if y < 40 {
                    if x < 64 {
                        editing = false;
                        ulen = 10;
                        url[..10].copy_from_slice(b"about:home");
                        let (rl, st) = load_url(&url[..ulen]);
                        raw_len = rl; status = st; scroll = 0;
                        let c = ((win.w.saturating_sub(28)) / syl::FONT_W) as usize;
                        let (nl, nlk) = parse_html(&raw[..raw_len], c);
                        nlines = nl; _nlinks = nlk;
                    } else if x >= (win.w as i32) - 68 {
                        editing = false;
                        let (rl, st) = load_url(&url[..ulen]);
                        raw_len = rl; status = st; scroll = 0;
                        let c = ((win.w.saturating_sub(28)) / syl::FONT_W) as usize;
                        let (nl, nlk) = parse_html(&raw[..raw_len], c);
                        nlines = nl; _nlinks = nlk;
                    } else {
                        editing = true;
                    }
                } else {
                    editing = false;
                    let row = ((y - 48) / 20) as usize;
                    let idx = scroll + row;
                    let lines = unsafe { &*core::ptr::addr_of!(LINES) };
                    let links = unsafe { &*core::ptr::addr_of!(LINKS) };
                    if idx < nlines {
                        if let LineKind::Link(lid) = lines[idx].kind {
                            let target = &links[lid];
                            ulen = target.len.min(url.len());
                            url[..ulen].copy_from_slice(&target.href[..ulen]);
                            let (rl, st) = load_url(&url[..ulen]);
                            raw_len = rl; status = st; scroll = 0;
                            let c = ((win.w.saturating_sub(28)) / syl::FONT_W) as usize;
                            let (nl, nlk) = parse_html(&raw[..raw_len], c);
                            nlines = nl; _nlinks = nlk;
                        }
                    }
                }
            }
            syl::EV_KEY => {
                if editing {
                    match ev.a {
                        0x1b => editing = false,
                        0x08 | 0x7f => { if ulen > 0 { ulen -= 1; } }
                        0x0d | 0x0a => {
                            editing = false;
                            let (rl, st) = load_url(&url[..ulen]);
                            raw_len = rl; status = st; scroll = 0;
                            let c = ((win.w.saturating_sub(28)) / syl::FONT_W) as usize;
                            let (nl, nlk) = parse_html(&raw[..raw_len], c);
                            nlines = nl; _nlinks = nlk;
                        }
                        c if (0x20..=0x7e).contains(&c) && ulen < url.len() => {
                            url[ulen] = c as u8;
                            ulen += 1;
                        }
                        _ => {}
                    }
                } else {
                    match ev.a {
                        0x1b | 0x71 | 0x51 => break,
                        0x101 | 0x6b => scroll = scroll.saturating_sub(3),
                        0x102 | 0x6a => if scroll + 3 < nlines { scroll += 3; },
                        0x6c => editing = true, // 'l' focuses address bar
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    0
}
