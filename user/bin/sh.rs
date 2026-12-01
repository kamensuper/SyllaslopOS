//! sh: a tiny shell program. Reads lines, runs /bin/<word> (or a path)
//! with the rest as arguments and waits for it; `a | b | c` joins
//! programs with pipes; `cd DIR`, `exit [N]`.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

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
        for part in line[..n].split(|&c| c == b'|') {
            if count == STAGES {
                eprintln!("sh: at most {} programs in a pipeline", STAGES);
                bad = true;
                break;
            }
            for w in part.split(|&c| c == b' ').filter(|w| !w.is_empty()) {
                if counts[count] < WORDS {
                    stages[count][counts[count]] = w;
                    counts[count] += 1;
                }
            }
            count += 1;
        }
        if bad {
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
        run(&stages, &counts, count);
    }
}

/// Start every stage at once, joined by pipes, then wait for all of them.
fn run(stages: &[[&[u8]; WORDS]; STAGES], counts: &[usize; STAGES], count: usize) {
    let mut pids = [-1i64; STAGES];
    let mut prev = -1i64; // read end for the next stage
    for k in 0..count {
        let words = &stages[k][..counts[k]];
        let out = if k + 1 < count {
            let id = syl::pipe();
            if id < 0 {
                eprintln!("sh: pipe: {}", syl::error(id));
                break;
            }
            id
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
        let pid = syl::spawn_io(p, words, prev, out);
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
