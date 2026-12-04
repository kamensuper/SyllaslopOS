//! ATA PIO driver for the primary IDE master, which is where QEMU puts
//! `-drive ...,if=ide,index=0`. Polled, one sector at a time, LBA28.

use super::fat::{Disk, SECTOR};
use core::arch::asm;

const BASE: u16 = 0x1f0;
const CONTROL: u16 = 0x3f6;

unsafe fn outb(port: u16, v: u8) {
    asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags));
}
unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack, preserves_flags));
    v
}
unsafe fn inw(port: u16) -> u16 {
    let v: u16;
    asm!("in ax, dx", in("dx") port, out("ax") v, options(nomem, nostack, preserves_flags));
    v
}
unsafe fn outw(port: u16, v: u16) {
    asm!("out dx, ax", in("dx") port, in("ax") v, options(nomem, nostack, preserves_flags));
}

pub struct Ata {
    sectors: u32,
}

impl Ata {
    /// Wait until the drive is not busy; then for data if `drq`.
    unsafe fn wait(drq: bool) -> bool {
        for _ in 0..4 {
            inb(CONTROL);
        }
        for _ in 0..1_000_000 {
            let s = inb(BASE + 7);
            if s & 0x80 != 0 {
                continue;
            }
            if s & 0x21 != 0 {
                return false;
            }
            if !drq || s & 0x08 != 0 {
                return true;
            }
        }
        false
    }

    pub fn probe() -> Option<Self> {
        unsafe {
            outb(CONTROL, 0x02); // no interrupts
            outb(BASE + 6, 0xa0);
            for _ in 0..4 {
                inb(CONTROL);
            }
            if inb(BASE + 7) == 0xff {
                return None;
            }
            outb(BASE + 2, 0);
            outb(BASE + 3, 0);
            outb(BASE + 4, 0);
            outb(BASE + 5, 0);
            outb(BASE + 7, 0xec);
            if inb(BASE + 7) == 0 {
                return None;
            }
            // An ATAPI device (a CD) answers with a signature instead.
            for _ in 0..1_000_000 {
                if inb(BASE + 7) & 0x80 == 0 {
                    break;
                }
            }
            if inb(BASE + 4) != 0 || inb(BASE + 5) != 0 {
                return None;
            }
            if !Self::wait(true) {
                return None;
            }
            let mut id = [0u16; 256];
            for w in &mut id {
                *w = inw(BASE);
            }
            let sectors = id[60] as u32 | (id[61] as u32) << 16;
            (sectors > 0).then_some(Self { sectors })
        }
    }

    unsafe fn select(lba: u32, command: u8) {
        outb(BASE + 6, 0xe0 | ((lba >> 24) & 0x0f) as u8);
        outb(BASE + 2, 1);
        outb(BASE + 3, lba as u8);
        outb(BASE + 4, (lba >> 8) as u8);
        outb(BASE + 5, (lba >> 16) as u8);
        outb(BASE + 7, command);
    }
}

impl Disk for Ata {
    fn read(&mut self, lba: u32, buf: &mut [u8; SECTOR]) -> bool {
        if lba >= self.sectors {
            return false;
        }
        unsafe {
            if !Self::wait(false) {
                return false;
            }
            Self::select(lba, 0x20);
            if !Self::wait(true) {
                return false;
            }
            for i in 0..SECTOR / 2 {
                let w = inw(BASE);
                buf[i * 2] = w as u8;
                buf[i * 2 + 1] = (w >> 8) as u8;
            }
        }
        true
    }

    fn write(&mut self, lba: u32, buf: &[u8; SECTOR]) -> bool {
        if lba >= self.sectors {
            return false;
        }
        unsafe {
            if !Self::wait(false) {
                return false;
            }
            Self::select(lba, 0x30);
            if !Self::wait(true) {
                return false;
            }
            for i in 0..SECTOR / 2 {
                outw(BASE, buf[i * 2] as u16 | (buf[i * 2 + 1] as u16) << 8);
            }
            Self::wait(false)
        }
    }

    fn sync(&mut self) -> bool {
        unsafe {
            if !Self::wait(false) {
                return false;
            }
            outb(BASE + 7, 0xe7); // ATA CACHE FLUSH at commit barriers
            Self::wait(false)
        }
    }

    fn sectors(&self) -> u32 {
        self.sectors
    }
}
