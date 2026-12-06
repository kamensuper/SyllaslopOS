//! Networking: a polled, single-connection IPv4 stack over an Intel e1000
//! card. It is just enough for the Browser: DHCP for an address (falling
//! back to QEMU's user-network defaults), ARP, DNS over UDP, a TCP client
//! and HTTP/1.0 GET. Everything blocks the caller while it runs, bounded by
//! poll budgets so a dead network cannot hang the desktop for long.
//!
//! The protocol code is generic over `Nic`, so the host tests can check the
//! parsers and builders without hardware.

#[cfg(target_os = "none")]
mod e1000;
pub mod tls;
pub mod x509;

pub const MTU_FRAME: usize = 1536;

/// A network card: send and receive raw Ethernet frames.
pub trait Nic {
    fn mac(&self) -> [u8; 6];
    fn send(&mut self, frame: &[u8]) -> bool;
    /// One received frame, if any is waiting.
    fn recv(&mut self, buf: &mut [u8]) -> Option<usize>;
    /// Wait a little (about a microsecond or more) between polls.
    fn pause(&mut self);
    /// Milliseconds from a real clock, if the card's host has one. With
    /// it, timeouts are real time; without it (tests), they count polls.
    fn millis(&mut self) -> Option<u64> {
        None
    }
}

type Ip = [u8; 4];
const BROADCAST: [u8; 6] = [0xff; 6];

fn sum(data: &[u8], mut acc: u32) -> u32 {
    let mut chunks = data.chunks_exact(2);
    for c in &mut chunks {
        acc += u16::from_be_bytes([c[0], c[1]]) as u32;
    }
    if let [last] = chunks.remainder() {
        acc += (*last as u32) << 8;
    }
    acc
}

/// The Internet checksum of `data`, starting from a partial sum.
pub fn checksum(data: &[u8], start: u32) -> u16 {
    let mut acc = sum(data, start);
    while acc >> 16 != 0 {
        acc = (acc & 0xffff) + (acc >> 16);
    }
    !(acc as u16)
}

fn pseudo(src: Ip, dst: Ip, proto: u8, len: usize) -> u32 {
    let mut p = [0u8; 12];
    p[..4].copy_from_slice(&src);
    p[4..8].copy_from_slice(&dst);
    p[9] = proto;
    p[10..12].copy_from_slice(&(len as u16).to_be_bytes());
    sum(&p, 0)
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

// --------------------------------------------------------------------- URLs

/// The parts of an `http[s]://host[:port]/path` URL.
pub struct Url<'a> {
    pub host: &'a [u8],
    pub port: u16,
    pub path: &'a [u8],
    /// https: TLS 1.3 with certificate verification.
    pub secure: bool,
}

pub fn parse_url(url: &[u8]) -> Option<Url<'_>> {
    let scheme = |s: &[u8]| (url.len() > s.len() && url[..s.len()].eq_ignore_ascii_case(s)).then(|| &url[s.len()..]);
    let (rest, secure) = match scheme(b"https://") {
        Some(r) => (r, true),
        None => (scheme(b"http://")?, false),
    };
    let path_at = rest.iter().position(|&b| b == b'/' || b == b'?').unwrap_or(rest.len());
    let authority = &rest[..path_at];
    let path: &[u8] = if path_at == rest.len() { b"/" } else { &rest[path_at..] };
    let path = &path[..path.iter().position(|&b| b == b'#').unwrap_or(path.len())];
    let (host, port) = match authority.iter().rposition(|&b| b == b':') {
        Some(c) => {
            let digits = &authority[c + 1..];
            let mut port: u32 = 0;
            for &d in digits {
                if !d.is_ascii_digit() {
                    return None;
                }
                port = port * 10 + (d - b'0') as u32;
            }
            (&authority[..c], u16::try_from(port).ok().filter(|&p| p != 0)?)
        }
        None => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty() {
        return None;
    }
    Some(Url { host, port, path, secure })
}

/// A DHCP message of `kind` (1 discover, 3 request) into `msg`; its length.
pub fn dhcp_message(msg: &mut [u8; 300], xid: u32, kind: u8, mac: [u8; 6], requested: Option<(Ip, Ip)>) -> usize {
    msg.fill(0);
    msg[..4].copy_from_slice(&[1, 1, 6, 0]);
    msg[4..8].copy_from_slice(&xid.to_be_bytes());
    msg[10] = 0x80; // ask for a broadcast reply
    msg[28..34].copy_from_slice(&mac);
    msg[236..240].copy_from_slice(&[99, 130, 83, 99]);
    let mut n = 240;
    msg[n..n + 3].copy_from_slice(&[53, 1, kind]);
    n += 3;
    if let Some((ip, server)) = requested {
        msg[n..n + 2].copy_from_slice(&[50, 4]);
        msg[n + 2..n + 6].copy_from_slice(&ip);
        msg[n + 6..n + 8].copy_from_slice(&[54, 4]);
        msg[n + 8..n + 12].copy_from_slice(&server);
        n += 12;
    }
    msg[n..n + 5].copy_from_slice(&[55, 3, 1, 3, 6]);
    msg[n + 5] = 255;
    n + 6
}

/// A DHCP reply of type `want` (2 offer, 5 ack) for `xid`:
/// (your ip, server, mask, router, dns).
pub fn dhcp_reply(reply: &[u8], xid: u32, want: u8) -> Option<(Ip, Ip, Ip, Ip, Ip)> {
    if reply.len() < 240 || reply[0] != 2 || be32(&reply[4..]) != xid || reply[236..240] != [99, 130, 83, 99] {
        return None;
    }
    let yours: Ip = reply[16..20].try_into().ok()?;
    let (mut kind, mut server, mut mask, mut router, mut dns) = (0, [0; 4], [255, 255, 255, 0], [0; 4], [0; 4]);
    let mut at = 240;
    while at + 1 < reply.len() && reply[at] != 255 {
        if reply[at] == 0 {
            at += 1;
            continue;
        }
        let (code, len) = (reply[at], reply[at + 1] as usize);
        let value = reply.get(at + 2..at + 2 + len)?;
        match code {
            53 if len >= 1 => kind = value[0],
            54 if len >= 4 => server.copy_from_slice(&value[..4]),
            1 if len >= 4 => mask.copy_from_slice(&value[..4]),
            3 if len >= 4 => router.copy_from_slice(&value[..4]),
            6 if len >= 4 => dns.copy_from_slice(&value[..4]),
            _ => {}
        }
        at += 2 + len;
    }
    (kind == want).then_some((yours, server, mask, router, dns))
}

fn dotted(host: &[u8]) -> Option<Ip> {
    let mut ip = [0u8; 4];
    let mut parts = host.split(|&b| b == b'.');
    for slot in &mut ip {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 3 || !p.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *slot = u8::try_from(p.iter().fold(0u32, |a, &d| a * 10 + (d - b'0') as u32)).ok()?;
    }
    parts.next().is_none().then_some(ip)
}

// ---------------------------------------------------------------------- DNS

/// Build an A query for `name` with `id` into `out`, returning its length.
pub fn dns_query(name: &[u8], id: u16, out: &mut [u8]) -> Option<usize> {
    if name.len() > 250 || out.len() < name.len() + 18 {
        return None;
    }
    out[..12].copy_from_slice(&[0, 0, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    out[..2].copy_from_slice(&id.to_be_bytes());
    let mut n = 12;
    for label in name.split(|&b| b == b'.').filter(|l| !l.is_empty()) {
        if label.len() > 63 {
            return None;
        }
        out[n] = label.len() as u8;
        out[n + 1..n + 1 + label.len()].copy_from_slice(label);
        n += 1 + label.len();
    }
    out[n..n + 5].copy_from_slice(&[0, 0, 1, 0, 1]);
    Some(n + 5)
}

fn skip_name(msg: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let len = *msg.get(at)? as usize;
        if len == 0 {
            return Some(at + 1);
        }
        if len & 0xc0 == 0xc0 {
            return Some(at + 2);
        }
        at += 1 + len;
    }
}

/// The first A record in a response to query `id`.
pub fn dns_answer(msg: &[u8], id: u16) -> Option<Ip> {
    if msg.len() < 12 || be16(msg) != id || msg[2] & 0x80 == 0 || msg[3] & 0x0f != 0 {
        return None;
    }
    let (questions, answers) = (be16(&msg[4..]), be16(&msg[6..]));
    let mut at = 12;
    for _ in 0..questions {
        at = skip_name(msg, at)? + 4;
    }
    for _ in 0..answers {
        at = skip_name(msg, at)?;
        let head = msg.get(at..at + 10)?;
        let (kind, class, len) = (be16(head), be16(&head[2..]), be16(&head[8..]) as usize);
        at += 10;
        let data = msg.get(at..at + len)?;
        if kind == 1 && class == 1 && len == 4 {
            return Some([data[0], data[1], data[2], data[3]]);
        }
        at += len;
    }
    None
}

// --------------------------------------------------------------------- SNTP

/// Seconds from the NTP epoch (1900) to the UNIX epoch (1970).
pub const NTP_UNIX_OFFSET: i64 = 2_208_988_800;
/// The server asked for the time.
pub const TIME_SERVER: &[u8] = b"pool.ntp.org";

/// A 48-byte SNTP client request: leap 0, version 4, mode 3 (client).
pub fn sntp_request() -> [u8; 48] {
    let mut q = [0u8; 48];
    q[0] = 0x23;
    q
}

/// The server's transmit time as UNIX seconds, from an SNTP reply. Refuses
/// anything that is not a server (or broadcast) reply, a "kiss of death"
/// (stratum 0), an unsynchronised server (leap 3) or an empty timestamp.
/// Good until the NTP era wraps in 2036.
pub fn sntp_parse(reply: &[u8]) -> Option<i64> {
    if reply.len() < 48 {
        return None;
    }
    let (leap, mode, stratum) = (reply[0] >> 6, reply[0] & 7, reply[1]);
    if !(mode == 4 || mode == 5) || leap == 3 || stratum == 0 || stratum > 15 {
        return None;
    }
    let seconds = be32(&reply[40..]);
    if seconds == 0 {
        return None;
    }
    Some(i64::from(seconds) - NTP_UNIX_OFFSET)
}

// --------------------------------------------------------------------- HTTP

/// A parsed HTTP response held in a buffer: the body has been moved to the
/// front (de-chunked if needed).
#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body_len: usize,
    /// The `Location` header, copied into `location[..location_len]`.
    pub location: [u8; 256],
    pub location_len: usize,
    pub html: bool,
    /// The reply filled the whole buffer, so the body was probably cut off.
    pub truncated: bool,
}

fn header<'a>(head: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    head.split(|&b| b == b'\n').find_map(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let colon = line.iter().position(|&b| b == b':')?;
        if !line[..colon].eq_ignore_ascii_case(name) {
            return None;
        }
        let mut v = &line[colon + 1..];
        while v.first() == Some(&b' ') {
            v = &v[1..];
        }
        Some(v)
    })
}

/// Parse the response in `buf[..len]` and move its body to the front.
pub fn parse_response(buf: &mut [u8], len: usize) -> Option<Response> {
    let data = &buf[..len];
    let split = (0..len.saturating_sub(3)).find(|&i| &data[i..i + 4] == b"\r\n\r\n").map(|i| (i, i + 4))
        .or_else(|| (0..len.saturating_sub(1)).find(|&i| &data[i..i + 2] == b"\n\n").map(|i| (i, i + 2)))?;
    let head = &data[..split.0];
    if !head.starts_with(b"HTTP/") {
        return None;
    }
    let code_at = head.iter().position(|&b| b == b' ')? + 1;
    let code = head.get(code_at..code_at + 3)?;
    if !code.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let status = code.iter().fold(0u16, |a, &d| a * 10 + (d - b'0') as u16);
    let mut location = [0u8; 256];
    let mut location_len = 0;
    if let Some(l) = header(head, b"location") {
        location_len = l.len().min(256);
        location[..location_len].copy_from_slice(&l[..location_len]);
    }
    let html = header(head, b"content-type").map_or(true, |t| {
        let t = &t[..t.len().min(32)];
        t.windows(4).any(|w| w.eq_ignore_ascii_case(b"html")) || t.windows(4).any(|w| w.eq_ignore_ascii_case(b"text"))
    });
    let chunked = header(head, b"transfer-encoding").is_some_and(|v| v.windows(7).any(|w| w.eq_ignore_ascii_case(b"chunked")));
    let body = split.1;
    let body_len = if chunked {
        // Copy each chunk down to the front in place.
        let (mut read, mut write) = (body, 0);
        loop {
            let line_end = match buf[read..len].iter().position(|&b| b == b'\n') {
                Some(p) => read + p,
                None => break,
            };
            let mut size = 0usize;
            for &b in &buf[read..line_end] {
                match (b as char).to_digit(16) {
                    Some(d) => size = size * 16 + d as usize,
                    None => break,
                }
            }
            read = line_end + 1;
            if size == 0 {
                break;
            }
            let take = size.min(len - read);
            buf.copy_within(read..read + take, write);
            write += take;
            read += take;
            if take < size {
                break;
            }
            // The CRLF after the chunk.
            while read < len && (buf[read] == b'\r' || buf[read] == b'\n') {
                read += 1;
                if buf[read - 1] == b'\n' {
                    break;
                }
            }
        }
        write
    } else {
        buf.copy_within(body..len, 0);
        len - body
    };
    let truncated = len >= buf.len();
    Some(Response {
        status,
        body_len,
        location,
        location_len,
        html,
        truncated,
    })
}

// -------------------------------------------------------------------- stack

/// How many polls an exchange waits for an answer before retrying.
const PATIENCE: u32 = 400_000;

pub struct Stack<N: Nic> {
    nic: N,
    mac: [u8; 6],
    ip: Ip,
    mask: Ip,
    gateway: Ip,
    dns: Ip,
    configured: bool,
    /// Counters for diagnostics: frames received and sent, DHCP lease got.
    frames_in: u32,
    frames_out: u32,
    leased: bool,
    arp: [(Ip, [u8; 6]); 8],
    arp_next: usize,
    frame: [u8; MTU_FRAME],
    out: [u8; MTU_FRAME],
    ident: u16,
    port: u16,
    seq: u32,
}

/// What a TCP segment says, borrowed from the receive buffer.
struct Segment {
    seq: u32,
    ack: u32,
    flags: u8,
    data_at: usize,
    data_len: usize,
}

const FIN: u8 = 0x01;
const SYN: u8 = 0x02;
const RST: u8 = 0x04;
const PSH: u8 = 0x08;
const ACK: u8 = 0x10;

impl<N: Nic> Stack<N> {
    pub fn new(nic: N) -> Self {
        let mac = nic.mac();
        Self {
            nic,
            mac,
            ip: [0; 4],
            mask: [255, 255, 255, 0],
            gateway: [0; 4],
            dns: [0; 4],
            configured: false,
            frames_in: 0,
            frames_out: 0,
            leased: false,
            arp: [([0; 4], [0; 6]); 8],
            arp_next: 0,
            frame: [0; MTU_FRAME],
            out: [0; MTU_FRAME],
            ident: 1,
            port: 49152 + (mac[5] as u16) * 16,
            seq: u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]),
        }
    }

    /// (frames received, frames sent, DHCP lease, our address, DNS server).
    pub fn stats(&self) -> (u32, u32, bool, Ip, Ip) {
        (self.frames_in, self.frames_out, self.leased, self.ip, self.dns)
    }

    pub fn address(&self) -> (Ip, Ip, Ip) {
        (self.ip, self.gateway, self.dns)
    }

    /// Receive one frame into `self.frame`; answer ARP on the way.
    fn poll(&mut self) -> Option<usize> {
        let len = self.nic.recv(&mut self.frame)?;
        self.frames_in = self.frames_in.wrapping_add(1);
        if len < 14 {
            return None;
        }
        let kind = be16(&self.frame[12..]);
        if kind == 0x0806 && len >= 42 {
            let op = be16(&self.frame[20..]);
            let sender_mac: [u8; 6] = self.frame[22..28].try_into().unwrap();
            let sender_ip: Ip = self.frame[28..32].try_into().unwrap();
            let target_ip: Ip = self.frame[38..42].try_into().unwrap();
            if sender_ip != [0; 4] {
                self.learn(sender_ip, sender_mac);
            }
            if op == 1 && target_ip == self.ip && self.configured {
                let mut reply = [0u8; 42];
                self.arp_frame(&mut reply, 2, sender_mac, sender_ip);
                self.nic.send(&reply);
            }
            return None;
        }
        if kind != 0x0800 || len < 34 {
            return None;
        }
        Some(len)
    }

    fn learn(&mut self, ip: Ip, mac: [u8; 6]) {
        if let Some(entry) = self.arp.iter_mut().find(|e| e.0 == ip) {
            entry.1 = mac;
            return;
        }
        self.arp[self.arp_next] = (ip, mac);
        self.arp_next = (self.arp_next + 1) % self.arp.len();
    }

    fn arp_frame(&self, out: &mut [u8; 42], op: u16, target_mac: [u8; 6], target_ip: Ip) {
        let dst = if op == 1 { BROADCAST } else { target_mac };
        out[..6].copy_from_slice(&dst);
        out[6..12].copy_from_slice(&self.mac);
        out[12..14].copy_from_slice(&[0x08, 0x06]);
        out[14..22].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, op as u8]);
        out[22..28].copy_from_slice(&self.mac);
        out[28..32].copy_from_slice(&self.ip);
        out[32..38].copy_from_slice(if op == 1 { &[0; 6] } else { &target_mac });
        out[38..42].copy_from_slice(&target_ip);
    }

    fn resolve_mac(&mut self, ip: Ip) -> Option<[u8; 6]> {
        if ip == [255; 4] {
            return Some(BROADCAST);
        }
        let local = (0..4).all(|i| ip[i] & self.mask[i] == self.ip[i] & self.mask[i]);
        let hop = if local { ip } else { self.gateway };
        for _ in 0..4 {
            if let Some(entry) = self.arp.iter().find(|e| e.0 == hop && e.0 != [0; 4]) {
                return Some(entry.1);
            }
            let mut request = [0u8; 42];
            self.arp_frame(&mut request, 1, [0; 6], hop);
            self.frames_out = self.frames_out.wrapping_add(1);
            self.nic.send(&request);
            let since = self.nic.millis();
            let mut polls = 0;
            loop {
                self.poll();
                if self.arp.iter().any(|e| e.0 == hop) {
                    break;
                }
                self.nic.pause();
                polls += 1;
                if self.expired(since, 500, polls, PATIENCE / 4) {
                    break;
                }
            }
        }
        self.arp.iter().find(|e| e.0 == hop).map(|e| e.1)
    }

    /// Send an IPv4 packet whose payload is already in `self.out[34..34 + len]`.
    fn send_ip(&mut self, dst: Ip, proto: u8, len: usize) -> bool {
        let Some(mac) = self.resolve_mac(dst) else {
            return false;
        };
        let total = 20 + len;
        let o = &mut self.out;
        o[..6].copy_from_slice(&mac);
        o[6..12].copy_from_slice(&self.mac);
        o[12..14].copy_from_slice(&[0x08, 0x00]);
        let ip = &mut o[14..34];
        ip.copy_from_slice(&[0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, proto, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        ip[2..4].copy_from_slice(&(total as u16).to_be_bytes());
        ip[4..6].copy_from_slice(&self.ident.to_be_bytes());
        ip[12..16].copy_from_slice(&self.ip);
        ip[16..20].copy_from_slice(&dst);
        let c = checksum(ip, 0);
        ip[10..12].copy_from_slice(&c.to_be_bytes());
        self.ident = self.ident.wrapping_add(1);
        let frame_len = (14 + total).max(60);
        if 14 + total < 60 {
            self.out[14 + total..60].fill(0);
        }
        let frame = self.out;
        self.frames_out = self.frames_out.wrapping_add(1);
        self.nic.send(&frame[..frame_len])
    }

    /// The IPv4 payload of the frame in `self.frame`: (protocol, source,
    /// payload start, payload length), if it is addressed to us.
    fn ip_payload(&self, len: usize) -> Option<(u8, Ip, usize, usize)> {
        let ip = &self.frame[14..len];
        let ihl = (ip[0] & 0x0f) as usize * 4;
        let total = be16(&ip[2..]) as usize;
        if ip[0] >> 4 != 4 || ihl < 20 || total > ip.len() || total < ihl {
            return None;
        }
        let dst: Ip = ip[16..20].try_into().unwrap();
        if self.configured && dst != self.ip && dst != [255; 4] {
            return None;
        }
        Some((ip[9], ip[12..16].try_into().unwrap(), 14 + ihl, total - ihl))
    }

    fn send_udp(&mut self, dst: Ip, sport: u16, dport: u16, payload: &[u8]) -> bool {
        let len = 8 + payload.len();
        if 34 + len > MTU_FRAME {
            return false;
        }
        let u = &mut self.out[34..34 + len];
        u[..2].copy_from_slice(&sport.to_be_bytes());
        u[2..4].copy_from_slice(&dport.to_be_bytes());
        u[4..6].copy_from_slice(&(len as u16).to_be_bytes());
        u[6..8].copy_from_slice(&[0, 0]);
        u[8..].copy_from_slice(payload);
        let c = checksum(u, pseudo(self.ip, dst, 17, len));
        u[6..8].copy_from_slice(&(if c == 0 { 0xffff } else { c }).to_be_bytes());
        self.send_ip(dst, 17, len)
    }

    /// Send `payload` by UDP and wait for a datagram back on `sport` that
    /// `accept` takes. Returns true once it does.
    fn udp_exchange(&mut self, dst: Ip, sport: u16, dport: u16, payload: &[u8], accept: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        for _ in 0..3 {
            if !self.send_udp(dst, sport, dport, payload) {
                return false;
            }
            let since = self.nic.millis();
            let mut polls = 0;
            loop {
                if let Some(len) = self.poll() {
                    if let Some((17, _, at, plen)) = self.ip_payload(len) {
                        let u = &self.frame[at..at + plen];
                        if plen >= 8 && be16(&u[2..]) == sport && accept(&u[8..]) {
                            return true;
                        }
                    }
                } else {
                    self.nic.pause();
                }
                polls += 1;
                if self.expired(since, 2000, polls, PATIENCE) {
                    break;
                }
            }
        }
        false
    }

    /// Has `ms` passed since `since` (real clock), or `polls` reached
    /// `limit` when there is no clock?
    fn expired(&mut self, since: Option<u64>, ms: u64, polls: u32, limit: u32) -> bool {
        match (since, self.nic.millis()) {
            (Some(start), Some(now)) => now.saturating_sub(start) >= ms,
            _ => polls >= limit,
        }
    }

    /// The DHCP transaction id: fixed per card.
    fn xid(&self) -> u32 {
        u32::from_be_bytes([0x53, 0x4c, self.mac[4], self.mac[5]])
    }

    /// Take a DHCP lease (ip, server, mask, router, dns), or without one
    /// fall back to QEMU's user-network layout.
    fn apply_lease(&mut self, lease: Option<(Ip, Ip, Ip, Ip, Ip)>) {
        let (ip, mask, router, dns) = match lease {
            Some((ip, _, mask, router, dns)) => (ip, mask, router, if dns == [0; 4] { router } else { dns }),
            None => ([10, 0, 2, 15], [255, 255, 255, 0], [10, 0, 2, 2], [10, 0, 2, 3]),
        };
        self.leased = lease.is_some();
        self.ip = ip;
        self.mask = mask;
        self.gateway = router;
        self.dns = dns;
        self.configured = true;
    }

    /// Get an address by DHCP, or fall back to QEMU's user-network layout.
    /// Waits for the answers (SNTP uses it); fetches use the DHCP phases
    /// of `step` instead.
    pub fn configure(&mut self) {
        if self.configured {
            return;
        }
        let xid = self.xid();
        let mut msg = [0u8; 300];
        let mut offer: Option<(Ip, Ip, Ip, Ip, Ip)> = None;
        let n = dhcp_message(&mut msg, xid, 1, self.mac, None);
        let sent = msg;
        let got_offer = self.udp_exchange([255; 4], 68, 67, &sent[..n], &mut |r| {
            offer = dhcp_reply(r, xid, 2);
            offer.is_some()
        });
        let mut lease = None;
        if let (true, Some((ip, server, ..))) = (got_offer, offer) {
            let n = dhcp_message(&mut msg, xid, 3, self.mac, Some((ip, server)));
            let sent = msg;
            self.udp_exchange([255; 4], 68, 67, &sent[..n], &mut |r| {
                lease = dhcp_reply(r, xid, 5);
                lease.is_some()
            });
        }
        self.apply_lease(lease);
    }

    pub fn lookup(&mut self, host: &[u8]) -> Result<Ip, &'static str> {
        if let Some(ip) = dotted(host) {
            return Ok(ip);
        }
        let mut query = [0u8; 300];
        self.ident = self.ident.wrapping_add(7);
        let id = self.ident;
        let n = dns_query(host, id, &mut query).ok_or("That address is not a valid host name.")?;
        let mut found = None;
        let dns = self.dns;
        let port = self.next_port();
        self.udp_exchange(dns, port, 53, &query[..n], &mut |reply| {
            found = dns_answer(reply, id);
            found.is_some() || (reply.len() >= 4 && be16(reply) == id)
        });
        found.ok_or("The name could not be found (DNS).")
    }

    fn next_port(&mut self) -> u16 {
        self.port = if self.port >= 65000 { 49152 } else { self.port + 1 };
        self.port
    }

    fn send_tcp(&mut self, dst: Ip, sport: u16, dport: u16, seq: u32, ack: u32, flags: u8, data: &[u8]) -> bool {
        let opts: &[u8] = if flags & SYN != 0 { &[2, 4, 0x05, 0xb4] } else { &[] };
        let head = 20 + opts.len();
        let len = head + data.len();
        if 34 + len > MTU_FRAME {
            return false;
        }
        let t = &mut self.out[34..34 + len];
        t[..2].copy_from_slice(&sport.to_be_bytes());
        t[2..4].copy_from_slice(&dport.to_be_bytes());
        t[4..8].copy_from_slice(&seq.to_be_bytes());
        t[8..12].copy_from_slice(&ack.to_be_bytes());
        t[12] = ((head / 4) as u8) << 4;
        t[13] = flags;
        t[14..16].copy_from_slice(&8192u16.to_be_bytes());
        t[16..20].fill(0);
        t[20..head].copy_from_slice(opts);
        t[head..].copy_from_slice(data);
        let c = checksum(t, pseudo(self.ip, dst, 6, len));
        t[16..18].copy_from_slice(&c.to_be_bytes());
        self.send_ip(dst, 6, len)
    }

    fn segment(&self, len: usize, peer: Ip, sport: u16, dport: u16) -> Option<Segment> {
        let (proto, src, at, plen) = self.ip_payload(len)?;
        if proto != 6 || src != peer || plen < 20 {
            return None;
        }
        let t = &self.frame[at..at + plen];
        if be16(t) != sport || be16(&t[2..]) != dport {
            return None;
        }
        let off = (t[12] >> 4) as usize * 4;
        if off < 20 || off > plen {
            return None;
        }
        Some(Segment {
            seq: be32(&t[4..]),
            ack: be32(&t[8..]),
            flags: t[13],
            data_at: at + off,
            data_len: plen - off,
        })
    }

    /// Start fetching `url`. Nothing here waits for the network: DHCP
    /// (first time only), the DNS lookup and the TCP handshake all run in
    /// `step`, a slice at a time.
    pub fn begin(&mut self, url: &[u8]) -> Result<Fetch, &'static str> {
        self.begin_with(url, false)
    }

    /// Start a time sync with `host`: DHCP if needed, DNS, then SNTP, each
    /// a phase of `step` like a fetch's. `time_step` gives the result.
    pub fn begin_time(&mut self, host: &[u8]) -> Result<Fetch, &'static str> {
        let mut url = [0u8; 280];
        let n = host.len().min(255);
        url[..7].copy_from_slice(b"http://");
        url[7..7 + n].copy_from_slice(&host[..n]);
        url[7 + n] = b'/';
        self.begin_with(&url[..8 + n], true)
    }

    fn begin_with(&mut self, url: &[u8], ntp: bool) -> Result<Fetch, &'static str> {
        let parsed = parse_url(url).ok_or("Only http:// and https:// addresses can be fetched.")?;
        if parsed.host.len() > 255 {
            return Err("That address is not a valid host name.");
        }
        let ip = [0; 4];
        let mut request = [0u8; 1024];
        let mut n = 0;
        for part in [
            &b"GET "[..],
            parsed.path,
            b" HTTP/1.0\r\nHost: ",
            parsed.host,
            b"\r\nUser-Agent: Wander/0.1 (SyllaslopOS)\r\nAccept: text/html, text/plain, */*\r\nConnection: close\r\n\r\n",
        ] {
            let take = part.len().min(request.len() - n);
            request[n..n + take].copy_from_slice(&part[..take]);
            n += take;
        }
        let mut f = Fetch {
            phase: Phase::Connecting,
            ip,
            port: parsed.port,
            sport: self.next_port(),
            iss: 0,
            snd_nxt: 0,
            rcv_nxt: 0,
            acked: 0,
            request_end: 0,
            first: [0; 1024],
            first_len: 0,
            request,
            request_len: n,
            secure: parsed.secure,
            asked: false,
            now: 0,
            got: 0,
            wire: 0,
            idle: 0,
            idle_since: None,
            tries: 1,
            retries: 0,
            closed: false,
            host: [0; 256],
            host_len: parsed.host.len(),
            offer: ([0; 4], [0; 4]),
            dns_id: 0,
            dns_port: 0,
            ntp,
        };
        f.host[..parsed.host.len()].copy_from_slice(parsed.host);
        if parsed.secure {
            // The same request inside TLS 1.3, with the certificate checked
            // against Mozilla's roots, its dates and the host name.
            f.now = clock().ok_or("The clock could not be read, so the site's certificate cannot be checked.")?;
            let mut seed = [0u8; 64];
            crate::crypto::rng::fill(&mut seed);
            let client = tls_client();
            client.restart(parsed.host, seed[..32].try_into().unwrap(), seed[32..].try_into().unwrap());
            f.first_len = client.hello(&mut f.first);
        } else {
            f.first[..n].copy_from_slice(&request[..n]);
            f.first_len = n;
        }
        if self.configured {
            self.after_config(&mut f)?;
        } else {
            self.dhcp_send(&mut f, 1);
        }
        Ok(f)
    }

    /// Send DHCP message `kind` (1 discover, 3 request) for `f`.
    fn dhcp_send(&mut self, f: &mut Fetch, kind: u8) {
        let mut msg = [0u8; 300];
        let requested = (kind == 3).then_some(f.offer);
        let n = dhcp_message(&mut msg, self.xid(), kind, self.mac, requested);
        self.send_udp([255; 4], 68, 67, &msg[..n]);
        if f.phase != Phase::Dhcp(kind) {
            f.tries = 1;
        }
        f.phase = Phase::Dhcp(kind);
        f.idle = 0;
        f.idle_since = self.nic.millis();
    }

    /// The card has an address: look the host up, or connect at once to
    /// a dotted address.
    fn after_config(&mut self, f: &mut Fetch) -> Result<(), &'static str> {
        let mut host = [0u8; 256];
        host[..f.host_len].copy_from_slice(&f.host[..f.host_len]);
        if let Some(ip) = dotted(&host[..f.host_len]) {
            if f.ntp {
                self.ntp_send(f, ip);
            } else {
                self.connect(f, ip);
            }
            return Ok(());
        }
        self.ident = self.ident.wrapping_add(7);
        f.dns_id = self.ident;
        f.dns_port = self.next_port();
        f.tries = 1;
        self.dns_send(f)
    }

    fn dns_send(&mut self, f: &mut Fetch) -> Result<(), &'static str> {
        let mut query = [0u8; 300];
        let n = dns_query(&f.host[..f.host_len], f.dns_id, &mut query).ok_or("That address is not a valid host name.")?;
        let dns = self.dns;
        self.send_udp(dns, f.dns_port, 53, &query[..n]);
        f.phase = Phase::Dns;
        f.idle = 0;
        f.idle_since = self.nic.millis();
        Ok(())
    }

    /// Send the SNTP request to `ip` (again, on a retry).
    fn ntp_send(&mut self, f: &mut Fetch, ip: Ip) {
        if f.phase != Phase::Ntp {
            f.tries = 1;
        }
        f.ip = ip;
        self.send_udp(ip, f.sport, 123, &sntp_request());
        f.phase = Phase::Ntp;
        f.idle = 0;
        f.idle_since = self.nic.millis();
    }

    /// Advance a time sync from `begin_time` by at most `budget` receive
    /// attempts: None while it runs, then its UNIX seconds or the problem.
    pub fn time_step(&mut self, f: &mut Fetch, budget: u32) -> Option<Result<i64, &'static str>> {
        match self.step(f, &mut [], budget) {
            Step::Pending => None,
            Step::Done(Err(NTP_DONE)) => Some(Ok(f.now)),
            Step::Done(Err(e)) => Some(Err(e)),
            Step::Done(Ok(_)) => Some(Err("The time server did not answer.")),
        }
    }

    /// Send the TCP SYN to `ip`.
    fn connect(&mut self, f: &mut Fetch, ip: Ip) {
        f.ip = ip;
        self.seq = self.seq.wrapping_mul(1_103_515_245).wrapping_add(12345);
        f.iss = self.seq;
        self.send_tcp(ip, f.sport, f.port, f.iss, 0, SYN, &[]);
        f.phase = Phase::Connecting;
        f.tries = 1;
        f.idle = 0;
        f.idle_since = self.nic.millis();
    }

    /// The UDP datagram in the frame of `len` bytes, if it is for `port`:
    /// (payload start, payload length).
    fn udp_for(&self, len: usize, port: u16) -> Option<(usize, usize)> {
        let (proto, _, at, plen) = self.ip_payload(len)?;
        let u = &self.frame[at..at + plen];
        (proto == 17 && plen >= 8 && be16(&u[2..]) == port).then_some((at + 8, plen - 8))
    }

    /// Send `data` in segments of up to 1400 bytes.
    fn send_data(&mut self, f: &mut Fetch, data: &[u8]) {
        let mut at = 0;
        while at < data.len() {
            let take = (data.len() - at).min(1400);
            let mut copy = [0u8; 1400];
            copy[..take].copy_from_slice(&data[at..at + take]);
            self.send_tcp(f.ip, f.sport, f.port, f.snd_nxt, f.rcv_nxt, PSH | ACK, &copy[..take]);
            f.snd_nxt = f.snd_nxt.wrapping_add(take as u32);
            at += take;
        }
    }

    /// Advance `f` by at most `budget` receive attempts, keeping the reply
    /// in `out` (the same buffer every call). Pending means "call again".
    pub fn step(&mut self, f: &mut Fetch, out: &mut [u8], budget: u32) -> Step {
        diag_stack("step");
        for _ in 0..budget {
            match f.phase {
                Phase::Finished => return Step::Done(Err("This fetch is already over.")),
                Phase::Dhcp(kind) => {
                    let Some(len) = self.poll() else {
                        self.nic.pause();
                        f.idle += 1;
                        if self.expired(f.idle_since, 2000, f.idle, PATIENCE) {
                            if f.tries >= 3 {
                                // No (full) answer: QEMU's usual layout.
                                self.apply_lease(None);
                                if let Err(e) = self.after_config(f) {
                                    return self.finish(f, out, Err(e));
                                }
                            } else {
                                f.tries += 1;
                                self.dhcp_send(f, kind);
                            }
                        }
                        continue;
                    };
                    let Some((at, n)) = self.udp_for(len, 68) else { continue };
                    let reply = dhcp_reply(&self.frame[at..at + n], self.xid(), if kind == 1 { 2 } else { 5 });
                    match (kind, reply) {
                        (1, Some((ip, server, ..))) => {
                            f.offer = (ip, server);
                            self.dhcp_send(f, 3);
                        }
                        (_, Some(lease)) => {
                            self.apply_lease(Some(lease));
                            if let Err(e) = self.after_config(f) {
                                return self.finish(f, out, Err(e));
                            }
                        }
                        _ => {}
                    }
                }
                Phase::Dns => {
                    let Some(len) = self.poll() else {
                        self.nic.pause();
                        f.idle += 1;
                        if self.expired(f.idle_since, 2000, f.idle, PATIENCE) {
                            if f.tries >= 3 {
                                return self.finish(f, out, Err("The name could not be found (DNS)."));
                            }
                            f.tries += 1;
                            if let Err(e) = self.dns_send(f) {
                                return self.finish(f, out, Err(e));
                            }
                        }
                        continue;
                    };
                    let Some((at, n)) = self.udp_for(len, f.dns_port) else { continue };
                    let reply = &self.frame[at..at + n];
                    let ours = n >= 4 && be16(reply) == f.dns_id;
                    match dns_answer(reply, f.dns_id) {
                        Some(ip) if f.ntp => self.ntp_send(f, ip),
                        Some(ip) => self.connect(f, ip),
                        None if ours => return self.finish(f, out, Err("The name could not be found (DNS).")),
                        None => {}
                    }
                }
                Phase::Ntp => {
                    let Some(len) = self.poll() else {
                        self.nic.pause();
                        f.idle += 1;
                        if self.expired(f.idle_since, 2000, f.idle, PATIENCE) {
                            if f.tries >= 3 {
                                return self.finish(f, out, Err("The time server did not answer."));
                            }
                            f.tries += 1;
                            let ip = f.ip;
                            self.ntp_send(f, ip);
                        }
                        continue;
                    };
                    let Some((at, n)) = self.udp_for(len, f.sport) else { continue };
                    if let Some(unix) = sntp_parse(&self.frame[at..at + n]) {
                        f.now = unix;
                        f.phase = Phase::Finished;
                        return Step::Done(Err(NTP_DONE));
                    }
                }
                Phase::Connecting => {
                    let Some(len) = self.poll() else {
                        self.nic.pause();
                        f.idle += 1;
                        if self.expired(f.idle_since, 3000, f.idle, PATIENCE) {
                            if f.tries >= 4 {
                                return self.finish(f, out, Err("The server did not answer (connection timed out)."));
                            }
                            f.tries += 1;
                            f.idle = 0;
                        f.idle_since = self.nic.millis();
                            self.send_tcp(f.ip, f.sport, f.port, f.iss, 0, SYN, &[]);
                        }
                        continue;
                    };
                    let Some(s) = self.segment(len, f.ip, f.port, f.sport) else {
                        continue;
                    };
                    if s.flags & RST != 0 {
                        return self.finish(f, out, Err("The server refused the connection."));
                    }
                    if s.flags & (SYN | ACK) == SYN | ACK && s.ack == f.iss.wrapping_add(1) {
                        f.rcv_nxt = s.seq.wrapping_add(1);
                        f.snd_nxt = f.iss.wrapping_add(1);
                        f.acked = f.snd_nxt;
                        self.send_tcp(f.ip, f.sport, f.port, f.snd_nxt, f.rcv_nxt, ACK, &[]);
                        let first = f.first;
                        self.send_data(f, &first[..f.first_len]);
                        f.request_end = f.snd_nxt;
                        f.idle = 0;
                        f.idle_since = self.nic.millis();
                        f.phase = Phase::Talking;
                    }
                }
                Phase::Talking => {
                    let Some(len) = self.poll() else {
                        self.nic.pause();
                        f.idle += 1;
                        if self.expired(f.idle_since, 20_000, f.idle, PATIENCE * 2) {
                            if f.acked != f.request_end && f.retries < 3 {
                                // Nothing acknowledged: send the first message again.
                                f.retries += 1;
                                f.idle = 0;
                        f.idle_since = self.nic.millis();
                                let take = f.first_len.min(1400);
                                let mut copy = [0u8; 1400];
                                copy[..take].copy_from_slice(&f.first[..take]);
                                self.send_tcp(f.ip, f.sport, f.port, f.iss.wrapping_add(1), f.rcv_nxt, PSH | ACK, &copy[..take]);
                                continue;
                            }
                            return self.finish(f, out, Ok(()));
                        }
                        continue;
                    };
                    let Some(s) = self.segment(len, f.ip, f.port, f.sport) else {
                        continue;
                    };
                    f.idle = 0;
                        f.idle_since = self.nic.millis();
                    if s.flags & RST != 0 {
                        f.closed = true;
                        if f.wire == 0 {
                            return self.finish(f, out, Err("The server reset the connection."));
                        }
                        return self.finish(f, out, Ok(()));
                    }
                    if s.flags & ACK != 0 && s.ack.wrapping_sub(f.acked) as i32 > 0 {
                        f.acked = s.ack;
                    }
                    if s.data_len > 0 {
                        let mut reply = [0u8; 4096];
                        let mut answer = Heard::default();
                        if s.seq == f.rcv_nxt {
                            let mut data = [0u8; MTU_FRAME];
                            data[..s.data_len].copy_from_slice(&self.frame[s.data_at..s.data_at + s.data_len]);
                            f.wire += s.data_len;
                            f.rcv_nxt = f.rcv_nxt.wrapping_add(s.data_len as u32);
                            answer = match hear(f, out, &data[..s.data_len], &mut reply) {
                                Ok(a) => a,
                                Err(e) => {
                                    self.send_tcp(f.ip, f.sport, f.port, f.snd_nxt, f.rcv_nxt, RST | ACK, &[]);
                                    f.closed = true;
                                    return self.finish(f, out, Err(e));
                                }
                            };
                        }
                        // In order or not, say what we expect next.
                        self.send_tcp(f.ip, f.sport, f.port, f.snd_nxt, f.rcv_nxt, ACK, &[]);
                        self.send_data(f, &reply[..answer.reply]);
                        if answer.done {
                            return self.finish(f, out, Ok(()));
                        }
                    }
                    if s.flags & FIN != 0 && s.seq.wrapping_add(s.data_len as u32) == f.rcv_nxt {
                        f.rcv_nxt = f.rcv_nxt.wrapping_add(1);
                        self.send_tcp(f.ip, f.sport, f.port, f.snd_nxt, f.rcv_nxt, FIN | ACK, &[]);
                        f.closed = true;
                        return self.finish(f, out, Ok(()));
                    }
                }
            }
        }
        Step::Pending
    }

    /// End the conversation and parse what arrived.
    fn finish(&mut self, f: &mut Fetch, out: &mut [u8], end: Result<(), &'static str>) -> Step {
        self.abandon(f);
        let result = end.and_then(|()| {
            if f.wire == 0 {
                return Err("The server sent nothing back.");
            }
            if f.secure && !f.asked {
                return Err("The secure connection was not completed.");
            }
            if f.got == 0 {
                return Err("The server sent nothing back over the secure connection.");
            }
            parse_response(out, f.got).ok_or("The server's reply was not HTTP.")
        });
        Step::Done(result)
    }

    /// Stop `f`, telling the server if the connection is still open.
    pub fn abandon(&mut self, f: &mut Fetch) {
        if f.phase == Phase::Talking && !f.closed {
            self.send_tcp(f.ip, f.sport, f.port, f.snd_nxt, f.rcv_nxt, RST | ACK, &[]);
        }
        f.closed = true;
        f.phase = Phase::Finished;
    }

    /// Ask `host` for the time over SNTP (UDP 123): UNIX seconds.
    pub fn sntp(&mut self, host: &[u8]) -> Result<i64, &'static str> {
        self.configure();
        let ip = self.lookup(host)?;
        let request = sntp_request();
        let port = self.next_port();
        let mut got = None;
        self.udp_exchange(ip, port, 123, &request, &mut |reply| {
            got = sntp_parse(reply);
            got.is_some()
        });
        got.ok_or("The time server did not answer.")
    }

    /// GET `url` over HTTP/1.0 (or HTTPS) into `out`, waiting until it is
    /// done; the body ends up at the front.
    pub fn get(&mut self, url: &[u8], out: &mut [u8]) -> Result<Response, &'static str> {
        let mut f = self.begin(url)?;
        // TEMPORARY (OD-4): report each phase change and a heartbeat.
        let started = self.nic.millis();
        let mut phase = f.phase;
        let mut steps = 0u64;
        let mut beat = started;
        diag(format_args!("get begin phase={:?} configured={} ms={:?}", f.phase, self.configured, started));
        loop {
            let step = self.step(&mut f, out, STEP_BUDGET);
            steps += 1;
            let now = self.nic.millis();
            if f.phase != phase {
                diag(format_args!(
                    "get phase {:?} -> {:?} steps={} tries={} idle={} wire={} ms={:?}",
                    phase, f.phase, steps, f.tries, f.idle, f.wire, now
                ));
                phase = f.phase;
            }
            let due = match (beat, now) {
                (Some(a), Some(b)) => b.saturating_sub(a) >= 5000,
                _ => steps % 256 == 0,
            };
            if due {
                beat = now;
                diag(format_args!(
                    "get alive phase={:?} steps={} tries={} idle={} wire={} ms={:?}",
                    f.phase, steps, f.tries, f.idle, f.wire, now
                ));
            }
            if let Step::Done(result) = step {
                diag(format_args!(
                    "get done ok={} err={:?} steps={} wire={} ms={:?} (began {:?})",
                    result.is_ok(),
                    result.as_ref().err(),
                    steps,
                    f.wire,
                    now,
                    started
                ));
                return result;
            }
        }
    }
}

/// TEMPORARY (OD-4): the lowest address of the kernel stack the caller of
/// `get` runs on (0 when not known), set by the NET_GET system call.
pub static DIAG_STACK_BASE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// TEMPORARY (OD-4): report the stack pointer inside `what` against the
/// stack's lowest address, and stop the machine if it is below it.
#[cfg(target_os = "none")]
fn diag_stack(what: &str) {
    use core::sync::atomic::Ordering;
    let base = DIAG_STACK_BASE.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let rsp: u64;
    // SAFETY: reads a register.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    if rsp < base {
        diag(format_args!("STACK OVERFLOW in {what}: rsp={rsp:#x} is {} bytes BELOW the kernel stack base {base:#x}; halting", base - rsp));
        loop {
            // SAFETY: stops this CPU; interrupts are off in the kernel.
            unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
        }
    }
    DIAG_STACK_BASE.store(0, Ordering::Relaxed);
    diag(format_args!("stack ok in {what}: rsp={rsp:#x}, {} bytes above the kernel stack base {base:#x}", rsp - base));
}

#[cfg(not(target_os = "none"))]
fn diag_stack(_what: &str) {}

/// TEMPORARY (OD-4): one line on COM1 for the Wander diagnosis.
#[cfg(target_os = "none")]
fn diag(args: core::fmt::Arguments<'_>) {
    use core::fmt::Write as _;
    // SAFETY: COM1 writes are polled port I/O at CPL0.
    let mut com1 = unsafe { crate::serial::Com1::steal() };
    let _ = write!(com1, "\r\nDIAG net {args}\r\n");
}

#[cfg(not(target_os = "none"))]
fn diag(_args: core::fmt::Arguments<'_>) {}

/// How `step` reports a finished time sync (its seconds are in `now`);
/// `time_step` turns it into the result.
const NTP_DONE: &str = "time sync done";

/// Receive attempts one `step` makes before handing the CPU back.
pub const STEP_BUDGET: u32 = 4000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// Waiting for a DHCP offer (1) or ack (3).
    Dhcp(u8),
    /// Waiting for the DNS answer.
    Dns,
    /// A time sync: waiting for the SNTP reply.
    Ntp,
    Connecting,
    Talking,
    Finished,
}

/// One HTTP(S) fetch in progress. It holds the TCP sequence state and the
/// request; the reply buffer is passed to each `step`.
pub struct Fetch {
    phase: Phase,
    ip: Ip,
    port: u16,
    sport: u16,
    iss: u32,
    snd_nxt: u32,
    rcv_nxt: u32,
    acked: u32,
    request_end: u32,
    /// What opens the conversation: the request, or the TLS ClientHello.
    first: [u8; 1024],
    first_len: usize,
    request: [u8; 1024],
    request_len: usize,
    secure: bool,
    /// HTTPS: the request has been sent inside TLS.
    asked: bool,
    now: i64,
    /// Bytes of reply kept in `out`.
    got: usize,
    /// Bytes heard from the server.
    wire: usize,
    idle: u32,
    /// When the line last went quiet (real clock), if there is one.
    idle_since: Option<u64>,
    tries: u32,
    retries: u32,
    closed: bool,
    /// The host to look up, and the DHCP offer (ip, server) to request.
    host: [u8; 256],
    host_len: usize,
    offer: (Ip, Ip),
    dns_id: u16,
    dns_port: u16,
    /// A time sync (SNTP to `host`) rather than a page.
    ntp: bool,
}

impl Fetch {
    /// Bytes received so far.
    pub fn received(&self) -> usize {
        self.wire
    }

    pub fn connected(&self) -> bool {
        matches!(self.phase, Phase::Talking | Phase::Finished)
    }
}

pub enum Step {
    Pending,
    Done(Result<Response, &'static str>),
}

/// Hand one in-order chunk to plain HTTP collection or the TLS client.
fn hear(f: &mut Fetch, out: &mut [u8], data: &[u8], reply: &mut [u8]) -> Result<Heard, &'static str> {
    if f.secure {
        let mut talker = Secure {
            client: tls_client(),
            verifier: x509::WebVerifier { now: f.now },
            request: &f.request[..f.request_len],
            out,
            got: f.got,
            asked: f.asked,
        };
        let heard = talker.heard(data, reply)?;
        let (got, asked) = (talker.got, talker.asked);
        f.got = got;
        f.asked = asked;
        Ok(heard)
    } else {
        let mut collect = Collect { out, got: f.got };
        let heard = collect.heard(data, reply)?;
        f.got = collect.got;
        Ok(heard)
    }
}

/// What a `Talker` wants after hearing a chunk: bytes to send back (at
/// the front of the reply buffer) and whether the conversation is over.
#[derive(Default)]
pub struct Heard {
    pub reply: usize,
    pub done: bool,
}

pub trait Talker {
    fn heard(&mut self, data: &[u8], reply: &mut [u8]) -> Result<Heard, &'static str>;
}

/// Plain HTTP: keep everything the server says.
struct Collect<'a> {
    out: &'a mut [u8],
    got: usize,
}

impl Talker for Collect<'_> {
    fn heard(&mut self, data: &[u8], _reply: &mut [u8]) -> Result<Heard, &'static str> {
        let take = data.len().min(self.out.len() - self.got);
        self.out[self.got..self.got + take].copy_from_slice(&data[..take]);
        self.got += take;
        Ok(Heard { reply: 0, done: self.got == self.out.len() })
    }
}

/// HTTPS: feed the TLS client, answer its handshake, send the request
/// once the handshake (and certificate check) is complete, and keep the
/// decrypted reply.
struct Secure<'a> {
    client: &'a mut tls::Client,
    verifier: x509::WebVerifier,
    request: &'a [u8],
    out: &'a mut [u8],
    got: usize,
    asked: bool,
}

impl Talker for Secure<'_> {
    fn heard(&mut self, data: &[u8], reply: &mut [u8]) -> Result<Heard, &'static str> {
        let p = self.client.feed(data, &mut self.verifier, reply, &mut self.out[self.got..])?;
        self.got += p.data;
        let mut send = p.send;
        if self.client.state == tls::State::Connected && !self.asked {
            send += self.client.seal(self.request, &mut reply[send..])?;
            self.asked = true;
        }
        let done = self.client.state == tls::State::Closed || self.got == self.out.len();
        Ok(Heard { reply: send, done })
    }
}

/// One TLS client, reused for every HTTPS fetch (it is about 75 KiB).
static mut TLS_CLIENT: tls::Client = tls::Client::EMPTY;

fn tls_client() -> &'static mut tls::Client {
    // SAFETY: fetches run one at a time on the desktop's single thread.
    unsafe { &mut *core::ptr::addr_of_mut!(TLS_CLIENT) }
}

/// UNIX seconds from the CMOS clock, for certificate validity.
#[cfg(target_os = "none")]
fn clock() -> Option<i64> {
    crate::rtc::unix_now()
}

#[cfg(not(target_os = "none"))]
fn clock() -> Option<i64> {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

/// Fetch `url` with the machine's network card. On the host there is none.
#[cfg(not(target_os = "none"))]
pub fn get(_url: &[u8], _out: &mut [u8]) -> Result<Response, &'static str> {
    Err("This build has no network card.")
}

#[cfg(target_os = "none")]
pub fn get(url: &[u8], out: &mut [u8]) -> Result<Response, &'static str> {
    e1000::with_stack(|stack| stack.get(url, out)).unwrap_or(Err("No supported network card was found (Wander needs an Intel e1000)."))
}

/// The one page fetch the desktop runs in the background.
#[cfg(target_os = "none")]
static mut FETCH: Option<Fetch> = None;

#[cfg(target_os = "none")]
fn fetch_slot() -> &'static mut Option<Fetch> {
    // SAFETY: the desktop calls these from its one thread, never re-entrantly.
    unsafe { &mut *core::ptr::addr_of_mut!(FETCH) }
}

/// Start the background fetch of `url` (dropping any earlier one).
#[cfg(target_os = "none")]
pub fn begin(url: &[u8]) -> Result<(), &'static str> {
    abandon();
    let f = e1000::with_stack(|stack| stack.begin(url))
        .unwrap_or(Err("No supported network card was found (Wander needs an Intel e1000)."))?;
    *fetch_slot() = Some(f);
    Ok(())
}

/// Advance the background fetch; `out` must be the same buffer each time.
#[cfg(target_os = "none")]
pub fn step(out: &mut [u8], budget: u32) -> Step {
    let Some(f) = fetch_slot().as_mut() else {
        return Step::Done(Err("Nothing is being fetched."));
    };
    let result = e1000::with_stack(|stack| stack.step(f, out, budget)).unwrap_or(Step::Done(Err("The network card is busy.")));
    if matches!(result, Step::Done(_)) {
        *fetch_slot() = None;
    }
    result
}

/// (bytes received, connected) for the background fetch.
#[cfg(target_os = "none")]
pub fn progress() -> (usize, bool) {
    fetch_slot().as_ref().map_or((0, false), |f| (f.received(), f.connected()))
}

/// The one time sync the desktop runs in the background.
#[cfg(target_os = "none")]
static mut TIME_SYNC: Option<Fetch> = None;

#[cfg(target_os = "none")]
fn time_slot() -> &'static mut Option<Fetch> {
    // SAFETY: as `fetch_slot`.
    unsafe { &mut *core::ptr::addr_of_mut!(TIME_SYNC) }
}

/// Start a background time sync with TIME_SERVER (unless one runs).
#[cfg(target_os = "none")]
pub fn time_begin() -> Result<(), &'static str> {
    if time_slot().is_some() {
        return Ok(());
    }
    let f = e1000::with_stack(|stack| stack.begin_time(TIME_SERVER)).unwrap_or(Err("No supported network card was found."))?;
    *time_slot() = Some(f);
    Ok(())
}

/// Advance the background time sync: None while it runs (or waits for a
/// page fetch to finish, so the two never take each other's frames).
#[cfg(target_os = "none")]
pub fn time_step(budget: u32) -> Option<Result<i64, &'static str>> {
    if fetch_slot().is_some() {
        return None;
    }
    let f = time_slot().as_mut()?;
    let result = e1000::with_stack(|stack| stack.time_step(f, budget)).unwrap_or(Some(Err("The network card is busy.")));
    if result.is_some() {
        *time_slot() = None;
    }
    result
}

#[cfg(target_os = "none")]
pub fn time_busy() -> bool {
    time_slot().is_some()
}

#[cfg(not(target_os = "none"))]
pub fn time_begin() -> Result<(), &'static str> {
    Err("This build has no network card.")
}

#[cfg(not(target_os = "none"))]
pub fn time_step(_budget: u32) -> Option<Result<i64, &'static str>> {
    None
}

#[cfg(not(target_os = "none"))]
pub fn time_busy() -> bool {
    false
}

/// Stop the background fetch, if any.
#[cfg(target_os = "none")]
pub fn abandon() {
    if let Some(mut f) = fetch_slot().take() {
        e1000::with_stack(|stack| stack.abandon(&mut f));
    }
}

#[cfg(not(target_os = "none"))]
pub fn begin(_url: &[u8]) -> Result<(), &'static str> {
    Err("This build has no network card.")
}

#[cfg(not(target_os = "none"))]
pub fn step(_out: &mut [u8], _budget: u32) -> Step {
    Step::Done(Err("This build has no network card."))
}

#[cfg(not(target_os = "none"))]
pub fn progress() -> (usize, bool) {
    (0, false)
}

#[cfg(not(target_os = "none"))]
pub fn abandon() {}

/// Internet time from TIME_SERVER, in UNIX seconds. Waits for DHCP (first
/// time), DNS and the reply: a few seconds at worst.
#[cfg(target_os = "none")]
pub fn sync_time() -> Result<i64, &'static str> {
    e1000::with_stack(|stack| stack.sntp(TIME_SERVER)).unwrap_or(Err("No supported network card was found."))
}

#[cfg(not(target_os = "none"))]
pub fn sync_time() -> Result<i64, &'static str> {
    Err("This build has no network card.")
}

/// The card's counters, if there is a card: see `Stack::stats`.
#[cfg(target_os = "none")]
pub fn stats() -> Option<(u32, u32, bool, [u8; 4], [u8; 4])> {
    e1000::with_stack(|stack| stack.stats())
}

#[cfg(not(target_os = "none"))]
pub fn stats() -> Option<(u32, u32, bool, [u8; 4], [u8; 4])> {
    None
}

/// The card's registers, for diagnostics: see `e1000::registers`.
#[cfg(target_os = "none")]
pub fn registers() -> Option<[u32; 8]> {
    e1000::registers()
}

#[cfg(not(target_os = "none"))]
pub fn registers() -> Option<[u32; 8]> {
    None
}

/// The address the stack is using, once configured: (ip, gateway, dns).
#[cfg(target_os = "none")]
pub fn address() -> Option<(Ip, Ip, Ip)> {
    e1000::with_stack(|stack| stack.address())
}

#[cfg(not(target_os = "none"))]
pub fn address() -> Option<(Ip, Ip, Ip)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_match_rfc_1071() {
        let header = [0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x40, 0x00, 0x40, 0x11, 0, 0, 0xc0, 0xa8, 0x00, 0x01, 0xc0, 0xa8, 0x00, 0xc7];
        assert_eq!(checksum(&header, 0), 0xb861);
    }

    #[test]
    fn urls_split_into_host_port_and_path() {
        let u = parse_url(b"http://example.com").unwrap();
        assert_eq!((u.host, u.port, u.path), (&b"example.com"[..], 80, &b"/"[..]));
        let u = parse_url(b"HTTP://10.0.2.2:8080/a/b?c=1#frag").unwrap();
        assert_eq!((u.host, u.port, u.path), (&b"10.0.2.2"[..], 8080, &b"/a/b?c=1"[..]));
        let s = parse_url(b"HTTPS://en.wikipedia.org/wiki/Rust").unwrap();
        assert_eq!((s.host, s.port, s.path, s.secure), (&b"en.wikipedia.org"[..], 443, &b"/wiki/Rust"[..], true));
        assert!(!parse_url(b"http://example.com").unwrap().secure);
        assert!(parse_url(b"ftp://example.com").is_none());
        assert_eq!(dotted(b"10.0.2.15"), Some([10, 0, 2, 15]));
        assert_eq!(dotted(b"example.com"), None);
    }

    #[test]
    fn dhcp_messages_and_replies() {
        let mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
        let mut msg = [0u8; 300];
        let n = dhcp_message(&mut msg, 0x534c_3456, 3, mac, Some(([10, 0, 2, 15], [10, 0, 2, 2])));
        assert_eq!(&msg[240..243], &[53, 1, 3]);
        assert_eq!(&msg[243..249], &[50, 4, 10, 0, 2, 15]);
        assert_eq!(msg[n - 1], 255);
        // The server's answer: the same message turned into an ack.
        let mut reply = msg;
        reply[0] = 2;
        reply[16..20].copy_from_slice(&[10, 0, 2, 15]);
        reply[242] = 5;
        let opts = [1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 2, 2, 6, 4, 10, 0, 2, 3, 255];
        reply[243..243 + opts.len()].copy_from_slice(&opts);
        let lease = dhcp_reply(&reply, 0x534c_3456, 5).unwrap();
        assert_eq!(lease.0, [10, 0, 2, 15]);
        assert_eq!(lease.2, [255, 255, 255, 0]);
        assert_eq!(lease.3, [10, 0, 2, 2]);
        assert_eq!(lease.4, [10, 0, 2, 3]);
        assert!(dhcp_reply(&reply, 0x534c_3456, 2).is_none(), "an ack is not an offer");
        assert!(dhcp_reply(&reply, 1, 5).is_none(), "another transaction");
    }

    #[test]
    fn dns_queries_and_answers_round_trip() {
        let mut q = [0u8; 64];
        let n = dns_query(b"frogfind.com", 0x1234, &mut q).unwrap();
        assert_eq!(&q[12..n], b"\x08frogfind\x03com\x00\x00\x01\x00\x01");
        // A response: header, the question, a CNAME then an A answer.
        let mut r = std::vec::Vec::new();
        r.extend_from_slice(&[0x12, 0x34, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0]);
        r.extend_from_slice(&q[12..n]);
        r.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xc0, 12]);
        r.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 93, 184, 216, 34]);
        assert_eq!(dns_answer(&r, 0x1234), Some([93, 184, 216, 34]));
        assert_eq!(dns_answer(&r, 0x9999), None);
    }

    #[test]
    fn http_responses_parse_plain_chunked_and_redirects() {
        let mut buf = [0u8; 256];
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nHello\r\n7\r\n, world\r\n0\r\n\r\n";
        buf[..raw.len()].copy_from_slice(raw);
        let r = parse_response(&mut buf, raw.len()).unwrap();
        assert_eq!((r.status, &buf[..r.body_len]), (200, &b"Hello, world"[..]));
        let raw = b"HTTP/1.0 301 Moved\r\nLocation: http://example.org/\r\n\r\nbye";
        buf[..raw.len()].copy_from_slice(raw);
        let r = parse_response(&mut buf, raw.len()).unwrap();
        assert_eq!(r.status, 301);
        assert_eq!(&r.location[..r.location_len], b"http://example.org/");
        assert_eq!(&buf[..r.body_len], b"bye");
        assert!(parse_response(&mut buf, 3).is_none());
    }

    /// A fake network: a scripted peer that answers ARP, DNS and one HTTP
    /// exchange the way QEMU's user network would.
    struct Fake {
        queue: std::collections::VecDeque<std::vec::Vec<u8>>,
        mac: [u8; 6],
        server_seq: u32,
        sent_body: bool,
    }

    const PEER: [u8; 6] = [0x52, 0x55, 10, 0, 2, 2];

    fn frame(dst: [u8; 6], ip_src: Ip, ip_dst: Ip, proto: u8, payload: &[u8]) -> std::vec::Vec<u8> {
        let mut f = std::vec::Vec::new();
        f.extend_from_slice(&dst);
        f.extend_from_slice(&PEER);
        f.extend_from_slice(&[8, 0]);
        let total = (20 + payload.len()) as u16;
        let mut ip = [0x45, 0, 0, 0, 0, 0, 0, 0, 64, proto, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        ip[2..4].copy_from_slice(&total.to_be_bytes());
        ip[12..16].copy_from_slice(&ip_src);
        ip[16..20].copy_from_slice(&ip_dst);
        let c = checksum(&ip, 0);
        ip[10..12].copy_from_slice(&c.to_be_bytes());
        f.extend_from_slice(&ip);
        f.extend_from_slice(payload);
        f
    }

    impl Nic for Fake {
        fn mac(&self) -> [u8; 6] {
            self.mac
        }
        fn pause(&mut self) {}
        fn recv(&mut self, buf: &mut [u8]) -> Option<usize> {
            let f = self.queue.pop_front()?;
            buf[..f.len()].copy_from_slice(&f);
            Some(f.len())
        }
        fn send(&mut self, f: &[u8]) -> bool {
            let me: Ip = [10, 0, 2, 15];
            if be16(&f[12..]) == 0x0806 {
                // Answer every ARP request as the gateway.
                let mut r = std::vec::Vec::from(&f[..42]);
                r[..6].copy_from_slice(&self.mac);
                r[6..12].copy_from_slice(&PEER);
                r[21] = 2;
                r[22..28].copy_from_slice(&PEER);
                r[28..32].copy_from_slice(&f[38..42]);
                r[32..38].copy_from_slice(&self.mac);
                r[38..42].copy_from_slice(&f[28..32]);
                self.queue.push_back(r);
                return true;
            }
            let ip = &f[14..];
            let dst: Ip = ip[16..20].try_into().unwrap();
            let body = &ip[20..be16(&ip[2..]) as usize];
            match ip[9] {
                17 if be16(&body[2..]) == 53 => {
                    let q = &body[8..];
                    let mut r = std::vec::Vec::from(q);
                    r[2] = 0x81;
                    r[3] = 0x80;
                    r[7] = 1;
                    r.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 93, 184, 216, 34]);
                    let mut u = std::vec::Vec::new();
                    u.extend_from_slice(&53u16.to_be_bytes());
                    u.extend_from_slice(&body[..2]);
                    u.extend_from_slice(&((8 + r.len()) as u16).to_be_bytes());
                    u.extend_from_slice(&[0, 0]);
                    u.extend_from_slice(&r);
                    self.queue.push_back(frame(self.mac, dst, me, 17, &u));
                }
                17 => {} // DHCP goes unanswered: the stack falls back to defaults.
                6 => {
                    let flags = body[13];
                    let seq = be32(&body[4..]);
                    let off = (body[12] >> 4) as usize * 4;
                    let data = &body[off..];
                    let mut reply = |flags: u8, seq: u32, ack: u32, data: &[u8]| {
                        let mut t = std::vec::Vec::new();
                        t.extend_from_slice(&80u16.to_be_bytes());
                        t.extend_from_slice(&body[..2]);
                        t.extend_from_slice(&seq.to_be_bytes());
                        t.extend_from_slice(&ack.to_be_bytes());
                        t.extend_from_slice(&[0x50, flags, 0x20, 0, 0, 0, 0, 0]);
                        t.extend_from_slice(data);
                        self.queue.push_back(frame(self.mac, dst, me, 6, &t));
                    };
                    if flags & SYN != 0 {
                        reply(SYN | ACK, 5000, seq.wrapping_add(1), &[]);
                        self.server_seq = 5001;
                    } else if !data.is_empty() && !self.sent_body {
                        assert!(data.starts_with(b"GET /index.html HTTP/1.0\r\nHost: example.com\r\n"));
                        let ack = seq.wrapping_add(data.len() as u32);
                        let page = b"HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n<h1>It works</h1>";
                        reply(ACK, self.server_seq, ack, &page[..40]);
                        reply(ACK | FIN, self.server_seq + 40, ack, &page[40..]);
                        self.sent_body = true;
                    }
                }
                _ => {}
            }
            true
        }
    }

    #[test]
    fn a_page_downloads_over_the_fake_network() {
        let fake = Fake {
            queue: Default::default(),
            mac: [0x52, 0x54, 0, 0x12, 0x34, 0x56],
            server_seq: 0,
            sent_body: false,
        };
        let mut stack = std::boxed::Box::new(Stack::new(fake));
        let mut out = [0u8; 4096];
        let r = stack.get(b"http://example.com/index.html", &mut out).unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(&out[..r.body_len], b"<h1>It works</h1>");
        assert_eq!(stack.address(), ([10, 0, 2, 15], [10, 0, 2, 2], [10, 0, 2, 3]));
    }

    #[test]
    fn sntp_requests_and_replies() {
        let q = sntp_request();
        assert_eq!((q.len(), q[0]), (48, 0x23), "version 4, client");
        // A server reply (leap 0, version 4, mode 4, stratum 2) whose
        // transmit time is 2026-12-01 10:30:00 UTC.
        let unix = 1_796_121_000i64;
        let mut reply = [0u8; 48];
        reply[0] = 0x24;
        reply[1] = 2;
        reply[40..44].copy_from_slice(&((unix + NTP_UNIX_OFFSET) as u32).to_be_bytes());
        assert_eq!(sntp_parse(&reply), Some(unix));
        let mut kiss = reply;
        kiss[1] = 0;
        assert_eq!(sntp_parse(&kiss), None, "kiss of death");
        let mut client = reply;
        client[0] = 0x23;
        assert_eq!(sntp_parse(&client), None, "not a server reply");
        let mut unsynced = reply;
        unsynced[0] = 0xe4;
        assert_eq!(sntp_parse(&unsynced), None, "leap 3: unsynchronised");
        let mut empty = reply;
        empty[40..44].fill(0);
        assert_eq!(sntp_parse(&empty), None);
        assert_eq!(sntp_parse(&reply[..47]), None);
    }

    #[test]
    fn a_fetch_advances_a_slice_at_a_time() {
        let fake = Fake {
            queue: Default::default(),
            mac: [0x52, 0x54, 0, 0x12, 0x34, 0x56],
            server_seq: 0,
            sent_body: false,
        };
        let mut stack = std::boxed::Box::new(Stack::new(fake));
        // The fake answers DNS and TCP but not DHCP: start with QEMU's
        // usual layout, as a DHCP timeout would leave it.
        stack.apply_lease(None);
        let mut out = [0u8; 4096];
        let mut f = stack.begin(b"http://example.com/index.html").unwrap();
        assert!(!f.connected(), "only the DNS query has gone out");
        let mut slices = 0;
        let response = loop {
            slices += 1;
            assert!(slices < 50, "the fetch never finished");
            match stack.step(&mut f, &mut out, 1) {
                Step::Pending => {}
                Step::Done(r) => break r.unwrap(),
            }
        };
        // SYN-ACK, two data segments and the FIN each took their own slice:
        // the caller got control back in between.
        assert!(slices >= 3, "{slices} slices");
        assert!(f.connected() && f.received() > 0);
        assert_eq!(response.status, 200);
        assert_eq!(&out[..response.body_len], b"<h1>It works</h1>");
        assert!(matches!(stack.step(&mut f, &mut out, 1), Step::Done(Err(_))), "a finished fetch stays finished");
    }
}
