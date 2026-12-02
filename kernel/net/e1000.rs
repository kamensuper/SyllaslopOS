//! Intel 8254x (e1000) driver, as QEMU emulates by default. Registers are
//! reached through the card's I/O-port window (IOADDR/IODATA), so no MMIO
//! mapping is needed, and the card runs without interrupts: the stack polls
//! the receive ring. Descriptor rings and buffers live in the kernel image,
//! whose physical address is its virtual address minus KERNEL_BASE.

use super::{Nic, Stack, MTU_FRAME};
use crate::paging::KERNEL_BASE;
use core::arch::asm;
use core::cell::UnsafeCell;
use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{AtomicU8, Ordering};

unsafe fn outl(port: u16, value: u32) {
    asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
}

unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    asm!("in eax, dx", in("dx") port, out("eax") value, options(nomem, nostack, preserves_flags));
    value
}

unsafe fn pci_read(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    let address = 0x8000_0000 | (bus as u32) << 16 | (dev as u32) << 11 | (func as u32) << 8 | (offset as u32 & 0xfc);
    outl(0xcf8, address);
    inl(0xcfc)
}

unsafe fn pci_write(bus: u8, dev: u8, func: u8, offset: u8, value: u32) {
    let address = 0x8000_0000 | (bus as u32) << 16 | (dev as u32) << 11 | (func as u32) << 8 | (offset as u32 & 0xfc);
    outl(0xcf8, address);
    outl(0xcfc, value);
}

/// Device IDs of e1000-family cards with an I/O BAR.
const DEVICES: [u16; 6] = [0x100e, 0x100f, 0x1004, 0x1013, 0x1015, 0x107c];

const CTRL: u32 = 0x0000;
const STATUS: u32 = 0x0008;
const IMC: u32 = 0x00d8;
const RCTL: u32 = 0x0100;
const TCTL: u32 = 0x0400;
const TIPG: u32 = 0x0410;
const RDBAL: u32 = 0x2800;
const RDBAH: u32 = 0x2804;
const RDLEN: u32 = 0x2808;
const RDH: u32 = 0x2810;
const RDT: u32 = 0x2818;
const TDBAL: u32 = 0x3800;
const TDBAH: u32 = 0x3804;
const TDLEN: u32 = 0x3808;
const TDH: u32 = 0x3810;
const TDT: u32 = 0x3818;
const MTA: u32 = 0x5200;
const RAL: u32 = 0x5400;
const RAH: u32 = 0x5404;

const RX: usize = 32;
const TX: usize = 8;
const BUF: usize = 2048;

#[derive(Clone, Copy)]
#[repr(C)]
struct Desc {
    addr: u64,
    len: u16,
    /// RX: checksum. TX: CSO and CMD.
    a: u16,
    /// RX: status, errors. TX: status, CSS.
    status: u8,
    b: u8,
    special: u16,
}

#[repr(C, align(128))]
struct Rings {
    rx: [Desc; RX],
    tx: [Desc; TX],
    rx_buf: [[u8; BUF]; RX],
    tx_buf: [[u8; BUF]; TX],
}

pub struct E1000 {
    /// PCI device number on bus 0.
    dev: u8,
    /// The memory-mapped registers (BAR0). QEMU's e1000 leaves the I/O-port
    /// window unimplemented (reads 0), so the driver uses MMIO only.
    regs: *mut u8,
    mac: [u8; 6],
    rings: *mut Rings,
    rx_next: usize,
    tx_next: usize,
}

fn phys<T>(p: *const T) -> u64 {
    p as u64 - KERNEL_BASE
}

impl E1000 {
    unsafe fn write(&self, reg: u32, value: u32) {
        write_volatile(self.regs.add(reg as usize).cast::<u32>(), value);
    }

    unsafe fn read(&self, reg: u32) -> u32 {
        read_volatile(self.regs.add(reg as usize).cast::<u32>())
    }

    /// Find and start the first e1000 on PCI bus 0.
    unsafe fn probe(rings: *mut Rings) -> Option<Self> {
        for dev in 0..32u8 {
            let id = pci_read(0, dev, 0, 0);
            if id & 0xffff != 0x8086 || !DEVICES.contains(&((id >> 16) as u16)) {
                continue;
            }
            // BAR0: the registers, memory-mapped (32- or 64-bit, below 4 GiB).
            let bar = pci_read(0, dev, 0, 0x10);
            if bar & 1 != 0 || (bar >> 1 & 3 == 2 && pci_read(0, dev, 0, 0x14) != 0) {
                continue;
            }
            let regs = crate::graphics::map_device(u64::from(bar & !0xf))?;
            // Enable memory decoding and bus mastering.
            let command = pci_read(0, dev, 0, 0x04);
            pci_write(0, dev, 0, 0x04, (command & 0xffff) | 0x6);
            let mut card = Self {
                dev,
                regs,
                mac: [0; 6],
                rings,
                rx_next: 0,
                tx_next: 0,
            };
            card.start();
            return Some(card);
        }
        None
    }

    unsafe fn start(&mut self) {
        self.write(IMC, 0xffff_ffff);
        self.write(CTRL, self.read(CTRL) | 1 << 26);
        for _ in 0..10_000 {
            crate::io::inb(0x80);
        }
        self.write(IMC, 0xffff_ffff);
        // Set link up, auto speed; clear link and PHY reset.
        let ctrl = self.read(CTRL);
        self.write(CTRL, (ctrl | 1 << 6 | 1 << 5) & !(1 << 3 | 1 << 31 | 1 << 7));
        let low = self.read(RAL);
        let high = self.read(RAH);
        self.mac = [low as u8, (low >> 8) as u8, (low >> 16) as u8, (low >> 24) as u8, high as u8, (high >> 8) as u8];
        self.write(RAH, high | 1 << 31);
        for i in 0..128 {
            self.write(MTA + i * 4, 0);
        }
        let rings = &mut *self.rings;
        for (i, d) in rings.rx.iter_mut().enumerate() {
            *d = Desc { addr: phys(rings.rx_buf[i].as_ptr()), len: 0, a: 0, status: 0, b: 0, special: 0 };
        }
        for (i, d) in rings.tx.iter_mut().enumerate() {
            // Mark every slot done so the first send finds it free.
            *d = Desc { addr: phys(rings.tx_buf[i].as_ptr()), len: 0, a: 0, status: 1, b: 0, special: 0 };
        }
        let rx = phys(rings.rx.as_ptr());
        self.write(RDBAL, rx as u32);
        self.write(RDBAH, (rx >> 32) as u32);
        self.write(RDLEN, (RX * 16) as u32);
        self.write(RDH, 0);
        self.write(RDT, (RX - 1) as u32);
        // Enable, accept broadcast, strip CRC, 2 KiB buffers.
        self.write(RCTL, 1 << 1 | 1 << 15 | 1 << 26);
        let tx = phys(rings.tx.as_ptr());
        self.write(TDBAL, tx as u32);
        self.write(TDBAH, (tx >> 32) as u32);
        self.write(TDLEN, (TX * 16) as u32);
        self.write(TDH, 0);
        self.write(TDT, 0);
        // Enable, pad short packets, standard collision settings.
        self.write(TCTL, 1 << 1 | 1 << 3 | 0x0f << 4 | 0x40 << 12);
        self.write(TIPG, 0x0060_200a);
        for _ in 0..200_000 {
            if self.read(STATUS) & 2 != 0 {
                break;
            }
            crate::io::inb(0x80);
        }
    }
}

impl Nic for E1000 {
    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn send(&mut self, frame: &[u8]) -> bool {
        if frame.len() > BUF {
            return false;
        }
        unsafe {
            let rings = self.rings;
            let slot = self.tx_next;
            let desc = addr_of_mut!((*rings).tx[slot]);
            // Wait for the card to finish with this slot.
            let mut spins = 0;
            while read_volatile(addr_of_mut!((*desc).status)) & 1 == 0 {
                spins += 1;
                if spins > 100_000 {
                    return false;
                }
                crate::io::inb(0x80);
            }
            (*rings).tx_buf[slot][..frame.len()].copy_from_slice(frame);
            write_volatile(addr_of_mut!((*desc).len), frame.len() as u16);
            // EOP | IFCS | RS in the CMD byte (the high byte of `a`).
            write_volatile(addr_of_mut!((*desc).a), (0x01u16 | 0x02 | 0x08) << 8);
            write_volatile(addr_of_mut!((*desc).status), 0);
            self.tx_next = (slot + 1) % TX;
            core::sync::atomic::fence(Ordering::SeqCst);
            self.write(TDT, self.tx_next as u32);
        }
        true
    }

    fn recv(&mut self, buf: &mut [u8]) -> Option<usize> {
        unsafe {
            let rings = self.rings;
            let slot = self.rx_next;
            let desc = addr_of_mut!((*rings).rx[slot]);
            let status = read_volatile(addr_of_mut!((*desc).status));
            if status & 1 == 0 {
                return None;
            }
            core::sync::atomic::fence(Ordering::SeqCst);
            let len = (read_volatile(addr_of_mut!((*desc).len)) as usize).min(buf.len()).min(MTU_FRAME);
            let good = status & 2 != 0;
            buf[..len].copy_from_slice(&(*rings).rx_buf[slot][..len]);
            write_volatile(addr_of_mut!((*desc).status), 0);
            self.rx_next = (slot + 1) % RX;
            self.write(RDT, slot as u32);
            good.then_some(len)
        }
    }

    fn pause(&mut self) {
        unsafe { crate::io::inb(0x80) };
    }

    fn millis(&mut self) -> Option<u64> {
        crate::timer::now_ms()
    }
}

struct Cell(UnsafeCell<(Option<Stack<E1000>>, Rings)>);
// SAFETY: the desktop runs on one CPU with interrupts handled elsewhere;
// STATE serialises access.
unsafe impl Sync for Cell {}

static NET: Cell = Cell(UnsafeCell::new((None, unsafe { core::mem::zeroed() })));
/// 0 unprobed, 1 busy, 2 ready, 3 absent.
static STATE: AtomicU8 = AtomicU8::new(0);

/// Run `f` on the network stack, probing the card on first use.
/// Diagnostics: PCI command, STATUS, RCTL, TCTL, TDH, TDT, RDH, RDT.
pub fn registers() -> Option<[u32; 8]> {
    with_stack(|stack| {
        let card = &stack.nic;
        // SAFETY: register reads through the card's own I/O window.
        unsafe {
            [
                pci_read(0, card.dev, 0, 0x04),
                card.read(STATUS),
                card.read(RCTL),
                card.read(TCTL),
                card.read(TDH),
                card.read(TDT),
                card.read(RDH),
                card.read(RDT),
            ]
        }
    })
}

pub fn with_stack<T>(f: impl FnOnce(&mut Stack<E1000>) -> T) -> Option<T> {
    match STATE.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => unsafe {
            let cell = &mut *NET.0.get();
            let rings = addr_of_mut!(cell.1);
            match E1000::probe(rings) {
                Some(card) => {
                    cell.0 = Some(Stack::new(card));
                    STATE.store(2, Ordering::Release);
                }
                None => {
                    STATE.store(3, Ordering::Release);
                    return None;
                }
            }
        },
        Err(3) | Err(1) => return None,
        Err(_) => {}
    }
    if STATE.compare_exchange(2, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return None;
    }
    // SAFETY: STATE was 2 and is now 1, so this is the only access.
    let result = unsafe { (*NET.0.get()).0.as_mut().map(f) };
    STATE.store(2, Ordering::Release);
    result
}
