//! Wander, Syllaslop's web engine. It reads HTML in one streaming pass,
//! styles elements with a small CSS subset and lays text out in blocks and
//! wrapped lines, producing runs of text and filled boxes that the Browser
//! paints. Scripts run in `js`, a deliberately tiny interpreter.
//!
//! There is no heap: a `Page` is one fixed-size block of storage, and every
//! table has a cap. What does not fit is dropped, never overflowed.
//!
//! CSS: rules are `tag`, `.class`, `#id` or a compound of them, in comma
//! lists; for a descendant selector only the last part is matched. Rules
//! apply in source order (no specificity), then the `style` attribute.
//! Properties: color, background(-color), font-size, font-weight,
//! text-align, text-decoration, margin(-top/-bottom/-left), padding,
//! border(-color), display.

pub mod js;
pub mod pages;

use crate::graphics::{mix, Color, Font, Rect, BODY, SMALL};

pub const SOURCE: usize = 192 * 1024;
const POOL: usize = 96 * 1024;
const MAX_RUNS: usize = 6000;
const MAX_FILLS: usize = 768;
/// RGB bytes shared by a page's images (about 512 x 680 pixels in all).
pub const IMG_POOL: usize = 1024 * 1024;
pub const MAX_IMAGES: usize = 12;
const MAX_PICS: usize = 64;
const SRC: usize = 192;
const MAX_LINKS: usize = 512;
const MAX_RULES: usize = 160;
const CSS: usize = 24 * 1024;
const DEPTH: usize = 48;
const NAME: usize = 12;

pub const INK: Color = Color(20, 20, 28);
pub const PAPER: Color = Color(255, 255, 255);
pub const LINK: Color = Color(28, 72, 196);

/// A piece of text on one line in one style.
#[derive(Clone, Copy)]
pub struct Run {
    pub x: u32,
    pub y: u32,
    start: u32,
    pub len: u16,
    pub big: bool,
    pub small: bool,
    pub bold: bool,
    pub underline: bool,
    pub color: Color,
    /// What is behind the text, for anti-aliasing.
    pub back: Color,
    /// 1 + index of the link this text belongs to, or 0.
    pub link: u16,
}

impl Run {
    pub fn font(&self) -> &'static Font {
        if self.small {
            &SMALL
        } else {
            &BODY
        }
    }
    pub fn scale(&self) -> u32 {
        if self.big {
            2
        } else {
            1
        }
    }
    pub fn w(&self) -> u32 {
        self.len as u32 * self.font().w * self.scale()
    }
    pub fn h(&self) -> u32 {
        self.font().h * self.scale()
    }
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w(), self.h())
    }
}

/// An image placed on the page: where, and which stored picture.
#[derive(Clone, Copy)]
pub struct Pic {
    pub rect: Rect,
    pub slot: u8,
}

/// A fetched image: its `src` as written, and its pixels in the pool
/// (or `ok == false` if it could not be fetched or decoded).
#[derive(Clone, Copy)]
pub struct Picture {
    src: [u8; SRC],
    src_len: u8,
    pub w: u32,
    pub h: u32,
    at: usize,
    pub ok: bool,
}

/// The images of the current page. All-zero is empty.
pub struct Images {
    pool: [u8; IMG_POOL],
    used: usize,
    list: [Picture; MAX_IMAGES],
    pub count: usize,
}

fn fnv(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, &b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

impl Images {
    pub fn clear(&mut self) {
        self.used = 0;
        self.count = 0;
    }

    pub fn find(&self, src: &[u8]) -> Option<usize> {
        self.list[..self.count].iter().position(|p| &p.src[..p.src_len as usize] == src)
    }

    pub fn get(&self, slot: usize) -> &Picture {
        &self.list[slot]
    }

    /// Record `src`; `decode(pixels, factor)` fills `w/factor x h/factor`
    /// RGB pixels, reduced by `factor` so the picture fits what is left of
    /// the pool. A failed decode is remembered too, so it is not refetched.
    pub fn add(&mut self, src: &[u8], size: Option<(u32, u32)>, decode: impl FnOnce(&mut [u8], u32) -> bool) -> bool {
        if self.count == MAX_IMAGES || src.len() > SRC {
            return false;
        }
        let mut entry = Picture { src: [0; SRC], src_len: src.len() as u8, w: 0, h: 0, at: self.used, ok: false };
        entry.src[..src.len()].copy_from_slice(src);
        if let Some((w, h)) = size {
            let room = (IMG_POOL - self.used) as u64;
            let mut k = 1u32;
            while k < 64 && (w.div_ceil(k) as u64 * h.div_ceil(k) as u64 * 3) > room {
                k += 1;
            }
            let (rw, rh) = (w.div_ceil(k), h.div_ceil(k));
            let need = (rw * rh * 3) as usize;
            if need as u64 <= room && decode(&mut self.pool[self.used..self.used + need], k) {
                entry.w = rw;
                entry.h = rh;
                entry.ok = true;
                self.used += need;
            }
        }
        self.list[self.count] = entry;
        self.count += 1;
        entry.ok
    }

    pub fn pixel(&self, slot: usize, x: u32, y: u32) -> Color {
        let p = &self.list[slot];
        let i = p.at + ((y.min(p.h - 1) * p.w + x.min(p.w - 1)) * 3) as usize;
        Color(self.pool[i], self.pool[i + 1], self.pool[i + 2])
    }
}

#[derive(Clone, Copy)]
struct Known {
    hash: u32,
    w: u32,
    h: u32,
    slot: u8,
    ok: bool,
}

#[derive(Clone, Copy)]
pub struct Fill {
    pub rect: Rect,
    pub color: Color,
}

#[derive(Clone, Copy)]
struct Span {
    start: u32,
    len: u16,
}

#[derive(Clone, Copy)]
struct Rule {
    tag: [u8; NAME],
    tag_len: u8,
    class: [u8; 24],
    class_len: u8,
    id: [u8; 24],
    id_len: u8,
    decls: Span,
}

/// Layout results: the runs, boxes and links of the page.
pub struct Out {
    pub runs: [Run; MAX_RUNS],
    pub nruns: usize,
    pub fills: [Fill; MAX_FILLS],
    pub nfills: usize,
    pool: [u8; POOL],
    pool_len: usize,
    links: [Span; MAX_LINKS],
    nlinks: usize,
    pub height: u32,
    pub background: Color,
    pub has_background: bool,
    pub title: [u8; 80],
    pub title_len: usize,
    pub pics: [Pic; MAX_PICS],
    pub npics: usize,
    known: [Known; MAX_IMAGES],
    nknown: usize,
    /// Image sources the layout met but the page has not fetched yet.
    wanted: [[u8; SRC]; 8],
    wanted_len: [u8; 8],
    pub nwanted: usize,
}

impl Out {
    pub fn wanted(&self, i: usize) -> &[u8] {
        &self.wanted[i][..self.wanted_len[i] as usize]
    }
}

/// One page: its source, styles, script state and layout.
pub struct Page {
    pub source: [u8; SOURCE],
    pub source_len: usize,
    pub url: [u8; 256],
    pub url_len: usize,
    rules: [Rule; MAX_RULES],
    nrules: usize,
    css: [u8; CSS],
    css_len: usize,
    pub js: js::Js,
    pub out: Out,
    pub images: Images,
    pub width: u32,
}

/// The storage for the one page the Browser shows. The kernel has no heap,
/// so it lives in a static that is handed out once.
#[cfg(target_os = "none")]
pub fn page() -> Option<&'static mut Page> {
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicBool, Ordering};
    struct Cell(UnsafeCell<Page>);
    // SAFETY: TAKEN guarantees the only reference is handed out once.
    unsafe impl Sync for Cell {}
    static PAGE: Cell = Cell(UnsafeCell::new(unsafe { core::mem::zeroed() }));
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if TAKEN.swap(true, Ordering::AcqRel) {
        return None;
    }
    // SAFETY: see above; every field of Page is valid when all zero.
    Some(unsafe { &mut *PAGE.0.get() })
}

/// On the host each caller gets its own zeroed page.
#[cfg(not(target_os = "none"))]
pub fn page() -> Option<&'static mut Page> {
    let layout = std::alloc::Layout::new::<Page>();
    // SAFETY: every field of Page is valid when all zero; leaked on purpose.
    unsafe {
        let raw = std::alloc::alloc_zeroed(layout) as *mut Page;
        if raw.is_null() {
            None
        } else {
            Some(&mut *raw)
        }
    }
}

impl Page {
    pub fn url(&self) -> &[u8] {
        &self.url[..self.url_len]
    }

    pub fn set_url(&mut self, url: &[u8]) {
        let n = url.len().min(self.url.len());
        self.url[..n].copy_from_slice(&url[..n]);
        self.url_len = n;
    }

    /// Replace the source with `html` (truncated to fit).
    pub fn load(&mut self, html: &[u8]) {
        let n = html.len().min(SOURCE);
        self.source[..n].copy_from_slice(&html[..n]);
        self.source_len = n;
        self.width = 0;
    }

    pub fn title(&self) -> &[u8] {
        &self.out.title[..self.out.title_len]
    }

    /// The text of run `run`.
    pub fn text(&self, run: &Run) -> &[u8] {
        let start = run.start as usize;
        &self.out.pool[start..start + run.len as usize]
    }

    /// The `href` of link `link` (a `Run::link` value).
    pub fn href(&self, link: u16) -> Option<&[u8]> {
        let span = self.out.links.get(usize::from(link).checked_sub(1)?)?;
        let start = span.start as usize;
        Some(&self.out.pool[start..start + span.len as usize])
    }

    /// The link under (x, y) in page coordinates.
    pub fn link_at(&self, x: u32, y: u32) -> Option<&[u8]> {
        let run = self.out.runs[..self.out.nruns]
            .iter()
            .find(|run| run.link != 0 && run.rect().contains(x, y))?;
        self.href(run.link)
    }

    /// Lay the page out `width` pixels wide, running its scripts.
    pub fn layout(&mut self, width: u32) {
        self.width = width;
        self.js.reset();
        let Page {
            source,
            source_len,
            rules,
            nrules,
            css,
            css_len,
            js,
            out,
            images,
            ..
        } = self;
        out.npics = 0;
        out.nwanted = 0;
        out.nknown = images.count;
        for (slot, p) in images.list[..images.count].iter().enumerate() {
            out.known[slot] = Known { hash: fnv(&p.src[..p.src_len as usize]), w: p.w, h: p.h, slot: slot as u8, ok: p.ok };
        }
        let source = &source[..*source_len];
        out.nruns = 0;
        out.nfills = 0;
        out.pool_len = 0;
        out.nlinks = 0;
        out.title_len = 0;
        out.has_background = false;
        out.background = PAPER;
        *css_len = 0;
        *nrules = 0;
        gather_css(source, css, css_len);
        parse_rules(&css[..*css_len], rules, nrules);
        let sheet = Sheet {
            css: &css[..*css_len],
            rules: &rules[..*nrules],
        };
        let mut flow = Flow::new(width);
        flow.run(out, &sheet, js, source, 0);
        flow.newline(out);
        out.height = flow.y + 8;
        if js.title_len > 0 {
            out.title[..js.title_len].copy_from_slice(&js.title[..js.title_len]);
            out.title_len = js.title_len;
        }
    }
}

// ---------------------------------------------------------------- HTML lexing

enum Tok<'a> {
    Open(&'a [u8], &'a [u8]),
    Close(&'a [u8]),
    Text(&'a [u8]),
}

struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

fn starts_ci(s: &[u8], prefix: &[u8]) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn find(s: &[u8], needle: &[u8]) -> Option<usize> {
    (0..=s.len().checked_sub(needle.len())?).find(|&i| &s[i..i + needle.len()] == needle)
}

fn find_ci(s: &[u8], needle: &[u8]) -> Option<usize> {
    (0..=s.len().checked_sub(needle.len())?).find(|&i| starts_ci(&s[i..], needle))
}

impl<'a> Lexer<'a> {
    fn next(&mut self) -> Option<Tok<'a>> {
        loop {
            let s = self.s;
            let rest = s.get(self.i..).filter(|r| !r.is_empty())?;
            if rest[0] != b'<' {
                let end = rest.iter().position(|&b| b == b'<').unwrap_or(rest.len());
                self.i += end;
                return Some(Tok::Text(&rest[..end]));
            }
            if rest.starts_with(b"<!--") {
                self.i += find(&rest[4..], b"-->").map_or(rest.len(), |p| p + 7);
                continue;
            }
            let second = rest.get(1).copied().unwrap_or(0);
            if second == b'!' || second == b'?' {
                self.i += rest.iter().position(|&b| b == b'>').map_or(rest.len(), |p| p + 1);
                continue;
            }
            let closing = second == b'/';
            let body = &rest[if closing { 2 } else { 1 }..];
            if !body.first().is_some_and(|b| b.is_ascii_alphabetic()) {
                self.i += 1;
                return Some(Tok::Text(&rest[..1]));
            }
            let name_len = body
                .iter()
                .position(|&b| !(b.is_ascii_alphanumeric() || b == b'-'))
                .unwrap_or(body.len());
            // The tag ends at the first '>' outside quotes.
            let mut quote = 0u8;
            let mut end = body.len();
            for (k, &b) in body.iter().enumerate().skip(name_len) {
                if quote != 0 {
                    if b == quote {
                        quote = 0;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = b;
                } else if b == b'>' {
                    end = k;
                    break;
                }
            }
            let consumed = (if closing { 2 } else { 1 }) + end + 1;
            self.i += consumed.min(rest.len());
            let name = &body[..name_len];
            return Some(if closing {
                Tok::Close(name)
            } else {
                Tok::Open(name, &body[name_len..end])
            });
        }
    }

    /// The raw text up to `</name`, for script, style, title and textarea.
    fn raw(&mut self, name: &[u8]) -> &'a [u8] {
        let rest = &self.s[self.i.min(self.s.len())..];
        let mut close = [0u8; NAME + 2];
        close[0] = b'<';
        close[1] = b'/';
        let n = name.len().min(NAME);
        close[2..2 + n].copy_from_slice(&name[..n]);
        let end = find_ci(rest, &close[..2 + n]).unwrap_or(rest.len());
        let after = rest[end..].iter().position(|&b| b == b'>').map_or(rest.len(), |p| end + p + 1);
        self.i += after;
        &rest[..end]
    }
}

/// The value of attribute `key` in a tag's attribute text.
fn attr<'a>(attrs: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let mut i = 0;
    while i < attrs.len() {
        while i < attrs.len() && (attrs[i].is_ascii_whitespace() || attrs[i] == b'/') {
            i += 1;
        }
        let start = i;
        while i < attrs.len() && !matches!(attrs[i], b'=' | b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>') {
            i += 1;
        }
        let name = &attrs[start..i];
        while i < attrs.len() && attrs[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value: &[u8] = b"";
        if i < attrs.len() && attrs[i] == b'=' {
            i += 1;
            while i < attrs.len() && attrs[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < attrs.len() && (attrs[i] == b'"' || attrs[i] == b'\'') {
                let q = attrs[i];
                let vs = i + 1;
                let ve = attrs[vs..].iter().position(|&b| b == q).map_or(attrs.len(), |p| vs + p);
                value = &attrs[vs..ve];
                i = ve + 1;
            } else {
                let vs = i;
                while i < attrs.len() && !attrs[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = &attrs[vs..i];
            }
        }
        if !name.is_empty() && name.eq_ignore_ascii_case(key) {
            return Some(value);
        }
        if i == start {
            i += 1;
        }
    }
    None
}

fn lower(name: &[u8]) -> ([u8; NAME], usize) {
    let mut out = [0u8; NAME];
    let n = name.len().min(NAME);
    for (o, b) in out.iter_mut().zip(name) {
        *o = b.to_ascii_lowercase();
    }
    (out, n)
}

// ---------------------------------------------------------------------- CSS

fn gather_css(source: &[u8], css: &mut [u8; CSS], len: &mut usize) {
    let mut lexer = Lexer { s: source, i: 0 };
    while let Some(tok) = lexer.next() {
        if let Tok::Open(name, _) = tok {
            let (tag, n) = lower(name);
            match &tag[..n] {
                b"style" => {
                    let text = lexer.raw(b"style");
                    let room = CSS - *len;
                    let take = text.len().min(room.saturating_sub(1));
                    css[*len..*len + take].copy_from_slice(&text[..take]);
                    *len += take;
                    if *len < CSS {
                        css[*len] = b'\n';
                        *len += 1;
                    }
                }
                b"script" | b"title" | b"textarea" => {
                    lexer.raw(&tag[..n]);
                }
                _ => {}
            }
        }
    }
}

fn trim(mut s: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = s {
        if first.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = s {
        if last.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    s
}

fn strip_comments(css: &[u8], at: usize) -> usize {
    // Returns the index after a /* comment */ starting at `at`.
    find(&css[at + 2..], b"*/").map_or(css.len(), |p| at + 2 + p + 2)
}

fn parse_rules(css: &[u8], rules: &mut [Rule; MAX_RULES], count: &mut usize) {
    let mut i = 0;
    while i < css.len() {
        if css[i..].starts_with(b"/*") {
            i = strip_comments(css, i);
            continue;
        }
        if css[i] == b'@' {
            // Skip at-rules: to ';' or a balanced block.
            let mut depth = 0;
            while i < css.len() {
                match css[i] {
                    b';' if depth == 0 => {
                        i += 1;
                        break;
                    }
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth <= 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        let Some(open) = css[i..].iter().position(|&b| b == b'{') else {
            break;
        };
        let selectors = &css[i..i + open];
        let body_start = i + open + 1;
        let close = css[body_start..].iter().position(|&b| b == b'}').map_or(css.len(), |p| body_start + p);
        let decls = Span {
            start: body_start as u32,
            len: (close - body_start).min(u16::MAX as usize) as u16,
        };
        for selector in selectors.split(|&b| b == b',') {
            let selector = trim(selector);
            // Only the last compound of a descendant selector is matched.
            let last = selector
                .rsplit(|&b| b.is_ascii_whitespace() || b == b'>')
                .next()
                .unwrap_or(selector);
            if last.is_empty() || *count >= MAX_RULES {
                continue;
            }
            let mut rule = Rule {
                tag: [0; NAME],
                tag_len: 0,
                class: [0; 24],
                class_len: 0,
                id: [0; 24],
                id_len: 0,
                decls,
            };
            let mut part = 0u8; // 0 tag, 1 class, 2 id, 3 unsupported
            let mut k = 0;
            let mut ok = true;
            while k < last.len() {
                let b = last[k];
                match b {
                    b'.' => part = 1,
                    b'#' => part = 2,
                    b':' | b'[' => {
                        // Pseudo-classes and attribute selectors never match.
                        if &last[k..] != b":link" {
                            ok = false;
                        }
                        break;
                    }
                    b'*' => {}
                    _ => {
                        let c = b.to_ascii_lowercase();
                        match part {
                            0 if (rule.tag_len as usize) < NAME => {
                                rule.tag[rule.tag_len as usize] = c;
                                rule.tag_len += 1;
                            }
                            1 if (rule.class_len as usize) < 24 => {
                                rule.class[rule.class_len as usize] = b;
                                rule.class_len += 1;
                            }
                            2 if (rule.id_len as usize) < 24 => {
                                rule.id[rule.id_len as usize] = b;
                                rule.id_len += 1;
                            }
                            _ => {}
                        }
                    }
                }
                k += 1;
            }
            if ok {
                rules[*count] = rule;
                *count += 1;
            }
        }
        i = close + 1;
    }
}

struct Sheet<'a> {
    css: &'a [u8],
    rules: &'a [Rule],
}

fn named(name: &[u8]) -> Option<Color> {
    let table: [(&[u8], Color); 30] = [
        (b"black", Color(0, 0, 0)),
        (b"white", Color(255, 255, 255)),
        (b"red", Color(220, 30, 30)),
        (b"green", Color(0, 128, 0)),
        (b"blue", Color(0, 0, 238)),
        (b"navy", Color(0, 0, 128)),
        (b"teal", Color(0, 128, 128)),
        (b"maroon", Color(128, 0, 0)),
        (b"purple", Color(128, 0, 128)),
        (b"orange", Color(255, 165, 0)),
        (b"yellow", Color(255, 255, 0)),
        (b"lime", Color(0, 255, 0)),
        (b"aqua", Color(0, 255, 255)),
        (b"cyan", Color(0, 255, 255)),
        (b"fuchsia", Color(255, 0, 255)),
        (b"magenta", Color(255, 0, 255)),
        (b"olive", Color(128, 128, 0)),
        (b"silver", Color(192, 192, 192)),
        (b"gray", Color(128, 128, 128)),
        (b"grey", Color(128, 128, 128)),
        (b"darkgray", Color(169, 169, 169)),
        (b"lightgray", Color(211, 211, 211)),
        (b"lightgrey", Color(211, 211, 211)),
        (b"whitesmoke", Color(245, 245, 245)),
        (b"darkblue", Color(0, 0, 139)),
        (b"darkred", Color(139, 0, 0)),
        (b"darkgreen", Color(0, 100, 0)),
        (b"gold", Color(255, 215, 0)),
        (b"brown", Color(165, 42, 42)),
        (b"pink", Color(255, 192, 203)),
    ];
    table.iter().find(|(n, _)| name.eq_ignore_ascii_case(n)).map(|&(_, c)| c)
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// A colour from `#rgb`, `#rrggbb`, `rgb(r, g, b)` or a name.
pub fn parse_color(value: &[u8]) -> Option<Color> {
    let v = trim(value);
    if let Some(digits) = v.strip_prefix(b"#") {
        let d: [Option<u8>; 6] = core::array::from_fn(|i| digits.get(i).and_then(|&b| hex(b)));
        return match digits.len() {
            3 => Some(Color(d[0]? * 17, d[1]? * 17, d[2]? * 17)),
            6 | 8 => Some(Color(d[0]? * 16 + d[1]?, d[2]? * 16 + d[3]?, d[4]? * 16 + d[5]?)),
            _ => None,
        };
    }
    if starts_ci(v, b"rgb") {
        let open = v.iter().position(|&b| b == b'(')?;
        let mut parts = v[open + 1..].split(|&b| b == b',' || b == b')' || b == b' ').filter(|p| !p.is_empty());
        let mut take = || number(parts.next()?).map(|n| n.clamp(0, 255) as u8);
        return Some(Color(take()?, take()?, take()?));
    }
    named(v)
}

fn number(s: &[u8]) -> Option<i32> {
    let s = trim(s);
    let (neg, digits) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    let end = digits.iter().position(|b| !b.is_ascii_digit()).unwrap_or(digits.len());
    if end == 0 {
        return None;
    }
    let mut n: i32 = 0;
    for &b in &digits[..end] {
        n = n.saturating_mul(10).saturating_add((b - b'0') as i32);
    }
    Some(if neg { -n } else { n })
}

/// A length in pixels: `12px`, `1em` (16 px), `0`; anything else is 0.
fn length(s: &[u8]) -> u32 {
    let s = trim(s);
    let n = number(s).unwrap_or(0).max(0) as u32;
    let unit_at = s.iter().position(|b| b.is_ascii_alphabetic() || *b == b'%').unwrap_or(s.len());
    match &s[unit_at..] {
        u if starts_ci(u, b"em") || starts_ci(u, b"rem") => n * 16,
        u if u.starts_with(b"%") => 0,
        _ => n.min(400),
    }
}

// ------------------------------------------------------------------- styles

#[derive(Clone, Copy)]
struct Style {
    color: Color,
    canvas: Color,
    big: bool,
    small: bool,
    bold: bool,
    underline: bool,
    center: bool,
    pre: bool,
    hidden: bool,
    link: u16,
}

#[derive(Clone, Copy, Default)]
struct Boxy {
    block: bool,
    top: u32,
    bottom: u32,
    left: u32,
    pad: u32,
    back: Option<Color>,
    border: Option<Color>,
}

fn declare(css: &[u8], style: &mut Style, boxy: &mut Boxy) {
    for decl in css.split(|&b| b == b';') {
        let Some(colon) = decl.iter().position(|&b| b == b':') else {
            continue;
        };
        let key = trim(&decl[..colon]);
        let mut value = trim(&decl[colon + 1..]);
        if let Some(at) = find_ci(value, b"!important") {
            value = trim(&value[..at]);
        }
        let words = || value.split(|b| b.is_ascii_whitespace()).filter(|w| !w.is_empty());
        let key_is = |k: &[u8]| key.eq_ignore_ascii_case(k);
        if key_is(b"color") {
            if let Some(c) = parse_color(value) {
                style.color = c;
            }
        } else if key_is(b"background") || key_is(b"background-color") {
            if value.eq_ignore_ascii_case(b"none") || value.eq_ignore_ascii_case(b"transparent") {
                boxy.back = None;
            } else if let Some(c) = parse_color(value).or_else(|| words().find_map(parse_color)) {
                boxy.back = Some(c);
            }
        } else if key_is(b"font-size") {
            let px = match value {
                v if starts_ci(v, b"x-small") || starts_ci(v, b"small") || starts_ci(v, b"smaller") => 12,
                v if starts_ci(v, b"x-large") || starts_ci(v, b"xx-large") || starts_ci(v, b"large") => 24,
                v if starts_ci(v, b"medium") => 16,
                v => length(v),
            };
            style.small = px > 0 && px <= 13;
            style.big = px >= 22;
        } else if key_is(b"font-weight") {
            style.bold = starts_ci(value, b"bold") || value.first().is_some_and(|&b| (b'6'..=b'9').contains(&b));
        } else if key_is(b"text-align") {
            style.center = starts_ci(value, b"center");
        } else if key_is(b"text-decoration") || key_is(b"text-decoration-line") {
            style.underline = find_ci(value, b"underline").is_some();
        } else if key_is(b"display") {
            if value.eq_ignore_ascii_case(b"none") {
                style.hidden = true;
            } else {
                boxy.block = !starts_ci(value, b"inline");
            }
        } else if key_is(b"visibility") {
            style.hidden = value.eq_ignore_ascii_case(b"hidden");
        } else if key_is(b"margin") {
            let v: [u32; 4] = {
                let mut parts = [0u32; 4];
                let mut n = 0;
                for w in words().take(4) {
                    parts[n] = length(w);
                    n += 1;
                }
                match n {
                    1 => [parts[0]; 4],
                    2 | 3 => [parts[0], parts[1], parts[if n == 3 { 2 } else { 0 }], parts[1]],
                    4 => parts,
                    _ => [boxy.top, 0, boxy.bottom, boxy.left],
                }
            };
            boxy.top = v[0];
            boxy.bottom = v[2];
            boxy.left = v[3];
        } else if key_is(b"margin-top") {
            boxy.top = length(value);
        } else if key_is(b"margin-bottom") {
            boxy.bottom = length(value);
        } else if key_is(b"margin-left") {
            boxy.left = length(value);
        } else if key_is(b"padding") {
            boxy.pad = words().next().map_or(0, length).min(64);
        } else if key_is(b"border") || key_is(b"border-color") {
            if value.eq_ignore_ascii_case(b"none") || value == b"0" {
                boxy.border = None;
            } else {
                boxy.border = Some(words().find_map(parse_color).unwrap_or(Color(128, 128, 128)));
            }
        }
    }
}

fn has_class(classes: &[u8], class: &[u8]) -> bool {
    classes.split(|b| b.is_ascii_whitespace()).any(|c| c == class)
}

const BLOCKS: [&[u8]; 34] = [
    b"html", b"body", b"div", b"p", b"h1", b"h2", b"h3", b"h4", b"h5", b"h6", b"ul", b"ol", b"li",
    b"pre", b"blockquote", b"header", b"footer", b"nav", b"section", b"article", b"main", b"aside",
    b"center", b"table", b"tr", b"form", b"dl", b"dt", b"dd", b"figure", b"address", b"fieldset",
    b"menu", b"figcaption",
];

const VOID: [&[u8]; 14] = [
    b"br", b"hr", b"img", b"input", b"meta", b"link", b"area", b"base", b"col", b"embed", b"param",
    b"source", b"track", b"wbr",
];

/// The built-in look of each element, before any CSS.
fn defaults(tag: &[u8], style: &mut Style, boxy: &mut Boxy) {
    boxy.block = BLOCKS.contains(&tag);
    match tag {
        b"h1" => {
            style.big = true;
            style.bold = true;
            boxy.top = 14;
            boxy.bottom = 10;
        }
        b"h2" => {
            style.bold = true;
            style.small = false;
            boxy.top = 14;
            boxy.bottom = 8;
        }
        b"h3" | b"h4" | b"h5" | b"h6" => {
            style.bold = true;
            boxy.top = 10;
            boxy.bottom = 6;
        }
        b"p" | b"dl" | b"figure" => {
            boxy.top = 8;
            boxy.bottom = 8;
        }
        b"ul" | b"ol" | b"menu" => {
            boxy.left = 24;
            boxy.top = 6;
            boxy.bottom = 6;
        }
        b"dd" => boxy.left = 24,
        b"blockquote" => {
            boxy.left = 24;
            boxy.top = 8;
            boxy.bottom = 8;
            style.color = mix(style.color, Color(128, 128, 128), 140);
        }
        b"pre" => {
            style.pre = true;
            boxy.top = 8;
            boxy.bottom = 8;
            boxy.pad = 6;
            boxy.back = Some(Color(244, 242, 236));
        }
        b"code" | b"tt" | b"kbd" | b"samp" => style.color = Color(150, 30, 60),
        b"b" | b"strong" | b"th" | b"dt" => style.bold = true,
        b"small" | b"sub" | b"sup" | b"figcaption" => style.small = true,
        b"big" => style.big = true,
        b"u" | b"ins" => style.underline = true,
        b"center" => style.center = true,
        b"body" => boxy.pad = 8,
        b"head" | b"script" | b"style" | b"noscript" | b"template" | b"select" | b"option" | b"svg" | b"iframe"
        | b"object" | b"canvas" => style.hidden = true,
        _ => {}
    }
}

// ------------------------------------------------------------------- layout

#[derive(Clone, Copy)]
struct Frame {
    tag: [u8; NAME],
    tag_len: u8,
    style: Style,
    boxy: Boxy,
    fill: usize,
    top: u32,
    left: u32,
    right: u32,
    item: u16,
}

struct Flow {
    x: u32,
    y: u32,
    left: u32,
    right: u32,
    line_h: u32,
    line_start: usize,
    line_center: bool,
    space: bool,
    /// The first image on the current line.
    pic_start: usize,
    stack: [Frame; DEPTH],
    depth: usize,
    base: Style,
}

impl Flow {
    fn new(width: u32) -> Self {
        let base = Style {
            color: INK,
            canvas: PAPER,
            big: false,
            small: false,
            bold: false,
            underline: false,
            center: false,
            pre: false,
            hidden: false,
            link: 0,
        };
        Self {
            pic_start: 0,
            x: 0,
            y: 0,
            left: 0,
            right: width.max(64),
            line_h: 0,
            line_start: 0,
            line_center: false,
            space: false,
            stack: [Frame {
                tag: [0; NAME],
                tag_len: 0,
                style: base,
                boxy: Boxy::default(),
                fill: 0,
                top: 0,
                left: 0,
                right: 0,
                item: 0,
            }; DEPTH],
            depth: 0,
            base,
        }
    }

    fn style(&self) -> Style {
        if self.depth == 0 {
            self.base
        } else {
            self.stack[self.depth - 1].style
        }
    }

    /// The tag of the innermost open element.
    fn top_tag(&self) -> &[u8] {
        match self.depth {
            0 => b"",
            d => &self.stack[d - 1].tag[..self.stack[d - 1].tag_len as usize],
        }
    }

    fn newline(&mut self, out: &mut Out) {
        if self.line_h == 0 && self.x == self.left {
            return;
        }
        if self.line_center && self.x < self.right {
            let shift = (self.right - self.x) / 2;
            for run in &mut out.runs[self.line_start..out.nruns] {
                run.x += shift;
            }
            for pic in &mut out.pics[self.pic_start..out.npics] {
                pic.rect.x += shift;
            }
        }
        // Align runs and images of different heights on a shared baseline.
        for run in &mut out.runs[self.line_start..out.nruns] {
            run.y += self.line_h.saturating_sub(run.h());
        }
        for pic in &mut out.pics[self.pic_start..out.npics] {
            pic.rect.y += self.line_h.saturating_sub(pic.rect.h);
        }
        self.pic_start = out.npics;
        self.y += self.line_h;
        self.x = self.left;
        self.line_h = 0;
        self.line_start = out.nruns;
        self.space = false;
    }

    fn fill(&self, out: &mut Out, rect: Rect, color: Color) -> usize {
        if out.nfills >= MAX_FILLS {
            return 0;
        }
        out.fills[out.nfills] = Fill { rect, color };
        out.nfills += 1;
        out.nfills
    }

    /// Put `text` (already decoded) on the current line as one word.
    fn word(&mut self, out: &mut Out, text: &[u8], style: &Style) {
        if text.is_empty() || style.hidden {
            return;
        }
        let font = if style.small { &SMALL } else { &BODY };
        let scale = if style.big { 2 } else { 1 };
        let (fw, fh) = (font.w * scale, font.h * scale);
        let mut lead = self.space && self.x > self.left;
        let w = text.len() as u32 * fw;
        if self.x + w + if lead { fw } else { 0 } > self.right && self.x > self.left && !style.pre {
            self.newline(out);
            lead = false;
        }
        if self.x == self.left {
            self.line_center = style.center;
        }
        let need = text.len() + lead as usize;
        if out.pool_len + need > POOL || out.nruns >= MAX_RUNS {
            return;
        }
        let start = out.pool_len;
        if lead {
            out.pool[start] = b' ';
        }
        out.pool[start + lead as usize..start + need].copy_from_slice(text);
        out.pool_len += need;
        let x = self.x;
        self.x += need as u32 * fw;
        self.line_h = self.line_h.max(fh);
        self.space = false;
        if let Some(last) = out.runs[..out.nruns].last_mut() {
            let same = out.nruns > self.line_start
                && last.y == self.y
                && last.start as usize + last.len as usize == start
                && last.x + last.w() == x
                && last.big == style.big
                && last.small == style.small
                && last.bold == style.bold
                && last.underline == style.underline
                && last.color == style.color
                && last.back == style.canvas
                && last.link == style.link
                && (last.len as usize + need) < u16::MAX as usize;
            if same {
                last.len += need as u16;
                return;
            }
        }
        out.runs[out.nruns] = Run {
            x,
            y: self.y,
            start: start as u32,
            len: need as u16,
            big: style.big,
            small: style.small,
            bold: style.bold,
            underline: style.underline,
            color: style.color,
            back: style.canvas,
            link: style.link,
        };
        out.nruns += 1;
    }

    /// Lay out character data: collapse whitespace (unless `pre`), decode
    /// entities and wrap at word boundaries.
    fn text(&mut self, out: &mut Out, text: &[u8]) {
        let style = self.style();
        if style.hidden {
            return;
        }
        let mut word = [0u8; 160];
        let mut n = 0;
        let mut i = 0;
        while i < text.len() {
            let b = text[i];
            if style.pre && b == b'\n' {
                self.word(out, &word[..n], &style);
                n = 0;
                let h = if style.small { SMALL.h } else { BODY.h };
                if self.line_h == 0 {
                    self.line_h = h;
                }
                self.newline(out);
                i += 1;
                continue;
            }
            if b.is_ascii_whitespace() && !style.pre {
                self.word(out, &word[..n], &style);
                n = 0;
                self.space = true;
                i += 1;
                continue;
            }
            let (ch, used) = if b == b'&' { entity(&text[i..]) } else { (b, 1) };
            i += used;
            let ch = match ch {
                b'\t' => b' ',
                32..=126 => ch,
                _ => b'?',
            };
            if n == word.len() {
                self.word(out, &word[..n], &style);
                n = 0;
            }
            word[n] = ch;
            n += 1;
            if ch == b' ' && style.pre {
                continue;
            }
        }
        self.word(out, &word[..n], &style);
    }

    fn open_block(&mut self, out: &mut Out, frame: &mut Frame, tag: &[u8]) {
        self.newline(out);
        self.y += frame.boxy.top;
        frame.left = self.left;
        frame.right = self.right;
        frame.top = self.y;
        let x = self.left + frame.boxy.left;
        if let Some(back) = frame.boxy.back {
            if tag == b"body" || tag == b"html" {
                out.background = back;
                out.has_background = true;
            } else {
                frame.fill = self.fill(out, Rect::new(x, self.y, self.right.saturating_sub(x), 0), back);
            }
            frame.style.canvas = back;
        }
        self.left = (x + frame.boxy.pad).min(self.right.saturating_sub(16));
        self.right = self.right.saturating_sub(frame.boxy.pad).max(self.left + 16);
        self.y += frame.boxy.pad;
        self.x = self.left;
        self.line_start = out.nruns;
    }

    fn close_block(&mut self, out: &mut Out, frame: &Frame) {
        self.newline(out);
        self.y += frame.boxy.pad;
        let x = frame.left + frame.boxy.left;
        let rect = Rect::new(x, frame.top, frame.right.saturating_sub(x), self.y - frame.top);
        if frame.fill > 0 {
            out.fills[frame.fill - 1].rect = rect;
        }
        if let Some(edge) = frame.boxy.border {
            for r in [
                Rect::new(rect.x, rect.y, rect.w, 1),
                Rect::new(rect.x, rect.bottom().saturating_sub(1), rect.w, 1),
                Rect::new(rect.x, rect.y, 1, rect.h),
                Rect::new(rect.right().saturating_sub(1), rect.y, 1, rect.h),
            ] {
                self.fill(out, r, edge);
            }
        }
        self.left = frame.left;
        self.right = frame.right;
        self.x = self.left;
        self.y += frame.boxy.bottom;
    }

    fn pop(&mut self, out: &mut Out) {
        if self.depth == 0 {
            return;
        }
        self.depth -= 1;
        let frame = self.stack[self.depth];
        let tag = &frame.tag[..frame.tag_len as usize];
        if frame.boxy.block && !frame.style.hidden {
            self.close_block(out, &frame);
        } else if tag == b"td" || tag == b"th" {
            self.space = false;
            self.x += 2 * BODY.w;
        }
    }

    fn close(&mut self, out: &mut Out, name: &[u8]) {
        let (tag, n) = lower(name);
        let tag = &tag[..n];
        if let Some(at) = (0..self.depth).rev().find(|&i| &self.stack[i].tag[..self.stack[i].tag_len as usize] == tag) {
            while self.depth > at {
                self.pop(out);
            }
        }
    }

    fn open(&mut self, out: &mut Out, sheet: &Sheet<'_>, name: &[u8], attrs: &[u8]) -> Style {
        let (tag_buf, n) = lower(name);
        let tag = &tag_buf[..n];
        // Implicitly close an open paragraph or list item.
        if BLOCKS.contains(&tag) && self.top_tag() == b"p" {
            self.pop(out);
        }
        if (tag == b"li" && self.top_tag() == b"li") || ((tag == b"tr") && self.top_tag() == b"tr") {
            self.pop(out);
        }
        if (tag == b"td" || tag == b"th") && (self.top_tag() == b"td" || self.top_tag() == b"th") {
            self.pop(out);
        }
        let parent = self.style();
        let mut style = parent;
        style.canvas = parent.canvas;
        let mut boxy = Boxy::default();
        defaults(tag, &mut style, &mut boxy);
        if tag == b"a" {
            if let Some(href) = attr(attrs, b"href") {
                if out.nlinks < MAX_LINKS && out.pool_len + href.len() <= POOL && !href.is_empty() {
                    let start = out.pool_len;
                    let len = href.len().min(255);
                    out.pool[start..start + len].copy_from_slice(&href[..len]);
                    out.pool_len += len;
                    out.links[out.nlinks] = Span {
                        start: start as u32,
                        len: len as u16,
                    };
                    out.nlinks += 1;
                    style.link = out.nlinks as u16;
                    style.color = LINK;
                    style.underline = true;
                }
            }
        }
        let classes = attr(attrs, b"class").unwrap_or(b"");
        let id = attr(attrs, b"id").unwrap_or(b"");
        for rule in sheet.rules {
            let tag_ok = rule.tag_len == 0 || &rule.tag[..rule.tag_len as usize] == tag;
            let class_ok = rule.class_len == 0 || has_class(classes, &rule.class[..rule.class_len as usize]);
            let id_ok = rule.id_len == 0 || &rule.id[..rule.id_len as usize] == id;
            if tag_ok && class_ok && id_ok {
                let start = rule.decls.start as usize;
                declare(&sheet.css[start..start + rule.decls.len as usize], &mut style, &mut boxy);
            }
        }
        if let Some(inline) = attr(attrs, b"style") {
            declare(inline, &mut style, &mut boxy);
        }
        if let Some(color) = attr(attrs, b"color").and_then(parse_color) {
            style.color = color;
        }
        if let Some(back) = attr(attrs, b"bgcolor").and_then(parse_color) {
            boxy.back = Some(back);
        }
        if attr(attrs, b"hidden").is_some() {
            style.hidden = true;
        }
        if attr(attrs, b"align").is_some_and(|a| a.eq_ignore_ascii_case(b"center")) {
            style.center = true;
        }
        style.hidden |= parent.hidden;

        if VOID.contains(&tag) {
            self.void(out, tag, attrs, &style);
            return style;
        }
        if self.depth >= DEPTH {
            return style;
        }
        let mut frame = Frame {
            tag: tag_buf,
            tag_len: n as u8,
            style,
            boxy,
            fill: 0,
            top: 0,
            left: 0,
            right: 0,
            item: 0,
        };
        if boxy.block && !style.hidden {
            self.open_block(out, &mut frame, tag);
        }
        self.stack[self.depth] = frame;
        self.depth += 1;
        if tag == b"li" && !style.hidden {
            // A bullet, or the item's number in an ordered list.
            let list = (0..self.depth - 1).rev().find(|&i| {
                let t = &self.stack[i].tag[..self.stack[i].tag_len as usize];
                t == b"ul" || t == b"ol" || t == b"menu"
            });
            let ordered = list.is_some_and(|i| &self.stack[i].tag[..2] == b"ol");
            if let (true, Some(i)) = (ordered, list) {
                self.stack[i].item += 1;
                let mut buf = [0u8; 8];
                let len = format_number(self.stack[i].item as i64, &mut buf);
                buf[len] = b'.';
                self.word(out, &buf[..len + 1], &style);
                self.space = true;
            } else {
                let h = if style.big { BODY.h * 2 } else if style.small { SMALL.h } else { BODY.h };
                let bullet = Rect::new(self.left.saturating_sub(12), self.y + h / 2 - 2, 5, 5);
                self.fill(out, bullet, style.color);
            }
        }
        if (tag == b"button" || tag == b"textarea") && !style.hidden {
            self.word(out, b"[", &style);
        }
        style
    }

    fn void(&mut self, out: &mut Out, tag: &[u8], attrs: &[u8], style: &Style) {
        if style.hidden {
            return;
        }
        match tag {
            b"br" => {
                if self.line_h == 0 {
                    self.line_h = if style.small { SMALL.h } else { BODY.h };
                }
                self.newline(out);
            }
            b"hr" => {
                self.newline(out);
                self.y += 6;
                let w = self.right.saturating_sub(self.left);
                self.fill(out, Rect::new(self.left, self.y, w, 1), Color(160, 160, 160));
                self.fill(out, Rect::new(self.left, self.y + 1, w, 1), Color(240, 240, 240));
                self.y += 8;
            }
            b"img" => {
                let src = attr(attrs, b"src").unwrap_or(b"");
                let hash = fnv(src);
                let known = out.known[..out.nknown].iter().copied().find(|k| k.hash == hash);
                match known {
                    Some(k) if k.ok && k.w > 0 && k.h > 0 => {
                        // Size: width/height attributes (keeping the aspect
                        // when only one is given), then no wider than the column.
                        let aw = attr(attrs, b"width").and_then(dimension);
                        let ah = attr(attrs, b"height").and_then(dimension);
                        let (mut w, mut h) = match (aw, ah) {
                            (Some(w), Some(h)) => (w, h),
                            (Some(w), None) => (w, (k.h as u64 * w as u64 / k.w as u64) as u32),
                            (None, Some(h)) => ((k.w as u64 * h as u64 / k.h as u64) as u32, h),
                            (None, None) => (k.w, k.h),
                        };
                        let room = self.right.saturating_sub(self.left).max(1);
                        if w > room {
                            h = (h as u64 * room as u64 / w as u64) as u32;
                            w = room;
                        }
                        let (w, h) = (w.clamp(1, 4096), h.clamp(1, 4096));
                        if self.x + w > self.right && self.x > self.left {
                            self.newline(out);
                        }
                        if self.x == self.left {
                            self.line_center = style.center;
                        }
                        if out.npics < MAX_PICS {
                            out.pics[out.npics] = Pic { rect: Rect::new(self.x, self.y, w, h), slot: k.slot };
                            out.npics += 1;
                        }
                        self.x += w;
                        self.line_h = self.line_h.max(h);
                        self.space = false;
                        return;
                    }
                    Some(_) => {}
                    None if !src.is_empty() && src.len() <= SRC && out.nwanted < out.wanted.len() => {
                        let n = out.nwanted;
                        if !(0..n).any(|i| out.wanted(i) == src) {
                            out.wanted[n][..src.len()].copy_from_slice(src);
                            out.wanted_len[n] = src.len() as u8;
                            out.nwanted += 1;
                        }
                    }
                    None => {}
                }
                let alt = attr(attrs, b"alt").unwrap_or(b"image");
                if !alt.is_empty() {
                    let mut s = *style;
                    s.color = Color(110, 110, 110);
                    let mut buf = [0u8; 64];
                    let n = alt.len().min(60);
                    buf[0] = b'[';
                    buf[1..1 + n].copy_from_slice(&alt[..n]);
                    buf[1 + n] = b']';
                    self.text(out, &buf[..n + 2]);
                }
            }
            b"input" => {
                let kind = attr(attrs, b"type").unwrap_or(b"text");
                if kind.eq_ignore_ascii_case(b"hidden") {
                    return;
                }
                let value = attr(attrs, b"value").unwrap_or(b"");
                let mut buf = [0u8; 40];
                buf[0] = b'[';
                let n = value.len().min(30);
                buf[1..1 + n].copy_from_slice(&value[..n]);
                let mut end = 1 + n;
                if kind.eq_ignore_ascii_case(b"submit") || kind.eq_ignore_ascii_case(b"button") {
                    if n == 0 {
                        buf[1..7].copy_from_slice(b"Submit");
                        end = 7;
                    }
                } else {
                    while end < 16 {
                        buf[end] = b'_';
                        end += 1;
                    }
                }
                buf[end] = b']';
                self.space = true;
                self.word(out, &buf[..end + 1], style);
                self.space = true;
            }
            _ => {}
        }
    }

    /// Lay out `source`. `depth` limits scripts writing scripts.
    fn run(&mut self, out: &mut Out, sheet: &Sheet<'_>, js: &mut js::Js, source: &[u8], depth: u32) {
        let mut lexer = Lexer { s: source, i: 0 };
        while let Some(tok) = lexer.next() {
            match tok {
                Tok::Text(text) => self.text(out, text),
                Tok::Close(name) => {
                    let (tag, n) = lower(name);
                    if &tag[..n] == b"button" || &tag[..n] == b"textarea" {
                        let style = self.style();
                        self.word(out, b"]", &style);
                    }
                    self.close(out, name);
                }
                Tok::Open(name, attrs) => {
                    let (tag, n) = lower(name);
                    match &tag[..n] {
                        b"title" => {
                            let text = trim(lexer.raw(b"title"));
                            if out.title_len == 0 {
                                let mut len = 0;
                                let mut i = 0;
                                while i < text.len() && len < out.title.len() {
                                    let (ch, used) = if text[i] == b'&' { entity(&text[i..]) } else { (text[i], 1) };
                                    out.title[len] = if ch.is_ascii_whitespace() { b' ' } else { ch };
                                    len += 1;
                                    i += used;
                                }
                                out.title_len = len;
                            }
                        }
                        b"style" => {
                            lexer.raw(b"style");
                        }
                        b"script" => {
                            let code = lexer.raw(b"script");
                            let kind = attr(attrs, b"type").unwrap_or(b"text/javascript");
                            let runnable = attr(attrs, b"src").is_none()
                                && (find_ci(kind, b"javascript").is_some() || kind.eq_ignore_ascii_case(b"module"));
                            if runnable && depth < 3 {
                                let mut written = [0u8; 8192];
                                let n = js.run(code, &mut written);
                                self.run(out, sheet, js, &written[..n], depth + 1);
                            }
                        }
                        b"textarea" => {
                            let style = self.open(out, sheet, name, attrs);
                            let text = lexer.raw(b"textarea");
                            if !style.hidden {
                                self.text(out, text);
                                self.word(out, b"]", &style);
                            }
                            self.close(out, b"textarea");
                        }
                        _ => {
                            self.open(out, sheet, name, attrs);
                        }
                    }
                }
            }
        }
    }
}

/// Decode one entity at the start of `s` (which begins with '&').
fn entity(s: &[u8]) -> (u8, usize) {
    let end = match s.iter().take(10).position(|&b| b == b';') {
        Some(e) => e,
        None => return (b'&', 1),
    };
    let name = &s[1..end];
    let ch = match name {
        b"amp" => b'&',
        b"lt" => b'<',
        b"gt" => b'>',
        b"quot" => b'"',
        b"apos" | b"#39" => b'\'',
        b"nbsp" | b"#160" => b' ',
        b"copy" => b'c',
        b"mdash" | b"ndash" | b"#8212" | b"#8211" => b'-',
        b"hellip" => b'.',
        b"laquo" => b'<',
        b"raquo" => b'>',
        b"middot" | b"bull" => b'*',
        _ => {
            if let Some(num) = name.strip_prefix(b"#") {
                let value = if num.first().is_some_and(|b| *b == b'x' || *b == b'X') {
                    num[1..].iter().try_fold(0u32, |a, &b| hex(b).map(|d| a.saturating_mul(16) + d as u32))
                } else {
                    number(num).map(|n| n as u32)
                };
                match value {
                    Some(v @ 32..=126) => v as u8,
                    Some(8216 | 8217) => b'\'',
                    Some(8220 | 8221) => b'"',
                    Some(_) => b'?',
                    None => return (b'&', 1),
                }
            } else {
                return (b'&', 1);
            }
        }
    };
    (ch, end + 1)
}

/// Write `n` in decimal into `buf`, returning the length.
pub fn format_number(n: i64, buf: &mut [u8]) -> usize {
    let mut digits = [0u8; 20];
    let mut v = n.unsigned_abs();
    let mut k = 0;
    loop {
        digits[k] = b'0' + (v % 10) as u8;
        k += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let mut len = 0;
    if n < 0 && len < buf.len() {
        buf[0] = b'-';
        len = 1;
    }
    while k > 0 && len < buf.len() {
        k -= 1;
        buf[len] = digits[k];
        len += 1;
    }
    len
}

/// Resolve `href` against the page at `base` into `out`, returning the
/// length. Only http and about URLs are produced.
/// A leading decimal number, as in `width="320"` or `320px`.
fn dimension(v: &[u8]) -> Option<u32> {
    let digits = v.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 6 {
        return None;
    }
    Some(v[..digits].iter().fold(0u32, |n, &b| n * 10 + (b - b'0') as u32))
}

pub fn resolve(base: &[u8], href: &[u8], out: &mut [u8]) -> usize {
    let href = trim(href);
    let put = |out: &mut [u8], parts: &[&[u8]]| {
        let mut n = 0;
        for p in parts {
            let take = p.len().min(out.len() - n);
            out[n..n + take].copy_from_slice(&p[..take]);
            n += take;
        }
        n
    };
    if starts_ci(href, b"http://") || starts_ci(href, b"https://") || starts_ci(href, b"about:") {
        return put(out, &[href]);
    }
    if let Some(rest) = href.strip_prefix(b"//") {
        return put(out, &[b"http://", rest]);
    }
    // scheme://host
    let host_end = find(base, b"://").map_or(base.len(), |p| {
        let after = p + 3;
        base[after..].iter().position(|&b| b == b'/').map_or(base.len(), |q| after + q)
    });
    if href.starts_with(b"/") {
        return put(out, &[&base[..host_end], href]);
    }
    let path = &base[..base.len()];
    let path = &path[..path.iter().position(|&b| b == b'?' || b == b'#').unwrap_or(path.len())];
    let dir_end = path.iter().rposition(|&b| b == b'/').filter(|&p| p >= host_end).map_or(host_end, |p| p);
    if href.starts_with(b"#") || href.is_empty() {
        return put(out, &[base]);
    }
    if href.starts_with(b"?") {
        return put(out, &[path, href]);
    }
    put(out, &[&path[..dir_end], b"/", href])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laid(html: &str, width: u32) -> &'static mut Page {
        let page = page().unwrap();
        page.load(html.as_bytes());
        page.layout(width);
        page
    }

    fn words(page: &Page) -> std::string::String {
        let mut s = std::string::String::new();
        for run in &page.out.runs[..page.out.nruns] {
            s.push_str(core::str::from_utf8(page.text(run)).unwrap());
            s.push('|');
        }
        s
    }

    #[test]
    fn text_wraps_inside_the_width() {
        let page = laid("<p>alpha beta gamma delta epsilon zeta eta theta</p>", 200);
        assert!(page.out.nruns >= 2);
        for run in &page.out.runs[..page.out.nruns] {
            assert!(run.x + run.w() <= 200 + BODY.w, "{}", run.x + run.w());
        }
        assert!(page.out.runs[1].y > page.out.runs[0].y);
    }

    #[test]
    fn css_rules_and_inline_styles_apply() {
        let page = laid(
            "<style>.warn{color:#c00;font-weight:bold} #big{font-size:32px} p{margin:0}</style>\
             <p class='x warn'>red</p><p id=big>huge</p><p style='color: rgb(0,128,0)'>green</p>",
            600,
        );
        let runs = &page.out.runs[..page.out.nruns];
        assert_eq!(runs[0].color, Color(204, 0, 0));
        assert!(runs[0].bold);
        assert!(runs[1].big);
        assert_eq!(runs[2].color, Color(0, 128, 0));
    }

    #[test]
    fn links_titles_entities_and_hidden_parts() {
        let page = laid(
            "<html><head><title>Hi &amp; bye</title><style>.gone{display:none}</style></head>\
             <body><a href='/next'>go &lt;on&gt;</a><span class=gone>secret</span><script>// x</script></body></html>",
            600,
        );
        assert_eq!(page.title(), b"Hi & bye");
        assert_eq!(words(page), "go <on>|");
        let run = page.out.runs[0];
        assert_eq!(page.href(run.link), Some(&b"/next"[..]));
        assert_eq!(page.link_at(run.x + 2, run.y + 2), Some(&b"/next"[..]));
    }

    #[test]
    fn scripts_write_into_the_page() {
        let page = laid(
            "<p>a</p><script>var n = 6 * 7; document.write('<b>answer ' + n + '</b>'); document.title = 'JS';</script>",
            600,
        );
        assert!(words(page).contains("answer 42"), "{}", words(page));
        assert!(page.out.runs[page.out.nruns - 1].bold);
        assert_eq!(page.title(), b"JS");
    }

    #[test]
    fn backgrounds_cover_their_blocks() {
        let page = laid("<div style='background:#eee;padding:4px'>one<br>two</div>", 300);
        let fill = page.out.fills[0];
        assert_eq!(fill.color, Color(238, 238, 238));
        assert!(fill.rect.h >= 2 * BODY.h + 8);
        assert_eq!(page.out.runs[0].back, Color(238, 238, 238));
    }

    #[test]
    fn urls_resolve_against_the_page() {
        let mut buf = [0u8; 256];
        let mut r = |base: &str, href: &str| {
            let n = resolve(base.as_bytes(), href.as_bytes(), &mut buf);
            std::string::String::from_utf8(buf[..n].to_vec()).unwrap()
        };
        assert_eq!(r("http://a.org/x/y.html", "z.html"), "http://a.org/x/z.html");
        assert_eq!(r("http://a.org/x/y.html", "/top"), "http://a.org/top");
        assert_eq!(r("http://a.org", "page"), "http://a.org/page");
        assert_eq!(r("http://a.org/x/", "?q=1"), "http://a.org/x/?q=1");
        assert_eq!(r("http://a.org/x", "//b.org/p"), "http://b.org/p");
        assert_eq!(r("about:home", "about:help"), "about:help");
    }
}
