//! Milliseconds since boot, from the time-stamp counter calibrated once
//! against PIT channel 2 (the speaker timer, which needs no interrupt).
use crate::io::{inb, outb};

const PIT_HZ: u64 = 1_193_182;
const CALIBRATE_MS: u64 = 10;

/// The clock calibrated at boot, for code that has no handle to it.
static mut GLOBAL: Option<Clock> = None;

/// Milliseconds since calibration, or None before it (and on the host).
pub fn now_ms() -> Option<u64> {
    // SAFETY: set once by `calibrate` on the one CPU; read-only afterwards.
    unsafe { (*core::ptr::addr_of!(GLOBAL)).map(|clock| clock.now_ms()) }
}

#[derive(Clone, Copy, Debug)]
pub struct Clock {
    start: u64,
    per_ms: u64,
}

fn rdtsc() -> u64 {
    // SAFETY: RDTSC only reads the counter; every x86-64 CPU has it.
    unsafe { core::arch::x86_64::_rdtsc() }
}

impl Clock {
    /// Call once at CPL0 with interrupts masked; this owns ports 0x42,
    /// 0x43 and 0x61 for the duration of the call.
    pub unsafe fn calibrate() -> Self {
        let gate = inb(0x61);
        // Gate channel 2 on with the speaker off.
        outb(0x61, (gate & !0x02) | 0x01);
        // Channel 2, low then high byte, mode 0: OUT rises at terminal count.
        outb(0x43, 0xb0);
        let count = (PIT_HZ * CALIBRATE_MS / 1000) as u16;
        outb(0x42, count as u8);
        outb(0x42, (count >> 8) as u8);
        let begin = rdtsc();
        let mut spins = 0u32;
        while inb(0x61) & 0x20 == 0 && spins < 20_000_000 {
            spins += 1;
        }
        let end = rdtsc();
        outb(0x61, gate);
        let clock = Self::from_counts(begin, end, rdtsc());
        // SAFETY: written once here, before anything reads it; one CPU.
        unsafe { *core::ptr::addr_of_mut!(GLOBAL) = Some(clock) };
        clock
    }

    fn from_counts(begin: u64, end: u64, start: u64) -> Self {
        Self {
            start,
            per_ms: (end.saturating_sub(begin) / CALIBRATE_MS).max(1000),
        }
    }

    pub fn now_ms(&self) -> u64 {
        rdtsc().saturating_sub(self.start) / self.per_ms
    }

    /// TSC ticks per millisecond, for the System Monitor.
    pub fn khz(&self) -> u64 {
        self.per_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_never_divides_by_zero() {
        let clock = Clock::from_counts(100, 100, 0);
        assert_eq!(clock.khz(), 1000);
        let clock = Clock::from_counts(0, 30_000_000, 0);
        assert_eq!(clock.khz(), 3_000_000);
        assert!(clock.now_ms() < u64::MAX);
    }
}
