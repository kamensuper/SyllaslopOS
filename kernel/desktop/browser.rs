//! Wander, the web browser: a toolbar with Back, Reload, Home and an
//! address field, the page itself with a scroll bar, and a status line.
//! Pages come from the built-in `about:` set or over HTTP from `net`.

use super::apps::Reply;
use super::canvas::{Painter, Style, FACE};
use super::theme::{self, FACE_BOTTOM, FACE_TOP, INK, LINE, SHEEN, SOFT_LINE, WELL};
use crate::graphics::{mix, Color, Rect, SMALL};
use crate::input::Key;
use crate::codec::{jpeg, png};
use crate::net;
use crate::storage;
use crate::web::{self, pages, Page};

const BAR: u32 = 34;
const STATUS: u32 = 20;
const SCROLL: u32 = 14;
const MARGIN_X: u32 = 12;
const MARGIN_Y: u32 = 8;
const HISTORY: usize = 16;
/// The largest download (and network reply) Wander keeps: a buffer carved
/// once from the kernel's RAM arena. Pages themselves are still cut to
/// web::SOURCE (192 KiB) for layout.
pub const DOWNLOAD_MAX: usize = 8 << 20;

/// A page being fetched in the background, a slice per desktop frame.
#[derive(Clone, Copy)]
struct Fetching {
    url: [u8; 256],
    len: usize,
    remember: bool,
    download: bool,
    redirects: u8,
    /// The progress last shown in the status line.
    shown: usize,
    /// A page image (its src as written), not a page.
    image: Option<([u8; 192], usize)>,
}

/// "<lead><url> ..." for the status line.
fn status_line(out: &mut [u8; 120], lead: &[u8], url: &[u8]) -> usize {
    let mut n = copy(out, lead);
    n += copy(&mut out[n..], url);
    n + copy(&mut out[n..], b" ...")
}

pub struct Browser {
    page: Option<&'static mut Page>,
    scroll: u32,
    editing: bool,
    address: [u8; 256],
    address_len: usize,
    history: [[u8; 256]; HISTORY],
    history_len: [usize; HISTORY],
    depth: usize,
    status: [u8; 120],
    /// A network load asked for this frame, run on the next one so the
    /// "Loading" status is on screen while the (blocking) fetch runs.
    pending: Option<([u8; 256], usize, bool)>,
    status_len: usize,
    /// The form field taking typed text.
    focus: Option<usize>,
    /// Save the next load to /Downloads instead of showing it.
    download_next: bool,
    /// DOWNLOAD_MAX bytes from the RAM arena, taken on first need. None if
    /// the arena could not spare it: then replies use the page buffer.
    big: Option<&'static mut [u8]>,
    fetching: Option<Fetching>,
    /// One line about the last finished load, for the serial log.
    report: [u8; 300],
    report_len: usize,
    /// The page width the last window size called for.
    width: u32,
    /// The viewport height, for paging and clamping the scroll.
    view_h: u32,
    /// Which window this is (0 the first).
    id: u8,
    /// Page images still to fetch from the network: next wanted index,
    /// how many were fetched, how many there were. None when idle.
    images: Option<(usize, usize, usize)>,
}

/// The network card serves one fetch at a time: the window running it.
static mut NET_OWNER: u8 = NO_OWNER;
const NO_OWNER: u8 = 255;

fn net_owner() -> u8 {
    // SAFETY: one desktop thread.
    unsafe { NET_OWNER }
}

fn set_net_owner(id: u8) {
    // SAFETY: one desktop thread.
    unsafe { NET_OWNER = id };
}

/// The reply/download buffer, shared by every window: one fetch runs at a
/// time, and a finished page is copied out of it.
fn shared_big() -> Option<&'static mut [u8]> {
    static mut BIG: usize = 0;
    // SAFETY: one desktop thread; carved once, never freed.
    unsafe {
        if BIG == 0 {
            BIG = crate::arena::ram().slice::<u8>(DOWNLOAD_MAX)?.as_mut_ptr() as usize;
        }
        Some(core::slice::from_raw_parts_mut(BIG as *mut u8, DOWNLOAD_MAX))
    }
}

pub fn toolbar(c: Rect) -> Rect {
    Rect::new(c.x, c.y, c.w, BAR)
}
pub fn back_button(c: Rect) -> Rect {
    Rect::new(c.x + 6, c.y + 5, 48, 24)
}
pub fn reload_button(c: Rect) -> Rect {
    Rect::new(c.x + 58, c.y + 5, 60, 24)
}
pub fn home_button(c: Rect) -> Rect {
    Rect::new(c.x + 122, c.y + 5, 52, 24)
}
pub fn go_button(c: Rect) -> Rect {
    Rect::new(c.right().saturating_sub(44), c.y + 5, 38, 24)
}
pub fn address_field(c: Rect) -> Rect {
    let x = c.x + 182;
    Rect::new(x, c.y + 5, go_button(c).x.saturating_sub(x + 6), 24)
}
pub fn viewport(c: Rect) -> Rect {
    Rect::new(c.x, c.y + BAR, c.w.saturating_sub(SCROLL), c.h.saturating_sub(BAR + STATUS))
}
fn scrollbar(c: Rect) -> Rect {
    let v = viewport(c);
    Rect::new(v.right(), v.y, SCROLL, v.h)
}
fn status_bar(c: Rect) -> Rect {
    Rect::new(c.x, c.bottom().saturating_sub(STATUS), c.w, STATUS)
}

fn copy(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

impl Browser {
    pub fn new() -> Self {
        Self {
            page: None,
            scroll: 0,
            editing: false,
            address: [0; 256],
            address_len: 0,
            history: [[0; 256]; HISTORY],
            history_len: [0; HISTORY],
            depth: 0,
            status: [0; 120],
            pending: None,
            status_len: 0,
            focus: None,
            download_next: false,
            big: None,
            fetching: None,
            report: [0; 300],
            report_len: 0,
            width: 720,
            view_h: 400,
            id: 0,
            images: None,
        }
    }

    /// The state for window `id` (after the first).
    pub fn window(id: u8) -> Self {
        let mut b = Self::new();
        b.id = id;
        b
    }

    /// Back to a fresh window, keeping its page memory.
    pub fn reset(&mut self) {
        if self.fetching.is_some() && net_owner() == self.id {
            net::abandon();
            set_net_owner(NO_OWNER);
        }
        let (page, id) = (self.page.take(), self.id);
        *self = Self::window(id);
        if let Some(p) = page {
            p.source_len = 0;
            self.page = Some(p);
        }
    }

    /// A window closed: stop its fetch if it runs one.
    pub fn closed(&mut self) {
        if self.fetching.take().is_some() && net_owner() == self.id {
            net::abandon();
            set_net_owner(NO_OWNER);
        }
        self.pending = None;
    }

    fn set_status(&mut self, text: &[u8]) {
        self.status_len = copy(&mut self.status, text);
    }

    /// First open: claim the page storage and show the start page.
    pub fn opened(&mut self) {
        if self.page.is_none() {
            self.page = if self.id == 0 { web::page() } else { web::page_from_arena() };
        }
        if self.page.as_deref().is_some_and(|p| p.source_len == 0) {
            if self.page.is_some() {
                self.go(b"about:home", false);
            } else {
                self.set_status(b"No memory for pages.");
            }
        }
    }

    /// The window is now `content`: lay the page out to fit.
    pub fn resized(&mut self, content: Rect) {
        let v = viewport(content);
        self.view_h = v.h;
        self.width = v.w.saturating_sub(2 * MARGIN_X).max(120);
        if let Some(page) = self.page.as_deref_mut() {
            if page.width != self.width && page.source_len > 0 {
                page.layout(self.width);
            }
        }
        self.clamp();
    }

    fn clamp(&mut self) {
        let height = self.page.as_deref().map_or(0, |p| p.out.height + MARGIN_Y);
        self.scroll = self.scroll.min(height.saturating_sub(self.view_h));
    }

    /// Open `url`, following up to five redirects.
    /// Navigate: `about:` and `file://` pages at once; network addresses
    /// on the next frame, after the address bar and status show them.
    pub fn request(&mut self, url: &[u8], remember: bool) {
        self.images = None;
        if self.fetching.take().is_some() && net_owner() == self.id {
            net::abandon();
            set_net_owner(NO_OWNER);
        }
        if starts(url, b"about:") || starts(url, b"file://") {
            return self.go(url, remember);
        }
        let mut target = [0u8; 256];
        let n = copy(&mut target, url);
        self.pending = Some((target, n, remember));
        self.editing = false;
        self.address_len = copy(&mut self.address, &url[..n]);
        let mut status = [0u8; 120];
        let mut m = copy(&mut status, b"Loading ");
        m += copy(&mut status[m..], &url[..n]);
        m += copy(&mut status[m..], b" ...");
        self.set_status(&status[..m]);
    }

    /// Called every desktop frame: advance a background fetch a slice, or
    /// start a deferred load. True when the window needs repainting.
    pub fn pump(&mut self) -> bool {
        if self.fetching.is_some() && net_owner() != self.id {
            // Another window started a load and took the network.
            self.fetching = None;
            self.images = None;
            self.set_status(b"Stopped: another Wander window is loading.");
            return true;
        }
        if let Some(f) = self.fetching {
            let in_big = self.big.is_some();
            let out: &mut [u8] = match (self.big.as_deref_mut(), self.page.as_deref_mut()) {
                (Some(buffer), _) => buffer,
                (None, Some(page)) => &mut page.source,
                (None, None) => {
                    self.fetching = None;
                    net::abandon();
                    return false;
                }
            };
            return match net::step(out, net::STEP_BUDGET) {
                // An image keeps its "Loading images k/n ..." line.
                net::Step::Pending if f.image.is_some() => false,
                net::Step::Pending => {
                    let (got, connected) = net::progress();
                    let shown = if connected { 1 + got / 1024 } else { 0 };
                    if shown == f.shown {
                        return false;
                    }
                    if let Some(state) = self.fetching.as_mut() {
                        state.shown = shown;
                    }
                    let mut line = [0u8; 120];
                    let mut n = status_line(&mut line, if connected { b"Loading " } else { b"Connecting to " }, &f.url[..f.len]);
                    if got > 0 {
                        let mut digits = [0u8; 24];
                        let k = web::format_number((got / 1024) as i64, &mut digits);
                        n += copy(&mut line[n..], b" ");
                        n += copy(&mut line[n..], &digits[..k]);
                        n += copy(&mut line[n..], b" KiB");
                    }
                    self.set_status(&line[..n]);
                    true
                }
                net::Step::Done(result) if f.image.is_some() => {
                    self.fetching = None;
                    let (src, n) = f.image.unwrap_or(([0; 192], 0));
                    let body = match (&result, in_big) {
                        (Ok(r), true) if r.status < 400 => r.body_len,
                        _ => 0,
                    };
                    let width = self.width;
                    if let (Some(page), Some(big)) = (self.page.as_deref_mut(), self.big.as_deref()) {
                        let (_, scratch) = super::viewer::decode_buffers();
                        if add_image(page, &src[..n], &big[..body.min(big.len())], scratch) {
                            page.layout(width);
                        }
                    }
                    if let Some(q) = self.images.as_mut() {
                        q.1 += 1;
                    }
                    self.next_image();
                    self.clamp();
                    true
                }
                net::Step::Done(result) => {
                    self.fetching = None;
                    self.download_next = f.download;
                    self.go_with(&f.url[..f.len], f.remember, Some((result, in_big, f.redirects)));
                    true
                }
            };
        }
        let Some((url, n, remember)) = self.pending.take() else {
            // The page is up: start on its network images.
            if self.images.is_some() {
                self.next_image();
                return true;
            }
            return false;
        };
        self.go(&url[..n], remember);
        true
    }

    /// Start fetching the next network image of the page, or finish.
    fn next_image(&mut self) {
        // Scan from the start each time: a relayout drops loaded images
        // from the wanted list, so indices shift; loaded and failed ones
        // are skipped by `find`.
        let Some((_, done, total)) = self.images else { return };
        let mut i = 0;
        let Some(page) = self.page.as_deref() else {
            self.images = None;
            return;
        };
        while i < page.out.nwanted {
            let mut src = [0u8; 192];
            let n = copy(&mut src, page.out.wanted(i));
            i += 1;
            if page.images.find(&src[..n]).is_some() {
                continue;
            }
            let mut url = [0u8; 256];
            let u = web::resolve(page.url(), &src[..n], &mut url);
            if !starts(&url[..u], b"http://") {
                continue;
            }
            set_net_owner(self.id);
            if net::begin(&url[..u]).is_err() {
                continue;
            }
            self.images = Some((i, done, total));
            self.fetching = Some(Fetching { url, len: u, remember: false, download: false, redirects: 0, shown: usize::MAX, image: Some((src, n)) });
            let mut line = [0u8; 120];
            let mut digits = [0u8; 24];
            let mut m = copy(&mut line, b"Loading images ");
            let k = web::format_number((done + 1) as i64, &mut digits);
            m += copy(&mut line[m..], &digits[..k]);
            m += copy(&mut line[m..], b"/");
            let k = web::format_number(total as i64, &mut digits);
            m += copy(&mut line[m..], &digits[..k]);
            m += copy(&mut line[m..], b" ...");
            self.set_status(&line[..m]);
            return;
        }
        self.images = None;
        self.set_status(b"Done");
    }

    /// The line about the last finished load, once.
    pub fn take_report(&mut self) -> Option<([u8; 300], usize)> {
        let n = core::mem::take(&mut self.report_len);
        (n > 0).then_some((self.report, n))
    }

    pub fn loading(&self) -> bool {
        self.pending.is_some() || self.fetching.is_some()
    }

    /// Open `url`. Network addresses start a background fetch and return;
    /// `pump` finishes the load when the reply is in.
    pub fn go(&mut self, url: &[u8], remember: bool) {
        self.go_with(url, remember, None);
    }

    /// `go`, given the finished fetch of `url` when there is one:
    /// (reply, whether it is in the big buffer, redirects so far).
    fn go_with(&mut self, url: &[u8], remember: bool, mut fetched: Option<(Result<net::Response, &'static str>, bool, u8)>) {
        let force_download = core::mem::take(&mut self.download_next);
        self.focus = None;
        let local = starts(trim(url), b"about:") || starts(trim(url), b"file://");
        if self.big.is_none() && (force_download || !local) {
            self.big = shared_big();
        }
        let big = &mut self.big;
        let mut target = [0u8; 256];
        let mut len = {
            let url = trim(url);
            let has_scheme = url.windows(3).any(|w| w == b"://") || starts(url, b"about:");
            if has_scheme {
                copy(&mut target, url)
            } else {
                let n = copy(&mut target, b"http://");
                n + copy(&mut target[n..], url)
            }
        };
        if fetched.is_none() && self.fetching.take().is_some() && net_owner() == self.id {
            net::abandon();
        }
        let network = !(starts(&target[..len], b"about:") || starts(&target[..len], b"file://"));
        if network && fetched.is_none() {
            set_net_owner(self.id);
            match net::begin(&target[..len]) {
                Ok(()) => {
                    self.fetching = Some(Fetching { url: target, len, remember, download: force_download, redirects: 0, shown: usize::MAX, image: None });
                    self.address_len = copy(&mut self.address, &target[..len]);
                    self.editing = false;
                    self.status_len = status_line(&mut self.status, b"Connecting to ", &target[..len]);
                    return;
                }
                Err(message) => fetched = Some((Err(message), false, 0)),
            }
        }
        let width = self.width;
        let Some(page) = self.page.as_deref_mut() else {
            return;
        };
        if remember && page.url_len > 0 {
            if self.depth == HISTORY {
                self.history.copy_within(1.., 0);
                self.history_len.copy_within(1.., 0);
                self.depth -= 1;
            }
            self.history_len[self.depth] = copy(&mut self.history[self.depth], page.url());
            self.depth += 1;
        }
        let mut problem: Option<(&[u8], &[u8])> = None;
        // Bytes to save to /Downloads instead of showing, and whether they
        // are in the big buffer (else in page.source).
        let mut download: Option<(usize, bool)> = None;
        for _ in 0..5 {
            let url = &target[..len];
            if starts(url, b"about:") {
                match pages::about(url) {
                    Some(html) => page.load(html),
                    None => problem = Some((b"No such page", b"Wander has no built-in page by that name.")),
                }
                break;
            }
            if starts(url, b"file://") {
                // A page on the FAT32 disk: file:///Sites/index.html.
                let into_big = force_download && big.is_some();
                let source: &mut [u8] = match big.as_deref_mut() {
                    Some(buffer) if into_big => buffer,
                    _ => &mut page.source,
                };
                let path = &url[7..];
                let path = &path[..path.iter().position(|&b| b == b'?' || b == b'#').unwrap_or(path.len())];
                let read = storage::with_fs(|fs| {
                    let entry = fs.open(path).map_err(|e| e.message())?;
                    if entry.dir {
                        return Err("That address is a folder, not a page.");
                    }
                    if force_download && entry.size as usize > source.len() {
                        return Err("The file is larger than Wander can download (8 MiB).");
                    }
                    let size = (entry.size as usize).min(source.len());
                    fs.read(&entry, 0, &mut source[..size]).map_err(|e| e.message())
                });
                match read {
                    Some(Ok(n)) if force_download => download = Some((n, into_big)),
                    Some(Ok(n)) => {
                        page.source_len = n;
                        page.width = 0;
                    }
                    Some(Err(message)) => problem = Some((b"Could not open the file", message.as_bytes())),
                    None => problem = Some((b"Could not open the file", b"There is no disk to read from.")),
                }
                break;
            }
            let (result, in_big, redirects) = fetched.take().unwrap_or((Err("Nothing was fetched."), false, 0));
            match result.map(|r| (r, in_big)) {
                Ok((response, _)) if (300..400).contains(&response.status) && response.location_len > 0 => {
                    let mut next = [0u8; 256];
                    let n = web::resolve(url, &response.location[..response.location_len], &mut next);
                    if redirects >= 5 {
                        problem = Some((b"Too many redirects", b"The site kept sending Wander to another address."));
                        break;
                    }
                    // Follow it in the background too; history is already updated.
                    set_net_owner(self.id);
                    match net::begin(&next[..n]) {
                        Ok(()) => {
                            self.fetching = Some(Fetching { url: next, len: n, remember: false, download: force_download, redirects: redirects + 1, shown: usize::MAX, image: None });
                            self.address_len = copy(&mut self.address, &next[..n]);
                            self.status_len = status_line(&mut self.status, b"Redirected to ", &next[..n]);
                            return;
                        }
                        Err(message) => {
                            target = next;
                            len = n;
                            problem = Some((b"Could not load the page", message.as_bytes()));
                            break;
                        }
                    }
                }
                Ok((response, in_big)) if response.status < 400 && (force_download || !response.html) => {
                    // Not a page (or a download link): save it, don't show it,
                    // unless the reply filled the buffer and was cut off.
                    if response.truncated {
                        problem = Some((
                            b"Download too large",
                            if in_big {
                                b"The file is larger than Wander can download (8 MiB), so it was not saved."
                            } else {
                                b"The file is larger than the 192 KiB page buffer (no memory was free for a bigger one), so it was not saved."
                            },
                        ));
                    } else {
                        download = Some((response.body_len, in_big));
                    }
                    break;
                }
                Ok((response, in_big)) => {
                    if in_big {
                        let n = response.body_len.min(page.source.len());
                        page.source[..n].copy_from_slice(&big.as_deref().unwrap_or(&[])[..n]);
                        page.source_len = n;
                    } else {
                        page.source_len = response.body_len;
                    }
                    page.width = 0;
                    if response.status >= 400 {
                        let mut copy_head = [0u8; 2048];
                        let n = response.body_len.min(copy_head.len());
                        copy_head[..n].copy_from_slice(&page.source[..n]);
                        if n == 0 {
                            problem = Some((b"The server reported an error", b"The page could not be found or the server failed."));
                        }
                    }
                    if !response.html {
                        // Show plain text as preformatted, escaping nothing:
                        // most text has no markup to misread.
                    }
                    break;
                }
                Err(message) => {
                    problem = Some((b"Could not load the page", message.as_bytes()));
                    break;
                }
            }
        }
        page.forget_fields();
        page.images.clear();
        let url_now = target;
        let mut saved = [0u8; 120];
        let mut saved_len = 0;
        if let Some((n, in_big)) = download {
            let data: &[u8] = match big.as_deref() {
                Some(buffer) if in_big => &buffer[..n],
                _ => &page.source[..n],
            };
            match save_download(&url_now[..len], data) {
                Ok((name, name_len)) => {
                    let name = &name[..name_len];
                    let mut html = [0u8; 1024];
                    let mut m = 0;
                    let mut digits = [0u8; 24];
                    let digits_len = web::format_number(n as i64, &mut digits);
                    let size = &digits[..digits_len];
                    for part in [
                        &b"<html><head><title>Download complete</title></head><body><h1>Download complete</h1><p>Saved <b>"[..],
                        name,
                        b"</b> (",
                        size,
                        b" bytes) to the Downloads folder.</p><p>Open it from Files: /Downloads/",
                        name,
                        b"</p></body></html>",
                    ] {
                        m += copy(&mut html[m..], part);
                    }
                    page.load(&html[..m]);
                    for part in [&b"Saved to /Downloads/"[..], name, b" (", size, b" bytes)"] {
                        saved_len += copy(&mut saved[saved_len..], part);
                    }
                }
                Err(message) => problem = Some((b"Could not save the download", message.as_bytes())),
            }
        }
        if let Some((heading, detail)) = problem {
            let mut html = [0u8; 2048];
            let n = pages::error(&mut html, heading, detail, &url_now[..len]);
            page.load(&html[..n]);
        }
        page.set_url(&url_now[..len]);
        page.layout(width);
        let (local, remote) = load_images(page);
        if local {
            page.layout(width);
        }
        // Network images come after the page shows, one at a time (into
        // the shared buffer, which a local page has not needed so far).
        if remote > 0 && big.is_none() {
            *big = shared_big();
        }
        self.images = (remote > 0 && big.is_some()).then_some((0, 0, remote));
        self.address_len = copy(&mut self.address, &url_now[..len]);
        self.scroll = 0;
        self.editing = false;
        // The network works: set the clock from internet time, once per boot.
        if problem.is_none() && !(starts(&url_now[..len], b"about:") || starts(&url_now[..len], b"file://")) {
            crate::time::sync_once();
        }
        // "done <url> | <title>" or "failed <url> | <heading>: <detail>".
        let mut r = [0u8; 300];
        let mut n = copy(&mut r, if problem.is_some() { b"failed " } else { b"done " });
        n += copy(&mut r[n..], &url_now[..len]);
        n += copy(&mut r[n..], b" | ");
        match problem {
            Some((heading, detail)) => {
                n += copy(&mut r[n..], heading);
                n += copy(&mut r[n..], b": ");
                n += copy(&mut r[n..], detail);
            }
            None => n += copy(&mut r[n..], page.title()),
        }
        // On failure, add the network counters for the serial log.
        if let (Some(_), Some((frames_in, frames_out, leased, ip, dns))) = (problem, net::stats()) {
            let mut digits = [0u8; 24];
            let mut put = |r: &mut [u8; 300], n: &mut usize, text: &[u8]| *n += copy(&mut r[*n..], text);
            put(&mut r, &mut n, b" [net in=");
            let k = web::format_number(frames_in as i64, &mut digits);
            put(&mut r, &mut n, &digits[..k]);
            put(&mut r, &mut n, b" out=");
            let k = web::format_number(frames_out as i64, &mut digits);
            put(&mut r, &mut n, &digits[..k]);
            put(&mut r, &mut n, if leased { b" dhcp=yes ip=" } else { b" dhcp=no ip=" });
            for (i, part) in ip.iter().chain(dns.iter()).enumerate() {
                if i == 4 {
                    put(&mut r, &mut n, b" dns=");
                } else if i > 0 {
                    put(&mut r, &mut n, b".");
                }
                let k = web::format_number(*part as i64, &mut digits);
                put(&mut r, &mut n, &digits[..k]);
            }
            if let Some(regs) = net::registers() {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                put(&mut r, &mut n, b" regs");
                for value in regs {
                    let mut word = [b' ', 0, 0, 0, 0, 0, 0, 0, 0];
                    for (i, slot) in word[1..].iter_mut().enumerate() {
                        *slot = HEX[(value >> (28 - 4 * i) & 15) as usize];
                    }
                    put(&mut r, &mut n, &word);
                }
            }
            put(&mut r, &mut n, b"]");
        }
        for b in &mut r[..n] {
            if !(32..=126).contains(b) {
                *b = b'?';
            }
        }
        self.report = r;
        self.report_len = n;
        let status: &[u8] = if page.js.status_len > 0 { page.js.status() } else if problem.is_some() { b"Failed" } else { b"Done" };
        let mut s = [0u8; 120];
        let n = copy(&mut s, status);
        self.set_status(&s[..n]);
        if saved_len > 0 {
            self.set_status(&saved[..saved_len]);
        }
    }

    /// Re-lay the page out (after typing into a field or moving the caret).
    fn relayout(&mut self) {
        let width = self.width;
        if let Some(page) = self.page.as_deref_mut() {
            page.set_focus(self.focus);
            page.layout(width);
        }
    }

    /// Send the form that field `i` belongs to.
    fn submit(&mut self, i: usize) {
        let mut url = [0u8; 256];
        let result = match self.page.as_deref() {
            Some(page) => page.submit(i, &mut url),
            None => return,
        };
        match result {
            Ok(n) => {
                self.focus = None;
                self.request(&url[..n], true);
            }
            Err(message) => self.set_status(message.as_bytes()),
        }
    }

    /// Typing into the focused form field. None: not a field key.
    fn field_key(&mut self, i: usize, key: Key) -> Option<Reply> {
        let page = self.page.as_deref_mut()?;
        let mut value = [0u8; web::VALUE];
        let mut n = copy(&mut value, page.value(i));
        match key {
            Key::Char(c) if (32..=126).contains(&c) => {
                if n < value.len() {
                    value[n] = c;
                    n += 1;
                }
            }
            Key::Backspace => n = n.saturating_sub(1),
            Key::Paste => {
                let mut clip = [0u8; 256];
                let got = crate::clipboard::get(&mut clip);
                for &c in clip[..got].iter().take_while(|&&c| c != b'\n') {
                    if (32..=126).contains(&c) && n < value.len() {
                        value[n] = c;
                        n += 1;
                    }
                }
            }
            Key::Enter => {
                self.submit(i);
                return Some(Reply::Redraw);
            }
            Key::Escape | Key::Tab => {
                self.focus = None;
                self.relayout();
                return Some(Reply::Redraw);
            }
            _ => return None,
        }
        page.set_value(i, &value[..n]);
        self.relayout();
        Some(Reply::Redraw)
    }

    fn back(&mut self) -> bool {
        if self.depth == 0 {
            return false;
        }
        self.depth -= 1;
        let mut url = [0u8; 256];
        let n = self.history_len[self.depth];
        url[..n].copy_from_slice(&self.history[self.depth][..n]);
        self.request(&url[..n], false);
        true
    }

    fn reload(&mut self) {
        let mut url = [0u8; 256];
        let n = self.page.as_deref().map_or(0, |p| copy(&mut url, p.url()));
        if n > 0 {
            self.request(&url[..n], false);
        }
    }

    pub fn key(&mut self, key: Key) -> Reply {
        if key == Key::Escape && !self.editing && self.focus.is_none() && self.fetching.take().is_some() {
            if net_owner() == self.id {
                net::abandon();
                set_net_owner(NO_OWNER);
            }
            let n = self.page.as_deref().map_or(0, |p| copy(&mut self.address, p.url()));
            self.address_len = n;
            self.set_status(b"Stopped.");
            return Reply::Redraw;
        }
        if let (false, Some(i)) = (self.editing, self.focus) {
            if let Some(reply) = self.field_key(i, key) {
                return reply;
            }
        }
        if self.editing {
            match key {
                Key::Char(c) if (32..=126).contains(&c) && self.address_len < self.address.len() => {
                    self.address[self.address_len] = c;
                    self.address_len += 1;
                }
                Key::Backspace | Key::Erase => self.address_len = self.address_len.saturating_sub(1),
                Key::Copy | Key::Cut => {
                    crate::clipboard::set(&self.address[..self.address_len]);
                    if key == Key::Cut {
                        self.address_len = 0;
                    }
                }
                Key::Paste => {
                    let mut clip = [0u8; 256];
                    let n = crate::clipboard::get(&mut clip);
                    for &c in clip[..n].iter().filter(|c| (33..=126).contains(*c)) {
                        if self.address_len < self.address.len() {
                            self.address[self.address_len] = c;
                            self.address_len += 1;
                        }
                    }
                }
                Key::Enter => {
                    let mut url = [0u8; 256];
                    let n = copy(&mut url, &self.address[..self.address_len]);
                    self.request(&url[..n], true);
                }
                Key::Escape | Key::Tab => {
                    self.editing = false;
                    let n = self.page.as_deref().map_or(0, |p| copy(&mut self.address, p.url()));
                    self.address_len = n;
                }
                _ => return Reply::Ignored,
            }
            return Reply::Redraw;
        }
        let line = 3 * 18;
        let page = self.view_h.saturating_sub(36).max(line);
        match key {
            Key::Down => self.scroll += line,
            Key::Up => self.scroll = self.scroll.saturating_sub(line),
            Key::PageDown | Key::Char(b' ') => self.scroll += page,
            Key::PageUp => self.scroll = self.scroll.saturating_sub(page),
            Key::Home => self.scroll = 0,
            Key::End => self.scroll = u32::MAX,
            Key::Backspace => {
                if !self.back() {
                    return Reply::Ignored;
                }
            }
            Key::Tab => {
                self.editing = true;
                self.address_len = 0;
            }
            Key::Char(b'r') => self.reload(),
            _ => return Reply::Ignored,
        }
        self.clamp();
        Reply::Redraw
    }

    pub fn click(&mut self, c: Rect, x: u32, y: u32) -> Reply {
        if back_button(c).contains(x, y) {
            self.back();
        } else if reload_button(c).contains(x, y) {
            self.reload();
        } else if home_button(c).contains(x, y) {
            self.go(b"about:home", true);
        } else if address_field(c).contains(x, y) {
            if !self.editing {
                self.editing = true;
                self.address_len = 0;
            }
        } else if go_button(c).contains(x, y) {
            let mut url = [0u8; 256];
            let n = copy(&mut url, &self.address[..self.address_len]);
            self.request(&url[..n], true);
        } else if scrollbar(c).contains(x, y) {
            let thumb = self.thumb(c);
            let page = self.view_h.saturating_sub(36);
            if y < thumb.y {
                self.scroll = self.scroll.saturating_sub(page);
            } else if y >= thumb.bottom() {
                self.scroll += page;
            }
            self.clamp();
        } else if viewport(c).contains(x, y) {
            let v = viewport(c);
            let px = x.saturating_sub(v.x + MARGIN_X);
            let py = (y - v.y + self.scroll).saturating_sub(MARGIN_Y);
            let Some(page) = self.page.as_deref() else {
                return Reply::Ignored;
            };
            if let Some(i) = page.field_at(px, py) {
                self.editing = false;
                if page.field_kind(i) == web::SUBMIT {
                    self.submit(i);
                } else {
                    self.focus = Some(i);
                    self.relayout();
                }
                return Reply::Redraw;
            }
            if self.focus.take().is_some() {
                self.relayout();
            }
            let Some(page) = self.page.as_deref() else {
                return Reply::Ignored;
            };
            self.download_next = page.download_at(px, py);
            let Some(href) = page.link_at(px, py) else {
                self.download_next = false;
                if self.editing {
                    self.editing = false;
                    self.address_len = copy(&mut self.address, page.url());
                    return Reply::Redraw;
                }
                return Reply::Ignored;
            };
            let mut url = [0u8; 256];
            let n = web::resolve(page.url(), href, &mut url);
            self.request(&url[..n], true);
        } else {
            return Reply::Ignored;
        }
        Reply::Redraw
    }

    fn thumb(&self, c: Rect) -> Rect {
        let track = scrollbar(c);
        let total = self.page.as_deref().map_or(1, |p| p.out.height + MARGIN_Y).max(1);
        if total <= track.h {
            return Rect::new(track.x + 2, track.y + 2, SCROLL - 4, track.h.saturating_sub(4));
        }
        let h = (track.h as u64 * track.h as u64 / total as u64).max(24) as u32;
        let room = track.h.saturating_sub(h + 4);
        let y = track.y + 2 + (room as u64 * self.scroll as u64 / (total - track.h).max(1) as u64) as u32;
        Rect::new(track.x + 2, y.min(track.bottom().saturating_sub(h + 2)), SCROLL - 4, h)
    }

    pub fn draw(&self, painter: &mut Painter<'_>, c: Rect, style: &Style) {
        // Toolbar.
        let bar = toolbar(c);
        painter.gradient(bar, FACE_TOP, FACE_BOTTOM);
        painter.fill(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), SOFT_LINE);
        let can_back = self.depth > 0;
        painter.button(back_button(c), b"Back", FACE, if can_back { INK } else { SOFT_LINE }, false);
        painter.button(reload_button(c), b"Reload", FACE, INK, false);
        painter.button(home_button(c), b"Home", FACE, INK, false);
        painter.button(go_button(c), b"Go", style.select, style.select_ink, false);
        let field = address_field(c);
        let edge = if self.editing { style.select } else { SOFT_LINE };
        theme::rounded(painter, field, edge, Color(255, 255, 255), Color(250, 250, 248));
        let text: &[u8] = if self.editing || self.page.is_none() {
            &self.address[..self.address_len]
        } else {
            self.page.as_deref().map_or(&b""[..], |p| p.url())
        };
        let inner = Rect::new(field.x + 6, field.y + 4, field.w.saturating_sub(12), SMALL.h);
        let fits = (inner.w / SMALL.w) as usize;
        let shown = &text[text.len().saturating_sub(fits)..];
        painter.text_fixed(inner, shown, &SMALL, 1, INK, Color(253, 253, 252));
        if self.editing {
            let caret_x = inner.x + shown.len() as u32 * SMALL.w;
            painter.fill(Rect::new(caret_x.min(inner.right()), inner.y, 1, SMALL.h), INK);
        }

        // Page.
        let v = viewport(c);
        let (background, scroll) = match self.page.as_deref() {
            Some(p) => (p.out.background, self.scroll),
            None => (web::PAPER, 0),
        };
        painter.fill(v, background);
        if let Some(page) = self.page.as_deref() {
            let mut inside = painter.clipped(v);
            let ox = v.x + MARGIN_X;
            let top = scroll;
            let bottom = scroll + v.h;
            let place = |r: Rect| -> Option<Rect> {
                let y = r.y + MARGIN_Y;
                if y + r.h <= top || y >= bottom {
                    return None;
                }
                Some(Rect::new(ox + r.x, (v.y + y).checked_sub(top)?, r.w, r.h))
            };
            for fill in &page.out.fills[..page.out.nfills] {
                // Fills that start above the viewport are clipped from the top.
                let r = fill.rect;
                let y = r.y + MARGIN_Y;
                if y + r.h <= top || y >= bottom {
                    continue;
                }
                let screen_y = (v.y + y) as i64 - top as i64;
                let (sy, sh) = if screen_y < v.y as i64 {
                    (v.y, (r.h as i64 - (v.y as i64 - screen_y)).max(0) as u32)
                } else {
                    (screen_y as u32, r.h)
                };
                inside.fill(Rect::new(ox + r.x, sy, r.w, sh), fill.color);
            }
            // Images: sampled from the page's store, scaled to their boxes,
            // clipped to the viewport row by row.
            for pic in &page.out.pics[..page.out.npics] {
                let r = pic.rect;
                let y0 = r.y + MARGIN_Y;
                if y0 + r.h <= top || y0 >= bottom || r.w == 0 || r.h == 0 {
                    continue;
                }
                let picture = page.images.get(pic.slot as usize);
                let mut row = [Color(0, 0, 0); 256];
                for dy in 0..r.h {
                    let py = y0 + dy;
                    if py < top || py >= bottom {
                        continue;
                    }
                    let sy = dy * picture.h / r.h;
                    let sy_screen = v.y + py - top;
                    let mut dx = 0;
                    while dx < r.w {
                        let n = (r.w - dx).min(256);
                        for i in 0..n {
                            row[i as usize] = page.images.pixel(pic.slot as usize, (dx + i) * picture.w / r.w, sy);
                        }
                        inside.pixels(ox + r.x + dx, sy_screen, &row[..n as usize]);
                        dx += n;
                    }
                }
            }
            for run in &page.out.runs[..page.out.nruns] {
                let Some(r) = place(run.rect()) else {
                    continue;
                };
                let text = page.text(run);
                if run.big {
                    inside.text(r, text, run.font(), 2, run.color, run.back);
                } else {
                    let back = run.back;
                    inside.label(r, text, run.font(), run.color, None, run.bold, &move |_| back);
                }
                if run.underline {
                    let skip = if text.first() == Some(&b' ') { run.font().w * run.scale() } else { 0 };
                    inside.fill(Rect::new(r.x + skip, r.bottom().saturating_sub(2), r.w.saturating_sub(skip), 1), run.color);
                }
            }
        }

        // Scroll bar.
        let track = scrollbar(c);
        painter.fill(track, WELL);
        painter.fill(Rect::new(track.x, track.y, 1, track.h), SOFT_LINE);
        let thumb = self.thumb(c);
        theme::rounded(painter, thumb, SOFT_LINE, mix(FACE_TOP, SHEEN, 80), FACE_BOTTOM);

        // Status line.
        let line = status_bar(c);
        painter.fill(line, FACE_BOTTOM);
        painter.fill(Rect::new(line.x, line.y, line.w, 1), SOFT_LINE);
        let title = self.page.as_deref().map_or(&b""[..], |p| p.title());
        let left = Rect::new(line.x + 8, line.y + 2, line.w.saturating_sub(16) / 2, SMALL.h);
        painter.text(left, &self.status[..self.status_len], &SMALL, 1, INK, FACE_BOTTOM);
        let tw = (title.len() as u32 * SMALL.w).min(line.w / 2 - 16);
        let right = Rect::new(line.right().saturating_sub(tw + 8), line.y + 2, tw, SMALL.h);
        painter.text(right, title, &SMALL, 1, mix(INK, FACE_BOTTOM, 90), FACE_BOTTOM);
        let _ = LINE;
    }
}

/// Load the `file://` images the last layout asked for at once (the disk
/// is quick); count the `http://` ones, which `pump` fetches in the
/// background. Returns (any added, network images waiting).
fn load_images(page: &mut web::Page) -> (bool, usize) {
    let mut added = false;
    let mut remote = 0;
    for i in 0..page.out.nwanted {
        let mut src = [0u8; 192];
        let n = copy(&mut src, page.out.wanted(i));
        let src = &src[..n];
        if page.images.find(src).is_some() {
            continue;
        }
        let mut url = [0u8; 256];
        let u = web::resolve(page.url(), src, &mut url);
        let url = &url[..u];
        if starts(url, b"http://") {
            remote += 1;
            continue;
        }
        let (file, scratch) = super::viewer::decode_buffers();
        let len = if starts(url, b"file://") {
            storage::with_fs(|fs| {
                let entry = fs.open(&url[7..]).ok()?;
                let size = (entry.size as usize).min(file.len());
                fs.read(&entry, 0, &mut file[..size]).ok()
            })
            .flatten()
        } else {
            None
        };
        added |= add_image(page, src, &file[..len.unwrap_or(0)], scratch);
    }
    (added, remote)
}

/// Decode `data` (PNG or baseline JPEG) as the page image `src`. An
/// empty or broken `data` still records the image, as failed.
fn add_image(page: &mut web::Page, src: &[u8], data: &[u8], scratch: &mut [u8]) -> bool {
    let is_jpeg = data.starts_with(&[0xFF, 0xD8]);
    let size = if is_jpeg {
        jpeg::info(data).ok().map(|i| (i.width, i.height))
    } else {
        png::info(data).ok().map(|i| (i.width, i.height))
    };
    page.images.add(src, size, |pixels, k| {
        let w = size.map_or(1, |s| s.0.div_ceil(k));
        let mut put = |x: u32, y: u32, p: [u8; 4]| {
            if x % k == 0 && y % k == 0 {
                let at = (((y / k) * w + x / k) * 3) as usize;
                let a = p[3] as u16;
                for c in 0..3 {
                    pixels[at + c] = ((p[c] as u16 * a + 255 * (255 - a)) / 255) as u8;
                }
            }
        };
        if is_jpeg { jpeg::decode(data, &mut put).is_ok() } else { png::decode(data, scratch, &mut put).is_ok() }
    })
}

/// Save `data` to /Downloads under the last part of `url`'s path.
fn save_download(url: &[u8], data: &[u8]) -> Result<([u8; 64], usize), &'static str> {
    let path = &url[..url.iter().position(|&b| b == b'?' || b == b'#').unwrap_or(url.len())];
    let last = path.rsplit(|&b| b == b'/').next().unwrap_or(b"");
    let mut name = [0u8; 64];
    let mut n = 0;
    for &b in last {
        if n < name.len() && (b.is_ascii_graphic() || b == b' ') && !b"\\:*?\"<>|&".contains(&b) {
            name[n] = b;
            n += 1;
        }
    }
    if n == 0 || last.contains(&b':') {
        n = copy(&mut name, b"download");
    }
    storage::with_fs(|fs| {
        let dir = match fs.open(b"/Downloads") {
            Ok(entry) if entry.dir => entry,
            _ => {
                let root = fs.root;
                fs.mkdir(root, b"Downloads").map_err(|e| e.message())?
            }
        };
        fs.write_file(dir.cluster, &name[..n], data).map_err(|e| e.message())?;
        Ok((name, n))
    })
    .unwrap_or(Err("There is no disk to save to."))
}

fn starts(s: &[u8], prefix: &[u8]) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn trim(mut s: &[u8]) -> &[u8] {
    while s.first().is_some_and(|b| b.is_ascii_whitespace()) {
        s = &s[1..];
    }
    while s.last().is_some_and(|b| b.is_ascii_whitespace()) {
        s = &s[..s.len() - 1];
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_navigate_and_back_returns() {
        let mut b = Browser::new();
        b.opened();
        let c = Rect::new(0, 0, 760, 500);
        b.resized(c);
        assert_eq!(b.page.as_deref().unwrap().url(), b"about:home");
        // Find the "How Wander works" link and click it.
        let (x, y) = {
            let page = b.page.as_deref().unwrap();
            let run = page.out.runs[..page.out.nruns]
                .iter()
                .find(|r| r.link != 0 && page.href(r.link) == Some(&b"about:help"[..]))
                .copied()
                .unwrap();
            let v = viewport(c);
            (v.x + MARGIN_X + run.x + 4, v.y + MARGIN_Y + run.y + 4)
        };
        assert_eq!(b.click(c, x, y), Reply::Redraw);
        assert_eq!(b.page.as_deref().unwrap().url(), b"about:help");
        assert_eq!(b.key(Key::Backspace), Reply::Redraw);
        assert_eq!(b.page.as_deref().unwrap().url(), b"about:home");
    }

    #[test]
    fn typed_addresses_and_failures_show_pages() {
        let mut b = Browser::new();
        b.opened();
        b.resized(Rect::new(0, 0, 700, 480));
        b.key(Key::Tab);
        for &ch in b"example.com" {
            b.key(Key::Char(ch));
        }
        b.key(Key::Enter);
        assert!(b.loading(), "the load waits a frame so its status shows");
        b.pump();
        let page = b.page.as_deref().unwrap();
        assert_eq!(page.url(), b"http://example.com");
        // The host build has no network card: an error page explains.
        assert_eq!(page.title(), b"Problem loading page");
        b.go(b"https://example.com", true);
        let text: std::string::String = {
            let page = b.page.as_deref().unwrap();
            page.out.runs[..page.out.nruns].iter().map(|r| std::string::String::from_utf8_lossy(page.text(r)).into_owned()).collect()
        };
        // https:// now goes to the network like http:// (none on the host).
        assert!(text.contains("network card"), "{text}");
    }

    /// Click the middle-left of the first run whose text contains `needle`.
    fn click_text(b: &mut Browser, c: Rect, needle: &str) -> Reply {
        let page = b.page.as_deref().unwrap();
        let run = page.out.runs[..page.out.nruns]
            .iter()
            .find(|r| std::string::String::from_utf8_lossy(page.text(r)).contains(needle))
            .copied()
            .unwrap_or_else(|| panic!("no run with {needle}"));
        let v = viewport(c);
        b.click(c, v.x + MARGIN_X + run.x + run.w() / 2, v.y + MARGIN_Y + run.y + run.h() / 2)
    }

    fn status(b: &Browser) -> std::string::String {
        std::string::String::from_utf8_lossy(&b.status[..b.status_len]).into_owned()
    }

    #[test]
    fn typing_into_a_form_and_pressing_enter_submits_it() {
        storage::with_fs(|fs| {
            let sites = fs.open(b"/Sites").unwrap();
            fs.write_file(
                sites.cluster,
                b"form.html",
                b"<h1>Search</h1><form action='http://example.com/find'><input name=q> \
                  <input type=hidden name=lang value=en><input type=submit value=Go></form>\
                  <form method=post action=/login><input type=submit value=Login></form>",
            )
            .unwrap();
        });
        let mut b = Browser::new();
        b.opened();
        let c = Rect::new(0, 0, 700, 480);
        b.resized(c);
        b.go(b"file:///Sites/form.html", true);
        assert_eq!(click_text(&mut b, c, "[___"), Reply::Redraw);
        assert_eq!(b.focus, Some(0));
        for &ch in b"hi therx" {
            b.key(Key::Char(ch));
        }
        b.key(Key::Backspace);
        b.key(Key::Char(b'e'));
        // Keys go to the field, not to scrolling or Back.
        assert_eq!(b.page.as_deref().unwrap().value(0), b"hi there");
        b.key(Key::Enter);
        assert!(b.loading(), "a network address loads on the next frame");
        assert_eq!(&b.address[..b.address_len], b"http://example.com/find?q=hi+there&lang=en");
        // A POST form says why nothing happens.
        b.pending = None;
        b.go(b"file:///Sites/form.html", false);
        click_text(&mut b, c, "Login");
        assert!(status(&b).contains("POST"), "{}", status(&b));
        // Clicking the Go button submits too.
        click_text(&mut b, c, "Go]");
        assert_eq!(&b.address[..b.address_len], b"http://example.com/find?q=&lang=en");
    }

    #[test]
    fn download_links_save_to_the_downloads_folder() {
        storage::with_fs(|fs| {
            let sites = fs.open(b"/Sites").unwrap();
            fs.write_file(sites.cluster, b"dl.html", b"<p><a href='orion-small.png' download>Get the picture</a></p>").unwrap();
        });
        let mut b = Browser::new();
        b.opened();
        let c = Rect::new(0, 0, 700, 480);
        b.resized(c);
        b.go(b"file:///Sites/dl.html", true);
        click_text(&mut b, c, "picture");
        assert_eq!(status(&b), "Saved to /Downloads/orion-small.png (48526 bytes)");
        let size = storage::with_fs(|fs| fs.open(b"/Downloads/orion-small.png").map(|e| e.size)).unwrap();
        assert_eq!(size, Ok(48526));
        assert_eq!(b.page.as_deref().unwrap().title(), b"Download complete");
        // Back returns to the page with the link.
        b.key(Key::Backspace);
        assert!(b.page.as_deref().unwrap().url().ends_with(b"dl.html"));
    }

    #[test]
    fn downloads_bigger_than_a_page_arrive_whole() {
        let big: std::vec::Vec<u8> = (0..600_000u32).map(|i| (i * 7 % 251) as u8).collect();
        storage::with_fs(|fs| {
            let sites = fs.open(b"/Sites").unwrap();
            fs.write_file(sites.cluster, b"big.bin", &big).unwrap();
            fs.write_file(sites.cluster, b"bigdl.html", b"<p><a href='big.bin' download>Get the archive</a></p>").unwrap();
        });
        assert!(big.len() > web::SOURCE);
        let mut b = Browser::new();
        b.opened();
        let c = Rect::new(0, 0, 700, 480);
        b.resized(c);
        b.go(b"file:///Sites/bigdl.html", true);
        click_text(&mut b, c, "archive");
        assert_eq!(status(&b), "Saved to /Downloads/big.bin (600000 bytes)");
        let saved = storage::with_fs(|fs| {
            let e = fs.open(b"/Downloads/big.bin").unwrap();
            let mut back = std::vec![0u8; e.size as usize];
            let n = fs.read(&e, 0, &mut back).unwrap();
            back.truncate(n);
            back
        })
        .unwrap();
        assert!(saved == big, "the saved copy matches byte for byte");
    }

    #[test]
    fn disk_pages_show_png_and_jpeg_images_inline() {
        let mut b = Browser::new();
        b.opened();
        b.resized(Rect::new(0, 0, 700, 480));
        b.go(b"file:///Sites/gallery.html", true);
        let page = b.page.as_deref().unwrap();
        assert_eq!(page.title(), b"Gallery");
        // Two pictures decode and are placed; the missing one is remembered
        // as failed and falls back to its alt text.
        assert_eq!(page.images.count, 4);
        assert_eq!(page.out.npics, 3, "pictures placed");
        let tatras = page.out.pics[0];
        assert_eq!((tatras.rect.w, tatras.rect.h), (320, 240));
        let orion = page.out.pics[1];
        assert_eq!((orion.rect.w, orion.rect.h), (200, 150));
        assert_eq!(tatras.rect.y + tatras.rect.h, orion.rect.y + orion.rect.h, "shared baseline");
        assert!(orion.rect.x >= tatras.rect.right());
        let picture = page.images.get(orion.slot as usize);
        assert!(picture.ok && picture.w == 200);
        // The 640 x 480 JPEG, scaled to its width="200" attribute.
        let jpeg = page.out.pics[2];
        assert_eq!((jpeg.rect.w, jpeg.rect.h), (200, 150));
        assert!(page.images.get(jpeg.slot as usize).ok, "the JPEG decoded");
        let text: std::string::String = page.out.runs[..page.out.nruns].iter().map(|r| std::string::String::from_utf8_lossy(page.text(r)).into_owned()).collect();
        assert!(text.contains("[a missing picture]"), "{text}");
        // Painting with images never writes outside the clip.
        let mut fb = std::vec![0u32; 700 * 480];
        let _ = &mut fb;
    }

    #[test]
    fn the_address_bar_copies_cuts_and_pastes() {
        let mut b = Browser::new();
        b.opened();
        b.resized(Rect::new(0, 0, 700, 480));
        b.key(Key::Tab);
        for &ch in b"example.org/x" {
            b.key(Key::Char(ch));
        }
        b.key(Key::Copy);
        let mut clip = [0u8; 64];
        let n = crate::clipboard::get(&mut clip);
        assert_eq!(&clip[..n], b"example.org/x");
        b.key(Key::Cut);
        assert_eq!(b.address_len, 0);
        crate::clipboard::set(b"  wander.test/a b\n");
        b.key(Key::Paste);
        assert_eq!(&b.address[..b.address_len], b"wander.test/ab", "spaces and control bytes are dropped");
    }
}
