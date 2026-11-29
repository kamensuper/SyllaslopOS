//! The CMOS real-time clock, read through the legacy index/data ports.
use crate::io::{inb, outb};

const INDEX: u16 = 0x70;
const DATA: u16 = 0x71;
const UPDATING: u8 = 0x80;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Time {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Read the wall-clock time as the firmware keeps it (usually UTC in a
/// VM). Returns `None` while the chip is mid-update or reports nonsense.
pub fn now() -> Option<Time> {
    // SAFETY: the CMOS index and data ports belong to the RTC. These are
    // reads of the time and status registers; NMI masking is left as is.
    unsafe {
        let read = |register: u8| {
            outb(INDEX, register);
            inb(DATA)
        };
        if read(0x0a) & UPDATING != 0 {
            return None;
        }
        let second = read(0x00);
        let minute = read(0x02);
        let hour = read(0x04);
        let status_b = read(0x0b);
        let mut time = decode(hour, minute, status_b)?;
        time.second = field(second, status_b & 0x04 != 0).filter(|&s| s < 60)?;
        Some(time)
    }
}

/// One register under the binary (or else BCD) encoding.
fn field(raw: u8, binary: bool) -> Option<u8> {
    if binary {
        Some(raw)
    } else {
        (raw & 0x0f < 10 && raw >> 4 < 10).then(|| (raw >> 4) * 10 + (raw & 0x0f))
    }
}

/// Decode the hour and minute registers under status register B: bit 2
/// selects binary over BCD and bit 1 selects a 24-hour clock. The second
/// is left at zero.
pub fn decode(hour: u8, minute: u8, status_b: u8) -> Option<Time> {
    let binary = status_b & 0x04 != 0;
    let twenty_four = status_b & 0x02 != 0;
    let pm = !twenty_four && hour & 0x80 != 0;
    let mut hour = field(if twenty_four { hour } else { hour & 0x7f }, binary)?;
    let minute = field(minute, binary)?;
    if !twenty_four {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour %= 12;
        if pm {
            hour += 12;
        }
    }
    (hour < 24 && minute < 60).then_some(Time {
        hour,
        minute,
        second: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_bcd_binary_and_twelve_hour_clocks() {
        let time = |hour, minute| {
            Some(Time {
                hour,
                minute,
                second: 0,
            })
        };
        assert_eq!(decode(0x23, 0x59, 0x02), time(23, 59));
        assert_eq!(decode(0x81, 0x05, 0x00), time(13, 5));
        assert_eq!(decode(0x12, 0x00, 0x00), time(0, 0));
        assert_eq!(decode(0x92, 0x30, 0x00), time(12, 30));
        assert_eq!(decode(17, 30, 0x06), time(17, 30));
        assert_eq!(decode(0x1a, 0x00, 0x02), None);
        assert_eq!(decode(0x24, 0x00, 0x02), None);
        assert_eq!(decode(0x00, 0x00, 0x00), None);
        assert_eq!(field(0x59, false), Some(59));
        assert_eq!(field(0x5a, false), None);
        assert_eq!(field(59, true), Some(59));
    }
}
