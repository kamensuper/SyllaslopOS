//! A deliberately tiny JavaScript: enough for pages that compute a little
//! and `document.write` the result.
//!
//! Values are integers, strings, booleans and `undefined`. Statements:
//! `var`/`let`/`const`, assignment (`=`, `+=`, `-=`, `++`, `--`), `if`/
//! `else`, `while`, `for (;;)`, blocks and expression statements.
//! Operators: `+ - * / %`, comparisons, `== === != !==`, `&& || !`.
//! Built-ins: `document.write`/`writeln`, `document.title`, `alert`,
//! `console.log`, `navigator.userAgent`, `Math.max/min/abs`, `String`,
//! `parseInt`, and `.length` on strings. No functions, objects or DOM
//! queries; anything else stops the script with a message in the status
//! line. Every script gets a step budget, so loops cannot hang the desktop.

const HEAP: usize = 16 * 1024;
const VARS: usize = 64;
const STEPS: u32 = 200_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Val {
    Undef,
    Num(i64),
    Bool(bool),
    Str(u32, u32),
}

pub struct Js {
    names: [[u8; 24]; VARS],
    name_len: [u8; VARS],
    vals: [Val; VARS],
    nvars: usize,
    heap: [u8; HEAP],
    heap_len: usize,
    pub title: [u8; 80],
    pub title_len: usize,
    /// The last alert, console line or error, for the status bar.
    pub status: [u8; 120],
    pub status_len: usize,
}

impl Js {
    pub fn reset(&mut self) {
        self.nvars = 0;
        self.heap_len = 0;
        self.title_len = 0;
        self.status_len = 0;
    }

    pub fn status(&self) -> &[u8] {
        &self.status[..self.status_len]
    }

    fn set_status(&mut self, parts: &[&[u8]]) {
        let mut n = 0;
        for p in parts {
            for &b in p.iter() {
                if n < self.status.len() {
                    self.status[n] = if (32..=126).contains(&b) { b } else { b' ' };
                    n += 1;
                }
            }
        }
        self.status_len = n;
    }

    /// Run `code`, writing what it `document.write`s into `out`. Returns
    /// the number of bytes written.
    pub fn run(&mut self, code: &[u8], out: &mut [u8]) -> usize {
        let mut m = Machine {
            js: self,
            s: code,
            i: 0,
            out,
            out_len: 0,
            steps: 0,
            error: None,
        };
        while m.error.is_none() {
            m.ws();
            if m.i >= m.s.len() {
                break;
            }
            m.statement(true);
        }
        let n = m.out_len;
        if let Some(message) = m.error {
            let at = m.i;
            let mut pos = [0u8; 12];
            let len = super::format_number(at as i64, &mut pos);
            self.set_status(&[b"Script stopped: ", message.as_bytes(), b" (at ", &pos[..len], b")"]);
        }
        n
    }

    fn text(&self, v: Val) -> &[u8] {
        match v {
            Val::Str(start, len) => &self.heap[start as usize..(start + len) as usize],
            _ => b"",
        }
    }

    fn store(&mut self, bytes: &[u8]) -> Option<Val> {
        if self.heap_len + bytes.len() > HEAP {
            return None;
        }
        let start = self.heap_len;
        self.heap[start..start + bytes.len()].copy_from_slice(bytes);
        self.heap_len += bytes.len();
        Some(Val::Str(start as u32, bytes.len() as u32))
    }

    fn var(&self, name: &[u8]) -> Option<usize> {
        (0..self.nvars).find(|&i| &self.names[i][..self.name_len[i] as usize] == name)
    }

    fn set(&mut self, name: &[u8], v: Val) -> bool {
        let index = match self.var(name) {
            Some(i) => i,
            None if self.nvars < VARS && name.len() <= 24 => {
                let i = self.nvars;
                self.names[i][..name.len()].copy_from_slice(name);
                self.name_len[i] = name.len() as u8;
                self.nvars += 1;
                i
            }
            None => return false,
        };
        self.vals[index] = v;
        true
    }
}

struct Machine<'a> {
    js: &'a mut Js,
    s: &'a [u8],
    i: usize,
    out: &'a mut [u8],
    out_len: usize,
    steps: u32,
    error: Option<&'static str>,
}

fn is_ident(b: u8, first: bool) -> bool {
    b == b'_' || b == b'$' || b.is_ascii_alphabetic() || (!first && b.is_ascii_digit())
}

impl Machine<'_> {
    fn fail(&mut self, message: &'static str) -> Val {
        if self.error.is_none() {
            self.error = Some(message);
        }
        self.i = self.s.len();
        Val::Undef
    }

    fn tick(&mut self) -> bool {
        self.steps += 1;
        if self.steps > STEPS {
            self.fail("it ran too long");
            return false;
        }
        self.error.is_none()
    }

    /// Skip whitespace and comments.
    fn ws(&mut self) {
        loop {
            while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            let rest = &self.s[self.i.min(self.s.len())..];
            if rest.starts_with(b"//") || rest.starts_with(b"<!--") || rest.starts_with(b"-->") {
                while self.i < self.s.len() && self.s[self.i] != b'\n' {
                    self.i += 1;
                }
            } else if rest.starts_with(b"/*") {
                self.i += super::find(&rest[2..], b"*/").map_or(rest.len(), |p| p + 4);
            } else {
                return;
            }
        }
    }

    fn peek(&mut self) -> u8 {
        self.ws();
        self.s.get(self.i).copied().unwrap_or(0)
    }

    /// Consume `token` if it comes next (an operator or a whole keyword).
    fn eat(&mut self, token: &[u8]) -> bool {
        self.ws();
        let rest = &self.s[self.i.min(self.s.len())..];
        if !rest.starts_with(token) {
            return false;
        }
        let word = is_ident(token[0], true);
        if word && rest.get(token.len()).is_some_and(|&b| is_ident(b, false)) {
            return false;
        }
        // Do not split `==` into `=` or `<=` into `<`.
        if !word {
            let next = rest.get(token.len()).copied().unwrap_or(0);
            let last = token[token.len() - 1];
            if (matches!(token, b"=" | b"<" | b">" | b"!" | b"==" | b"!=") && next == b'=')
                || (token == b"+" && next == b'+')
                || (token == b"-" && next == b'-')
                || (token == b"&" && next == b'&')
                || (token == b"|" && next == b'|')
                || (matches!(last, b'+' | b'-') && token.len() == 1 && next == b'=')
            {
                return false;
            }
        }
        self.i += token.len();
        true
    }

    fn expect(&mut self, token: &[u8]) {
        if !self.eat(token) {
            self.fail("unexpected syntax");
        }
    }

    /// Read an identifier path like `document.title` into `buf`.
    fn path(&mut self, buf: &mut [u8; 48]) -> usize {
        self.ws();
        let mut n = 0;
        loop {
            if !self.s.get(self.i).is_some_and(|&b| is_ident(b, true)) {
                break;
            }
            while let Some(&b) = self.s.get(self.i).filter(|&&b| is_ident(b, false)) {
                if n < buf.len() {
                    buf[n] = b;
                    n += 1;
                }
                self.i += 1;
            }
            let save = self.i;
            self.ws();
            if self.s.get(self.i) == Some(&b'.') && self.s.get(self.i + 1).is_some_and(|&b| is_ident(b, true)) {
                self.i += 1;
                if n < buf.len() {
                    buf[n] = b'.';
                    n += 1;
                }
            } else {
                self.i = save;
                break;
            }
        }
        n
    }

    fn write(&mut self, bytes: &[u8]) {
        let take = bytes.len().min(self.out.len() - self.out_len);
        self.out[self.out_len..self.out_len + take].copy_from_slice(&bytes[..take]);
        self.out_len += take;
    }

    fn string_of(&mut self, v: Val) -> Val {
        let mut buf = [0u8; 24];
        let bytes: &[u8] = match v {
            Val::Str(..) => return v,
            Val::Undef => b"undefined",
            Val::Bool(true) => b"true",
            Val::Bool(false) => b"false",
            Val::Num(n) => {
                let len = super::format_number(n, &mut buf);
                &buf[..len]
            }
        };
        let mut copy = [0u8; 24];
        copy[..bytes.len()].copy_from_slice(bytes);
        let len = bytes.len();
        self.js.store(&copy[..len]).unwrap_or_else(|| self.fail("out of string memory"))
    }

    fn number_of(&self, v: Val) -> i64 {
        match v {
            Val::Num(n) => n,
            Val::Bool(b) => b as i64,
            Val::Str(..) => super::number(self.js.text(v)).unwrap_or(0) as i64,
            Val::Undef => 0,
        }
    }

    fn truthy(&self, v: Val) -> bool {
        match v {
            Val::Undef => false,
            Val::Num(n) => n != 0,
            Val::Bool(b) => b,
            Val::Str(_, len) => len > 0,
        }
    }

    fn equal(&self, a: Val, b: Val) -> bool {
        match (a, b) {
            (Val::Str(..), Val::Str(..)) => self.js.text(a) == self.js.text(b),
            (Val::Str(..), _) | (_, Val::Str(..)) => self.number_of(a) == self.number_of(b),
            _ => a == b || self.number_of(a) == self.number_of(b) && a != Val::Undef && b != Val::Undef,
        }
    }

    fn block_or_statement(&mut self, live: bool) {
        if self.eat(b"{") {
            while self.error.is_none() && self.peek() != b'}' && self.i < self.s.len() {
                self.statement(live);
            }
            self.expect(b"}");
        } else {
            self.statement(live);
        }
    }

    fn statement(&mut self, live: bool) {
        if !self.tick() {
            return;
        }
        if self.eat(b";") {
            return;
        }
        if self.peek() == b'{' {
            self.block_or_statement(live);
            return;
        }
        if self.eat(b"if") {
            self.expect(b"(");
            let c = self.expr(live);
            self.expect(b")");
            let go = live && self.truthy(c);
            self.block_or_statement(go);
            if self.eat(b"else") {
                self.block_or_statement(live && !go);
            }
            return;
        }
        if self.eat(b"while") {
            self.expect(b"(");
            let cond = self.i;
            loop {
                self.i = cond;
                let c = self.expr(live);
                self.expect(b")");
                let go = live && self.truthy(c);
                self.block_or_statement(go);
                if !go || self.error.is_some() {
                    break;
                }
            }
            return;
        }
        if self.eat(b"for") {
            self.expect(b"(");
            if !self.eat(b";") {
                self.simple(live);
                self.expect(b";");
            }
            let cond = self.i;
            loop {
                self.i = cond;
                let go = if self.peek() == b';' { live } else { live && { let c = self.expr(live); self.truthy(c) } };
                self.expect(b";");
                let step = self.i;
                if self.peek() != b')' {
                    self.simple(false);
                }
                self.expect(b")");
                self.block_or_statement(go);
                if !go || self.error.is_some() {
                    break;
                }
                let end = self.i;
                self.i = step;
                if self.peek() != b')' {
                    self.simple(true);
                }
                self.i = end;
            }
            return;
        }
        if self.eat(b"function") || self.eat(b"class") || self.eat(b"return") {
            self.fail("functions are not supported");
            return;
        }
        self.simple(live);
        self.eat(b";");
    }

    /// A declaration, an assignment or an expression.
    fn simple(&mut self, live: bool) {
        let declaring = self.eat(b"var") || self.eat(b"let") || self.eat(b"const");
        let start = self.i;
        let mut buf = [0u8; 48];
        let n = self.path(&mut buf);
        if n > 0 {
            let name = &buf[..n];
            let op: &[u8] = if self.eat(b"+=") {
                b"+"
            } else if self.eat(b"-=") {
                b"-"
            } else if self.eat(b"++") {
                b"++"
            } else if self.eat(b"--") {
                b"--"
            } else if self.eat(b"=") {
                b"="
            } else if declaring {
                b"decl"
            } else {
                b""
            };
            if !op.is_empty() {
                let value = match op {
                    b"decl" => Val::Undef,
                    b"++" | b"--" => {
                        let old = self.lookup(name);
                        let n = self.number_of(old);
                        Val::Num(if op == b"++" { n + 1 } else { n - 1 })
                    }
                    _ => {
                        let rhs = self.expr(live);
                        if op == b"=" {
                            rhs
                        } else {
                            let old = self.lookup(name);
                            if op == b"+" { self.add(old, rhs, live) } else { Val::Num(self.number_of(old) - self.number_of(rhs)) }
                        }
                    }
                };
                if live {
                    self.assign(name, value);
                }
                // `var a = 1, b = 2`
                if declaring && self.eat(b",") {
                    let mut more = [0u8; 48];
                    self.simple_rest_declarations(live, &mut more);
                }
                return;
            }
        }
        self.i = start;
        self.expr(live);
    }

    fn simple_rest_declarations(&mut self, live: bool, buf: &mut [u8; 48]) {
        loop {
            let n = self.path(buf);
            if n == 0 {
                self.fail("unexpected syntax");
                return;
            }
            let mut name = [0u8; 48];
            name[..n].copy_from_slice(&buf[..n]);
            let value = if self.eat(b"=") { self.expr(live) } else { Val::Undef };
            if live {
                self.assign(&name[..n], value);
            }
            if !self.eat(b",") {
                return;
            }
        }
    }

    fn assign(&mut self, name: &[u8], value: Val) {
        if name == b"document.title" {
            let s = self.string_of(value);
            let text = self.js.text(s);
            let n = text.len().min(80);
            let mut copy = [0u8; 80];
            copy[..n].copy_from_slice(&text[..n]);
            self.js.title[..n].copy_from_slice(&copy[..n]);
            self.js.title_len = n;
        } else if name.contains(&b'.') {
            self.fail("objects are not supported");
        } else if !self.js.set(name, value) {
            self.fail("too many variables");
        }
    }

    fn lookup(&mut self, path: &[u8]) -> Val {
        match path {
            b"undefined" | b"null" => return Val::Undef,
            b"true" => return Val::Bool(true),
            b"false" => return Val::Bool(false),
            b"navigator.userAgent" => return self.js.store(b"Wander/0.1 (SyllaslopOS)").unwrap_or(Val::Undef),
            b"document.title" => {
                let mut copy = [0u8; 80];
                let n = self.js.title_len;
                copy[..n].copy_from_slice(&self.js.title[..n]);
                return self.js.store(&copy[..n]).unwrap_or(Val::Undef);
            }
            _ => {}
        }
        let (base, field) = match path.iter().position(|&b| b == b'.') {
            Some(dot) => (&path[..dot], &path[dot + 1..]),
            None => (path, &b""[..]),
        };
        let Some(index) = self.js.var(base) else {
            return self.fail("unknown name");
        };
        let v = self.js.vals[index];
        match field {
            b"" => v,
            b"length" => Val::Num(self.js.text(v).len() as i64),
            _ => self.fail("objects are not supported"),
        }
    }

    fn add(&mut self, a: Val, b: Val, live: bool) -> Val {
        if !live {
            return Val::Undef;
        }
        if matches!(a, Val::Str(..)) || matches!(b, Val::Str(..)) {
            let a = self.string_of(a);
            let b = self.string_of(b);
            if let (Val::Str(sa, la), Val::Str(sb, lb)) = (a, b) {
                // The result is the two strings side by side on the heap.
                if sa + la == sb && sb as usize + lb as usize == self.js.heap_len {
                    return Val::Str(sa, la + lb);
                }
                let start = self.js.heap_len;
                if start + (la + lb) as usize > HEAP {
                    return self.fail("out of string memory");
                }
                self.js.heap.copy_within(sa as usize..(sa + la) as usize, start);
                self.js.heap.copy_within(sb as usize..(sb + lb) as usize, start + la as usize);
                self.js.heap_len += (la + lb) as usize;
                return Val::Str(start as u32, la + lb);
            }
            return Val::Undef;
        }
        Val::Num(self.number_of(a).wrapping_add(self.number_of(b)))
    }

    fn expr(&mut self, live: bool) -> Val {
        let mut v = self.and(live);
        while self.eat(b"||") {
            let keep = live && self.truthy(v);
            let rhs = self.and(live && !keep);
            if !keep {
                v = rhs;
            }
        }
        v
    }

    fn and(&mut self, live: bool) -> Val {
        let mut v = self.equality(live);
        while self.eat(b"&&") {
            let go = live && self.truthy(v);
            let rhs = self.equality(go);
            if go {
                v = rhs;
            }
        }
        v
    }

    fn equality(&mut self, live: bool) -> Val {
        let mut v = self.relation(live);
        loop {
            let negate = if self.eat(b"===") || self.eat(b"==") {
                false
            } else if self.eat(b"!==") || self.eat(b"!=") {
                true
            } else {
                return v;
            };
            let rhs = self.relation(live);
            v = Val::Bool(self.equal(v, rhs) != negate);
        }
    }

    fn relation(&mut self, live: bool) -> Val {
        let mut v = self.sum(live);
        loop {
            let op = if self.eat(b"<=") {
                0
            } else if self.eat(b">=") {
                1
            } else if self.eat(b"<") {
                2
            } else if self.eat(b">") {
                3
            } else {
                return v;
            };
            let rhs = self.sum(live);
            let (a, b) = (self.number_of(v), self.number_of(rhs));
            v = Val::Bool(match op {
                0 => a <= b,
                1 => a >= b,
                2 => a < b,
                _ => a > b,
            });
        }
    }

    fn sum(&mut self, live: bool) -> Val {
        let mut v = self.product(live);
        loop {
            if self.eat(b"+") {
                let rhs = self.product(live);
                v = self.add(v, rhs, live);
            } else if self.eat(b"-") {
                let rhs = self.product(live);
                v = Val::Num(self.number_of(v).wrapping_sub(self.number_of(rhs)));
            } else {
                return v;
            }
        }
    }

    fn product(&mut self, live: bool) -> Val {
        let mut v = self.unary(live);
        loop {
            let op = if self.eat(b"*") {
                b'*'
            } else if self.eat(b"/") {
                b'/'
            } else if self.eat(b"%") {
                b'%'
            } else {
                return v;
            };
            let rhs = self.unary(live);
            let (a, b) = (self.number_of(v), self.number_of(rhs));
            v = match op {
                b'*' => Val::Num(a.wrapping_mul(b)),
                _ if b == 0 => Val::Undef,
                b'/' => Val::Num(a / b),
                _ => Val::Num(a % b),
            };
        }
    }

    fn unary(&mut self, live: bool) -> Val {
        if self.eat(b"!") {
            let v = self.unary(live);
            return Val::Bool(!self.truthy(v));
        }
        if self.eat(b"-") {
            let v = self.unary(live);
            return Val::Num(-self.number_of(v));
        }
        if self.eat(b"typeof") {
            let v = self.unary(live);
            let name: &[u8] = match v {
                Val::Undef => b"undefined",
                Val::Num(_) => b"number",
                Val::Bool(_) => b"boolean",
                Val::Str(..) => b"string",
            };
            return if live { self.js.store(name).unwrap_or(Val::Undef) } else { Val::Undef };
        }
        self.primary(live)
    }

    fn primary(&mut self, live: bool) -> Val {
        if !self.tick() {
            return Val::Undef;
        }
        let c = self.peek();
        if c == b'(' {
            self.i += 1;
            let v = self.expr(live);
            self.expect(b")");
            return v;
        }
        if c.is_ascii_digit() {
            let mut n: i64 = 0;
            while let Some(&d) = self.s.get(self.i).filter(|d| d.is_ascii_digit()) {
                n = n.saturating_mul(10).saturating_add((d - b'0') as i64);
                self.i += 1;
            }
            // Fractions are cut off: there are only integers.
            if self.s.get(self.i) == Some(&b'.') && self.s.get(self.i + 1).is_some_and(|d| d.is_ascii_digit()) {
                self.i += 1;
                while self.s.get(self.i).is_some_and(|d| d.is_ascii_digit()) {
                    self.i += 1;
                }
            }
            return Val::Num(n);
        }
        if c == b'"' || c == b'\'' || c == b'`' {
            self.i += 1;
            let mut buf = [0u8; 512];
            let mut n = 0;
            while let Some(&b) = self.s.get(self.i) {
                self.i += 1;
                if b == c {
                    break;
                }
                let ch = if b == b'\\' {
                    let e = self.s.get(self.i).copied().unwrap_or(b'\\');
                    self.i += 1;
                    match e {
                        b'n' => b'\n',
                        b't' => b'\t',
                        _ => e,
                    }
                } else {
                    b
                };
                if n < buf.len() {
                    buf[n] = ch;
                    n += 1;
                }
            }
            if !live {
                return Val::Str(0, 0);
            }
            return self.js.store(&buf[..n]).unwrap_or_else(|| self.fail("out of string memory"));
        }
        let mut buf = [0u8; 48];
        let n = self.path(&mut buf);
        if n == 0 {
            return self.fail("unexpected syntax");
        }
        let name = &buf[..n];
        if self.peek() == b'(' {
            self.i += 1;
            let mut args = [Val::Undef; 6];
            let mut count = 0;
            if !self.eat(b")") {
                loop {
                    let v = self.expr(live);
                    if count < args.len() {
                        args[count] = v;
                        count += 1;
                    }
                    if self.eat(b")") {
                        break;
                    }
                    self.expect(b",");
                    if self.error.is_some() {
                        return Val::Undef;
                    }
                }
            }
            if !live {
                return Val::Undef;
            }
            let mut copy = [0u8; 48];
            copy[..n].copy_from_slice(name);
            return self.call(&copy[..n], &args[..count]);
        }
        if !live {
            return Val::Undef;
        }
        let mut copy = [0u8; 48];
        copy[..n].copy_from_slice(name);
        self.lookup(&copy[..n])
    }

    fn call(&mut self, name: &[u8], args: &[Val]) -> Val {
        let first = args.first().copied().unwrap_or(Val::Undef);
        match name {
            b"document.write" | b"document.writeln" => {
                for &a in args {
                    if let Val::Str(start, len) = self.string_of(a) {
                        let mut chunk = [0u8; 512];
                        let mut at = 0usize;
                        while at < len as usize {
                            let take = (len as usize - at).min(chunk.len());
                            let from = start as usize + at;
                            chunk[..take].copy_from_slice(&self.js.heap[from..from + take]);
                            self.write(&chunk[..take]);
                            at += take;
                        }
                    }
                }
                if name == b"document.writeln" {
                    self.write(b"\n");
                }
                Val::Undef
            }
            b"alert" | b"console.log" | b"console.info" | b"console.warn" | b"console.error" => {
                let s = self.string_of(first);
                let mut copy = [0u8; 120];
                let text = self.js.text(s);
                let n = text.len().min(110);
                copy[..n].copy_from_slice(&text[..n]);
                let label: &[u8] = if name == b"alert" { b"Alert: " } else { b"Console: " };
                self.js.set_status(&[label, &copy[..n]]);
                Val::Undef
            }
            b"String" => self.string_of(first),
            b"Number" | b"parseInt" => Val::Num(self.number_of(first)),
            b"Math.abs" => Val::Num(self.number_of(first).abs()),
            b"Math.max" | b"Math.min" => {
                let mut best = self.number_of(first);
                for &a in &args[1.min(args.len())..] {
                    let n = self.number_of(a);
                    best = if name == b"Math.max" { best.max(n) } else { best.min(n) };
                }
                Val::Num(best)
            }
            b"Math.floor" | b"Math.round" | b"Math.ceil" => Val::Num(self.number_of(first)),
            _ => self.fail("unknown function"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(code: &str) -> (std::string::String, std::string::String) {
        let page = super::super::page().unwrap();
        let js = &mut page.js;
        js.reset();
        let mut out = [0u8; 4096];
        let n = js.run(code.as_bytes(), &mut out);
        (
            std::string::String::from_utf8(out[..n].to_vec()).unwrap(),
            std::string::String::from_utf8(js.status().to_vec()).unwrap(),
        )
    }

    #[test]
    fn arithmetic_strings_and_control_flow() {
        let (out, status) = run(
            "var total = 0; for (let i = 1; i <= 10; i++) { total += i; }\n\
             var s = 'sum=' + total; if (total > 50 && s.length == 6) { document.write(s); } else { document.write('no'); }\n\
             let n = 3; while (n > 0) { document.write(' ' + n); n--; }",
        );
        assert_eq!(out, "sum=55 3 2 1");
        assert_eq!(status, "");
    }

    #[test]
    fn built_ins_and_errors() {
        let (out, status) = run("document.write(Math.max(3, 9, 4), typeof 'x', 7 % 4 === 3); alert('hi ' + navigator.userAgent);");
        assert_eq!(out, "9stringtrue");
        assert_eq!(status, "Alert: hi Wander/0.1 (SyllaslopOS)");
        let (_, status) = run("document.getElementById('x')");
        assert!(status.starts_with("Script stopped: unknown function"), "{status}");
        let (_, status) = run("while (true) {}");
        assert!(status.contains("too long"), "{status}");
    }
}
