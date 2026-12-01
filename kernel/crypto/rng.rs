//! Random bytes for TLS keys and nonces.
//!
//! Seeding: RDSEED and RDRAND when the CPU has them (CPUID), always mixed
//! with 256 samples of timestamp-counter jitter, all hashed with SHA-256.
//! Output: a ChaCha20 keystream whose key is replaced after every request
//! (so earlier output cannot be recomputed from a later state) and stirred
//! with a fresh timestamp each time.
//!
//! Limit: on a CPU without RDSEED/RDRAND (or QEMU's default CPU model, which
//! hides them) the only source is timing jitter, which is weaker than a
//! hardware generator.
use super::chacha;
use super::sha2::{Hash, Sha256};

struct State {
    key: [u8; 32],
    seeded: bool,
    hardware: bool,
}

static mut STATE: State = State { key: [0; 32], seeded: false, hardware: false };

#[cfg(target_os = "none")]
mod source {
    use core::arch::x86_64::{__cpuid, __cpuid_count, _rdtsc};

    pub fn ticks() -> u64 {
        // SAFETY: RDTSC is available on every x86-64 CPU.
        unsafe { _rdtsc() }
    }

    fn rdrand() -> Option<u64> {
        let (v, ok): (u64, u8);
        // SAFETY: only executed after CPUID reports RDRAND.
        unsafe { core::arch::asm!("rdrand {0}", "setc {1}", out(reg) v, out(reg_byte) ok) };
        (ok == 1).then_some(v)
    }

    fn rdseed() -> Option<u64> {
        let (v, ok): (u64, u8);
        // SAFETY: only executed after CPUID reports RDSEED.
        unsafe { core::arch::asm!("rdseed {0}", "setc {1}", out(reg) v, out(reg_byte) ok) };
        (ok == 1).then_some(v)
    }

    /// Hardware entropy into `mix`; returns whether any was available.
    pub fn hardware(mix: &mut dyn FnMut(&[u8])) -> bool {
        // SAFETY: CPUID is always available in long mode.
        let (has_rdrand, has_rdseed) = unsafe { (__cpuid(1).ecx & (1 << 30) != 0, __cpuid_count(7, 0).ebx & (1 << 18) != 0) };
        let mut any = false;
        for _ in 0..16 {
            for v in [has_rdseed.then(rdseed).flatten(), has_rdrand.then(rdrand).flatten()].into_iter().flatten() {
                mix(&v.to_le_bytes());
                any = true;
            }
        }
        any
    }
}

#[cfg(not(target_os = "none"))]
mod source {
    pub fn ticks() -> u64 {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        let local = 0u8;
        t ^ (&local as *const u8 as u64).rotate_left(17)
    }

    pub fn hardware(_mix: &mut dyn FnMut(&[u8])) -> bool {
        false
    }
}

fn state() -> &'static mut State {
    // SAFETY: the kernel is single-threaded; host tests only read random
    // bytes, and any interleaving still yields unpredictable output.
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

fn seed(st: &mut State) {
    let mut h = Sha256::new();
    st.hardware = source::hardware(&mut |b| h.update(b));
    // Timing jitter: the low bits of how long tiny loops take.
    let mut last = source::ticks();
    for i in 0..256u32 {
        let mut x = i;
        for _ in 0..(i % 7 + 1) * 13 {
            x = x.wrapping_mul(0x9e37_79b9).rotate_left(5);
        }
        let now = source::ticks();
        h.update(&now.wrapping_sub(last).to_le_bytes());
        h.update(&x.to_le_bytes());
        last = now;
    }
    h.update(&st.key);
    h.finish(&mut st.key);
    st.seeded = true;
}

/// Fill `out` with random bytes.
pub fn fill(out: &mut [u8]) {
    let st = state();
    if !st.seeded {
        seed(st);
    }
    // Stir in a fresh timestamp, then draw.
    let mut h = Sha256::new();
    h.update(&st.key);
    h.update(&source::ticks().to_le_bytes());
    h.finish(&mut st.key);
    let mut next = [0u8; 32];
    chacha::xor(&st.key, 0, &[0; 12], &mut next);
    out.fill(0);
    chacha::xor(&st.key, 1, &[0; 12], out);
    st.key = next;
}

/// Whether a hardware random generator contributed to the seed.
pub fn hardware() -> bool {
    state().hardware
}

#[cfg(test)]
mod tests {
    #[test]
    fn output_differs_between_draws_and_looks_balanced() {
        let (mut a, mut b) = ([0u8; 64], [0u8; 64]);
        super::fill(&mut a);
        super::fill(&mut b);
        assert_ne!(a, b);
        let ones: u32 = a.iter().chain(&b).map(|x| x.count_ones()).sum();
        assert!((400..624).contains(&ones), "{ones} of 1024 bits set");
    }
}
