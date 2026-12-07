//! Who holds each program slot.
//!
//! A slot's contents may be touched only by the CPU that holds it. The
//! holder is one byte per slot: `FREE_OWNER` (nobody: the boot CPU's pump
//! or an AP may take it), `BSP_OWNER` (the boot CPU is working on it) or
//! the index of the AP running it. It is taken with a compare-exchange
//! (Acquire) and given back with a Release store, so what one CPU wrote
//! into a slot is visible to the next CPU that takes it.

use core::sync::atomic::{AtomicU8, Ordering};

pub(crate) const FREE_OWNER: u8 = 0;
pub(crate) const BSP_OWNER: u8 = 0xfe;

/// Passes `claim` makes over the table while an AP holds a slot. An AP
/// scanning for work holds a slot for a few instructions and one slot at
/// a time, so the passes run out when the table is full of programs, or
/// when the last empty slot is one an AP stays stopped on (a host that
/// deschedules the AP mid-scan). The second case reports a full table one
/// program early; the bound is what keeps the boot CPU from waiting on an
/// AP for ever.
pub(crate) const CLAIM_PASSES: usize = 1024;

/// Take `slot` for `who` if nobody holds it.
pub(crate) fn take(owners: &[AtomicU8], slot: usize, who: u8) -> bool {
    owners[slot].compare_exchange(FREE_OWNER, who, Ordering::Acquire, Ordering::Relaxed).is_ok()
}

pub(crate) fn give_back(owners: &[AtomicU8], slot: usize) {
    owners[slot].store(FREE_OWNER, Ordering::Release);
}

/// Take, for the boot CPU, a slot that holds no program, and keep it.
/// `holds_no_program(slot)` is asked only about a slot this call holds.
/// None: no such slot within `passes` passes over the table.
///
/// A slot the boot CPU already holds belongs to the caller (the program
/// making the call, or one still being built) and is skipped. A slot an AP
/// holds is either running a program or being looked at for a moment, and
/// which of the two cannot be read without holding it: such a slot earns
/// another pass. A slot holding a program is given straight back.
pub(crate) fn claim(
    owners: &[AtomicU8],
    passes: usize,
    mut holds_no_program: impl FnMut(usize) -> bool,
) -> Option<usize> {
    for _ in 0..passes {
        let mut held_by_ap = false;
        for slot in 0..owners.len() {
            if !take(owners, slot, BSP_OWNER) {
                held_by_ap |= owners[slot].load(Ordering::Relaxed) != BSP_OWNER;
                continue;
            }
            if holds_no_program(slot) {
                return Some(slot);
            }
            give_back(owners, slot);
        }
        if !held_by_ap {
            return None;
        }
        core::hint::spin_loop();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(holders: [u8; 4]) -> [AtomicU8; 4] {
        holders.map(AtomicU8::new)
    }

    fn holders(owners: &[AtomicU8; 4]) -> [u8; 4] {
        [0, 1, 2, 3].map(|i| owners[i].load(Ordering::Relaxed))
    }

    #[test]
    fn a_claimed_slot_stays_held_and_the_ones_passed_over_do_not() {
        let owners = table([FREE_OWNER; 4]);
        // Slots 0 and 1 hold programs nobody is running right now.
        let got = claim(&owners, 1, |slot| slot >= 2);
        assert_eq!(got, Some(2));
        assert_eq!(holders(&owners), [FREE_OWNER, FREE_OWNER, BSP_OWNER, FREE_OWNER]);
        // An AP looking for work can no longer take the slot being built.
        assert!(!take(&owners, 2, 1));
        // The next program built before the first is published gets another slot.
        assert_eq!(claim(&owners, 1, |slot| slot >= 2), Some(3));
    }

    #[test]
    fn slots_the_boot_cpu_holds_are_never_asked_about_or_handed_out() {
        // Slot 0 is the caller's own program; its state says nothing here.
        let owners = table([BSP_OWNER, FREE_OWNER, FREE_OWNER, FREE_OWNER]);
        let mut asked = [false; 4];
        let got = claim(&owners, 1, |slot| {
            asked[slot] = true;
            true
        });
        assert_eq!(got, Some(1));
        assert_eq!(asked, [false, true, false, false]);
        assert_eq!(owners[0].load(Ordering::Relaxed), BSP_OWNER);
    }

    #[test]
    fn a_full_table_fails_at_once_when_no_ap_holds_a_slot() {
        let owners = table([BSP_OWNER, FREE_OWNER, FREE_OWNER, FREE_OWNER]);
        let mut asked = 0;
        let got = claim(&owners, 1000, |_| {
            asked += 1;
            false
        });
        assert_eq!(got, None);
        assert_eq!(asked, 3, "one pass: nothing an AP holds can become free");
        assert_eq!(holders(&owners), [BSP_OWNER, FREE_OWNER, FREE_OWNER, FREE_OWNER]);
    }

    #[test]
    fn a_slot_an_ap_holds_is_tried_again_until_the_passes_run_out() {
        // AP 3 holds slot 2 (running it, or just looking); the rest are full.
        let owners = table([FREE_OWNER, FREE_OWNER, 3, FREE_OWNER]);
        let mut asked = 0;
        let got = claim(&owners, 5, |_| {
            asked += 1;
            false
        });
        assert_eq!(got, None);
        assert_eq!(asked, 15, "three takeable slots on each of five passes");
        assert_eq!(holders(&owners), [FREE_OWNER, FREE_OWNER, 3, FREE_OWNER]);
    }

    #[test]
    fn a_slot_an_ap_lets_go_of_between_passes_is_claimed() {
        let owners = table([FREE_OWNER, 3, FREE_OWNER, FREE_OWNER]);
        // Slot 1 is the only one without a program, and AP 3 is looking at
        // it; the AP gives it back while the first pass asks about slot 3.
        let got = claim(&owners, 2, |slot| {
            if slot == 3 {
                give_back(&owners, 1);
            }
            slot == 1
        });
        assert_eq!(got, Some(1));
        assert_eq!(holders(&owners), [FREE_OWNER, BSP_OWNER, FREE_OWNER, FREE_OWNER]);
    }
}
