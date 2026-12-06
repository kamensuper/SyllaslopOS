//! sh: a tiny shell program. Reads lines, runs /bin/<word> (or a path)
//! with the rest as arguments and waits for it; `a | b | c` joins
//! programs with pipes; `< in` on the first, `> out` or `>> out` on the
//! last, `2> err` or `2>> err` on the last, `2>&1` on any; `cd DIR`,
//! `exit [N]`.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

const WORDS: usize = 12;
const STAGES: usize = 4;

fn main(_: syl::Args) -> i32 {
    let mut line = [0u8; 256];
    loop {
        print!("$ ");
        let mut n = 0;
        let mut ended = false;
        loop {
            let mut b = [0u8; 1];
            if syl::read(0, &mut b) <= 0 {
                ended = true;
                break;
            }
            if b[0] == b'\n' {
                break;
            }
            if n < line.len() {
                line[n] = b[0];
                n += 1;
            }
        }
        if ended && n == 0 {
            return 0;
        }
        let mut stages: [[&[u8]; WORDS]; STAGES] = [[b""; WORDS]; STAGES];
        let mut counts = [0usize; STAGES];
        let mut count = 0;
        let mut bad = false;
        let mut redir = Redir { input: None, output: None, append: false, err: None, err_append: false, err_to_out: [false; STAGES] };
        let parts = line[..n].split(|&c| c == b'|').count();
        for part in line[..n].split(|&c| c == b'|') {
            if count == STAGES {
                eprintln!("sh: at most {} programs in a pipeline", STAGES);
                bad = true;
                break;
            }
            // `<` / `>` / `>>`, alone or stuck to the file name.
            let mut want: Option<u8> = None;
            for w in part.split(|&c| c == b' ').filter(|w| !w.is_empty()) {
                if w == b"2>&1" {
                    // fd 2 follows this program's fd 1: a pipe or a file.
                    if want.is_none() {
                        redir.err_to_out[count] = true;
                    } else {
                        bad = true;
                    }
                    continue;
                }
                let (op, rest): (Option<u8>, &[u8]) = if let Some(r) = w.strip_prefix(b"2>>") {
                    (Some(b'E'), r)
                } else if let Some(r) = w.strip_prefix(b"2>") {
                    (Some(b'e'), r)
                } else if let Some(r) = w.strip_prefix(b">>") {
                    (Some(b'A'), r)
                } else if let Some(r) = w.strip_prefix(b">") {
                    (Some(b'>'), r)
                } else if let Some(r) = w.strip_prefix(b"<") {
                    (Some(b'<'), r)
                } else {
                    (None, w)
                };
                let op = match (op, want.take()) {
                    (Some(_), Some(_)) => {
                        bad = true;
                        break;
                    }
                    (Some(o), None) if rest.is_empty() => {
                        want = Some(o);
                        continue;
                    }
                    (Some(o), None) => Some(o),
                    (None, pending) => pending,
                };
                match op {
                    Some(b'<') if count == 0 => redir.input = Some(rest),
                    Some(b'<') => bad = true,
                    Some(o @ (b'e' | b'E')) if count + 1 == parts => {
                        redir.err = Some(rest);
                        redir.err_append = o == b'E';
                    }
                    Some(b'e' | b'E') => bad = true,
                    Some(o) if count + 1 == parts => {
                        redir.output = Some(rest);
                        redir.append = o == b'A';
                    }
                    Some(_) => bad = true,
                    None if counts[count] < WORDS => {
                        stages[count][counts[count]] = rest;
                        counts[count] += 1;
                    }
                    None => {}
                }
            }
            if want.is_some() {
                bad = true;
            }
            count += 1;
        }
        if bad {
            eprintln!("sh: syntax error: `<` goes on the first program, `>`, `>>`, `2>`, `2>>` on the last, each with a file");
            continue;
        }
        if count > 1 && counts[..count].iter().any(|&c| c == 0) {
            eprintln!("sh: syntax error near |");
            continue;
        }
        if counts[0] == 0 {
            continue;
        }
        if count == 1 {
            match stages[0][0] {
                b"exit" => {
                    let mut code = 0i32;
                    for &d in if counts[0] > 1 { stages[0][1] } else { b"0" } {
                        code = code * 10 + i32::from(d.wrapping_sub(b'0') % 10);
                    }
                    return code;
                }
                b"cd" => {
                    let e = syl::chdir(if counts[0] > 1 { stages[0][1] } else { b"/" });
                    if e < 0 {
                        eprintln!("sh: cd: {}", syl::error(e));
                    }
                    continue;
                }
                _ => {}
            }
        }
        run(&stages, &counts, count, &redir);
    }
}

struct Redir<'a> {
    input: Option<&'a [u8]>,
    output: Option<&'a [u8]>,
    append: bool,
    err: Option<&'a [u8]>,
    err_append: bool,
    err_to_out: [bool; STAGES],
}

/// Start every stage at once, joined by pipes, then wait for all of them.
fn run(stages: &[[&[u8]; WORDS]; STAGES], counts: &[usize; STAGES], count: usize, redir: &Redir) {
    let mut pids = [-1i64; STAGES];
    // Files open before anything starts; each moves to its program.
    let mut fin = -1i64;
    let mut fout = -1i64;
    if let Some(name) = redir.input {
        fin = syl::open(name);
        if fin < 0 {
            eprintln!("sh: {}: {}", syl::text(name), syl::error(fin));
            return;
        }
    }
    if let Some(name) = redir.output {
        fout = if redir.append { syl::append(name) } else { syl::create(name) };
        if fout < 0 {
            eprintln!("sh: {}: {}", syl::text(name), syl::error(fout));
            if fin >= 0 {
                syl::close(fin as u64);
            }
            return;
        }
    }
    let mut ferr = -1i64;
    if let Some(name) = redir.err {
        ferr = if redir.err_append { syl::append(name) } else { syl::create(name) };
        if ferr < 0 {
            eprintln!("sh: {}: {}", syl::text(name), syl::error(ferr));
            for fd in [fin, fout] {
                if fd >= 0 {
                    syl::close(fd as u64);
                }
            }
            return;
        }
    }
    let mut prev = if fin >= 0 { syl::file_io(fin) } else { -1i64 }; // fd 0 for the next stage
    for k in 0..count {
        let words = &stages[k][..counts[k]];
        let out = if k + 1 < count {
            let id = syl::pipe();
            if id < 0 {
                eprintln!("sh: pipe: {}", syl::error(id));
                break;
            }
            id
        } else if fout >= 0 {
            syl::file_io(fout)
        } else {
            -1
        };
        let mut path = [0u8; 140];
        let name = words[0];
        let p = if name.contains(&b'/') {
            name
        } else {
            path[..5].copy_from_slice(b"/bin/");
            let m = name.len().min(path.len() - 5);
            path[5..5 + m].copy_from_slice(&name[..m]);
            &path[..5 + m]
        };
        let err = if k + 1 == count && ferr >= 0 {
            syl::file_io(ferr)
        } else if redir.err_to_out[k] {
            syl::ERR_TO_OUT
        } else {
            -1
        };
        let pid = syl::spawn_io3(p, words, prev, out, err);
        if prev >= 0 {
            syl::drop_pipe(prev); // no-op once handed over
        }
        if pid < 0 {
            eprintln!("sh: {}: {}", syl::text(name), syl::error(pid));
            if out >= 0 {
                syl::drop_pipe(out);
            }
            break;
        }
        pids[k] = pid;
        prev = out;
    }
    if prev >= 0 && pids[count - 1] < 0 {
        syl::drop_pipe(prev);
    }
    // A file a program took is gone from here (EBADF); one left over
    // because a start failed is closed now.
    if fin >= 0 {
        syl::close(fin as u64);
    }
    if fout >= 0 {
        syl::close(fout as u64);
    }
    if ferr >= 0 {
        syl::close(ferr as u64);
    }
    for k in 0..count {
        if pids[k] < 0 {
            continue;
        }
        match syl::wait(pids[k]) {
            Ok(0) => {}
            Ok(code) => eprintln!("sh: {}: exit {}", syl::text(stages[k][0]), code),
            Err(e) => eprintln!("sh: wait: {}", syl::error(e)),
        }
    }
}
