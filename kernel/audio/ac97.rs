//! Intel 82801AA AC'97 audio. The mixer (NAM) and bus master (NABM) are
//! both I/O-port BARs; PCM out runs from a 32-entry buffer descriptor list
//! in the kernel image (physical address = virtual - KERNEL_BASE).

use super::{Buffer, FRAMES};
use crate::paging::KERNEL_BASE;
use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU8, Ordering};

unsafe fn outb(p: u16, v: u8) {
    asm!("out dx, al", in("dx") p, in("al") v, options(nomem, nostack, preserves_flags));
}
unsafe fn inb(p: u16) -> u8 {
    let v: u8;
    asm!("in al, dx", in("dx") p, out("al") v, options(nomem, nostack, preserves_flags));
    v
}
unsafe fn outw(p: u16, v: u16) {
    asm!("out dx, ax", in("dx") p, in("ax") v, options(nomem, nostack, preserves_flags));
}
unsafe fn inw(p: u16) -> u16 {
    let v: u16;
    asm!("in ax, dx", in("dx") p, out("ax") v, options(nomem, nostack, preserves_flags));
    v
}
unsafe fn outl(p: u16, v: u32) {
    asm!("out dx, eax", in("dx") p, in("eax") v, options(nomem, nostack, preserves_flags));
}
unsafe fn inl(p: u16) -> u32 {
    let v: u32;
    asm!("in eax, dx", in("dx") p, out("eax") v, options(nomem, nostack, preserves_flags));
    v
}

unsafe fn pci(dev: u8, offset: u8) -> u32 {
    outl(0xcf8, 0x8000_0000 | (dev as u32) << 11 | (offset as u32 & 0xfc));
    inl(0xcfc)
}

unsafe fn pci_write(dev: u8, offset: u8, value: u32) {
    outl(0xcf8, 0x8000_0000 | (dev as u32) << 11 | (offset as u32 & 0xfc));
    outl(0xcfc, value);
}

const ENTRIES: usize = 32;

#[derive(Clone, Copy)]
#[repr(C)]
struct Descriptor {
    addr: u32,
    /// Number of 16-bit samples (both channels counted).
    samples: u16,
    flags: u16,
}

#[repr(C, align(64))]
struct Dma {
    list: [Descriptor; ENTRIES],
    buffers: [Buffer; ENTRIES],
}

pub struct Card {
    nam: u16,
    /// The PCM-out box of the bus master.
    po: u16,
    dma: *mut Dma,
    running: bool,
}

const BDBAR: u16 = 0x00;
const CIV: u16 = 0x04;
const LVI: u16 = 0x05;
const SR: u16 = 0x06;
const CR: u16 = 0x0b;

impl Card {
    unsafe fn probe(dma: *mut Dma) -> Option<Self> {
        let dev = (0..32u8).find(|&d| pci(d, 0) == 0x2415_8086)?;
        pci_write(dev, 0x04, pci(dev, 0x04) | 0x5);
        let nam = (pci(dev, 0x10) & 0xfffc) as u16;
        let nabm = (pci(dev, 0x14) & 0xfffc) as u16;
        // Leave cold reset, then reset the codec registers.
        outl(nabm + 0x2c, 0x2);
        for _ in 0..20_000 {
            inb(0x80);
        }
        outw(nam, 0);
        outw(nam + 0x02, 0x0000); // master volume: full
        outw(nam + 0x18, 0x0606); // PCM out volume: a little under full
        if inw(nam + 0x28) & 1 != 0 {
            outw(nam + 0x2a, inw(nam + 0x2a) | 1);
            outw(nam + 0x2c, super::RATE as u16);
        }
        let mut card = Self { nam, po: nabm + 0x10, dma, running: false };
        card.reset();
        Some(card)
    }

    unsafe fn reset(&mut self) {
        outb(self.po + CR, 0x02);
        for _ in 0..100_000 {
            if inb(self.po + CR) & 0x02 == 0 {
                break;
            }
        }
        let dma = &mut *self.dma;
        for (i, d) in dma.list.iter_mut().enumerate() {
            *d = Descriptor {
                addr: (dma.buffers[i].as_ptr() as u64 - KERNEL_BASE) as u32,
                samples: (FRAMES * 2) as u16,
                flags: 0,
            };
        }
        outl(self.po + BDBAR, (dma.list.as_ptr() as u64 - KERNEL_BASE) as u32);
        outb(self.po + LVI, 0);
        outw(self.po + SR, 0x1c);
        self.running = false;
    }

    pub fn stop(&mut self) {
        unsafe { self.reset() };
    }

    pub fn feed(&mut self, fill: &mut dyn FnMut(&mut Buffer) -> bool) -> usize {
        unsafe {
            let _ = self.nam;
            let dma = &mut *self.dma;
            let halted = inw(self.po + SR) & 0x01 != 0;
            let mut queued = 0;
            if !self.running || halted {
                // (Re)start: fill from the current position onward.
                let civ = if self.running { inb(self.po + CIV) as usize } else { 0 };
                let mut last = None;
                for k in 0..16 {
                    let i = (civ + k) % ENTRIES;
                    if !fill(&mut dma.buffers[i]) {
                        if k == 0 {
                            return 0;
                        }
                        break;
                    }
                    last = Some(i);
                    queued += 1;
                }
                if let Some(last) = last {
                    outb(self.po + LVI, last as u8);
                    outw(self.po + SR, 0x1c);
                    outb(self.po + CR, 0x01);
                    self.running = true;
                }
                return queued;
            }
            let civ = inb(self.po + CIV) as usize;
            let mut lvi = inb(self.po + LVI) as usize;
            // Keep a margin of a few buffers ahead without touching the one playing.
            while queued < 8 {
                let next = (lvi + 1) % ENTRIES;
                if next == civ || (next + ENTRIES - civ) % ENTRIES > 20 {
                    break;
                }
                if !fill(&mut dma.buffers[next]) {
                    break;
                }
                lvi = next;
                outb(self.po + LVI, lvi as u8);
                queued += 1;
            }
            outw(self.po + SR, 0x1c);
            queued
        }
    }
}

struct Cell(UnsafeCell<(Option<Card>, Dma)>);
// SAFETY: STATE serialises access on the desktop CPU.
unsafe impl Sync for Cell {}
static CARD: Cell = Cell(UnsafeCell::new((None, unsafe { core::mem::zeroed() })));
static STATE: AtomicU8 = AtomicU8::new(0);

pub fn with_card<T>(f: impl FnOnce(&mut Card) -> T) -> Option<T> {
    match STATE.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => unsafe {
            let cell = &mut *CARD.0.get();
            let dma = core::ptr::addr_of_mut!(cell.1);
            cell.0 = Card::probe(dma);
            STATE.store(if cell.0.is_some() { 2 } else { 3 }, Ordering::Release);
        },
        Err(2) => {}
        Err(_) => return None,
    }
    if STATE.compare_exchange(2, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return None;
    }
    // SAFETY: STATE went 2 -> 1 here.
    let r = unsafe { (*CARD.0.get()).0.as_mut().map(f) };
    STATE.store(2, Ordering::Release);
    r
}
