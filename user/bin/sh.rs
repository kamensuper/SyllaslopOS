//! sh: a tiny shell program. Reads lines, runs /bin/<word> (or a path)
//! with the rest as arguments and waits for it; `cd DIR`, `exit [N]`.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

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
        let mut words: [&[u8]; 12] = [b""; 12];
        let mut count = 0;
        for w in line[..n].split(|&c| c == b' ').filter(|w| !w.is_empty()) {
            if count < words.len() {
                words[count] = w;
                count += 1;
            }
        }
        if count == 0 {
            continue;
        }
        match words[0] {
            b"exit" => {
                let mut code = 0i32;
                for &d in words.get(1).copied().unwrap_or(b"0") {
                    code = code * 10 + i32::from(d.wrapping_sub(b'0') % 10);
                }
                return code;
            }
            b"cd" => {
                let e = syl::chdir(if count > 1 { words[1] } else { b"/" });
                if e < 0 {
                    eprintln!("sh: cd: {}", syl::error(e));
                }
                continue;
            }
            _ => {}
        }
        let mut path = [0u8; 140];
        let name = words[0];
        let p = if name.contains(&b'/') {
            name
        } else {
            path[..5].copy_from_slice(b"/bin/");
            let k = name.len().min(path.len() - 5);
            path[5..5 + k].copy_from_slice(&name[..k]);
            &path[..5 + k]
        };
        let pid = syl::spawn(p, &words[..count]);
        if pid < 0 {
            eprintln!("sh: {}: {}", syl::text(name), syl::error(pid));
            continue;
        }
        match syl::wait(pid) {
            Ok(0) => {}
            Ok(code) => eprintln!("sh: {}: exit {}", syl::text(name), code),
            Err(e) => eprintln!("sh: wait: {}", syl::error(e)),
        }
    }
}
