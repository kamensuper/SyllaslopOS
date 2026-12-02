//! Wall-clock time, in one place.
//!
//! The CMOS clock is read once to anchor the time (as UNIX seconds, which
//! is how a VM keeps it: UTC), then the calibrated TSC (`timer::now_ms`)
//! carries it forward, so seconds tick evenly without re-reading CMOS.
//! Every minute the RTC is consulted again and the anchor is moved only if
//! the two have drifted two seconds or more apart (the TSC calibration is
//! only good to a fraction of a percent). `set` (internet time) records a
//! correction against the RTC so later re-anchoring keeps it.
//!
//! Local time is UTC plus a fixed offset in minutes, chosen in the desktop
//! preferences. There are no daylight-saving rules: a zone that changes
//! offset in summer shows the wrong hour for part of the year.

/// UTC+3, Moscow (no daylight saving since 2014).
pub const DEFAULT_OFFSET: i32 = 180;
/// Offsets go from UTC-12:00 to UTC+14:00 in 15-minute steps.
pub const MIN_OFFSET: i32 = -12 * 60;
pub const MAX_OFFSET: i32 = 14 * 60;

pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
pub const WEEKDAYS_LONG: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
pub const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
pub const MONTHS_LONG: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];

/// A broken-down local date and time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DateTime {
    pub year: i32,
    /// 1..=12
    pub month: u8,
    /// 1..=31
    pub day: u8,
    /// 0 = Monday .. 6 = Sunday
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// Minutes east of UTC this was computed for.
    pub offset: i32,
}

pub fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn month_len(year: i32, month: u8) -> u8 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's
/// days_from_civil).
pub fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let (m, d) = (i64::from(month), i64::from(day));
    let y = i64::from(year) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date `days` after 1970-01-01: (year, month, day).
pub fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    (year, month, day)
}

/// 0 = Monday. 1970-01-01 was a Thursday.
pub fn weekday(days: i64) -> u8 {
    (days + 3).rem_euclid(7) as u8
}

/// The local date and time `offset` minutes east of UTC at UNIX second `unix`.
pub fn at(unix: i64, offset: i32) -> DateTime {
    let local = unix + i64::from(offset) * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    DateTime {
        year,
        month,
        day,
        weekday: weekday(days),
        hour: (secs / 3600) as u8,
        minute: (secs / 60 % 60) as u8,
        second: (secs % 60) as u8,
        offset,
    }
}

/// The UNIX second a local DateTime stands for.
pub fn unix_of(t: &DateTime) -> i64 {
    days_from_civil(t.year, t.month, t.day) * 86_400
        + i64::from(t.hour) * 3600
        + i64::from(t.minute) * 60
        + i64::from(t.second)
        - i64::from(t.offset) * 60
}

/// World clocks shown by the Clock app: (name, fixed offset in minutes).
/// London is shown at UTC+0 all year: no summer time.
pub const WORLD: [(&str, i32); 3] = [("UTC", 0), ("London", 0), ("Tokyo", 9 * 60)];

/// Keep an offset inside UTC-12..UTC+14 and on a 15-minute step.
pub fn clamp_offset(offset: i32) -> i32 {
    (offset.clamp(MIN_OFFSET, MAX_OFFSET) / 15) * 15
}

/// Writes into a byte buffer; extra text is dropped.
pub struct Out<'a> {
    buf: &'a mut [u8],
    pub len: usize,
}

impl<'a> Out<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    pub fn text(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl core::fmt::Write for Out<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// "13:05", "13:05:09", "1:05 PM" or "1:05:09 PM".
pub fn write_time(out: &mut impl core::fmt::Write, t: &DateTime, hour12: bool, seconds: bool) -> core::fmt::Result {
    if hour12 {
        let h = match t.hour % 12 {
            0 => 12,
            h => h,
        };
        write!(out, "{h}:{:02}", t.minute)?;
    } else {
        write!(out, "{:02}:{:02}", t.hour, t.minute)?;
    }
    if seconds {
        write!(out, ":{:02}", t.second)?;
    }
    if hour12 {
        out.write_str(if t.hour < 12 { " AM" } else { " PM" })?;
    }
    Ok(())
}

/// "Tue 1 Dec".
pub fn write_short_date(out: &mut impl core::fmt::Write, t: &DateTime) -> core::fmt::Result {
    write!(out, "{} {} {}", WEEKDAYS[t.weekday as usize % 7], t.day, MONTHS[(t.month as usize + 11) % 12])
}

/// "Tuesday, 1 December 2026".
pub fn write_long_date(out: &mut impl core::fmt::Write, t: &DateTime) -> core::fmt::Result {
    write!(
        out,
        "{}, {} {} {}",
        WEEKDAYS_LONG[t.weekday as usize % 7],
        t.day,
        MONTHS_LONG[(t.month as usize + 11) % 12],
        t.year
    )
}

/// "UTC", "UTC+3", "UTC-3:30", "UTC+5:45".
pub fn write_zone(out: &mut impl core::fmt::Write, offset: i32) -> core::fmt::Result {
    if offset == 0 {
        return out.write_str("UTC");
    }
    let sign = if offset < 0 { '-' } else { '+' };
    let (h, m) = (offset.abs() / 60, offset.abs() % 60);
    if m == 0 {
        write!(out, "UTC{sign}{h}")
    } else {
        write!(out, "UTC{sign}{h}:{m:02}")
    }
}

/// The wall clock's state, kept apart from the hardware so it can be tested.
#[derive(Clone, Copy, Debug, Default)]
pub struct WallClock {
    /// (UNIX seconds, milliseconds of `timer::now_ms`) at the last anchor.
    anchor: Option<(i64, u64)>,
    /// Seconds to add to the RTC (set by `set`, e.g. from internet time).
    correction: i64,
    /// When the RTC was last compared.
    checked_ms: u64,
    /// When `set` was last called, if ever (milliseconds).
    pub synced_ms: Option<u64>,
    /// Why the last internet sync failed, if it did.
    pub sync_error: Option<&'static str>,
    /// For the serial log: how far the last `set` moved the clock, or why
    /// a sync failed. Taken once.
    pub report: Option<Result<i64, &'static str>>,
}

impl WallClock {
    pub const fn new() -> Self {
        Self { anchor: None, correction: 0, checked_ms: 0, synced_ms: None, sync_error: None, report: None }
    }

    /// The time at `now_ms`, given a fresh RTC reading (UNIX seconds) when
    /// one is available. Re-anchors on first use and when the RTC (plus the
    /// correction) and the TSC disagree by two seconds or more.
    pub fn read(&mut self, now_ms: u64, rtc: impl FnOnce() -> Option<i64>) -> Option<i64> {
        let due = self.anchor.is_none() || now_ms.saturating_sub(self.checked_ms) >= 60_000;
        if due {
            self.checked_ms = now_ms;
            if let Some(hardware) = rtc() {
                let wanted = hardware + self.correction;
                let drift = self.at(now_ms).map_or(i64::MAX, |t| (t - wanted).abs());
                if drift >= 2 {
                    self.anchor = Some((wanted, now_ms));
                }
            }
        }
        self.at(now_ms)
    }

    fn at(&self, now_ms: u64) -> Option<i64> {
        let (unix, ms) = self.anchor?;
        Some(unix + (now_ms.saturating_sub(ms) / 1000) as i64)
    }

    /// The correct time is `unix` right now (`now_ms`); `rtc` is what the
    /// hardware clock says now, if readable.
    pub fn set(&mut self, unix: i64, now_ms: u64, rtc: Option<i64>) {
        let moved = self.at(now_ms).map_or(0, |was| unix - was);
        self.report = Some(Ok(moved));
        self.sync_error = None;
        self.anchor = Some((unix, now_ms));
        self.checked_ms = now_ms;
        if let Some(hardware) = rtc {
            self.correction = unix - hardware;
        }
        self.synced_ms = Some(now_ms);
    }

    pub fn correction(&self) -> i64 {
        self.correction
    }
}

#[cfg(target_os = "none")]
mod global {
    use super::WallClock;
    use core::cell::UnsafeCell;

    struct Cell(UnsafeCell<WallClock>);
    // SAFETY: only the single desktop thread reads and sets the clock.
    unsafe impl Sync for Cell {}
    static CLOCK: Cell = Cell(UnsafeCell::new(WallClock::new()));

    pub fn with<T>(f: impl FnOnce(&mut WallClock) -> T) -> T {
        // SAFETY: as above; no call re-enters.
        f(unsafe { &mut *CLOCK.0.get() })
    }
}

#[cfg(not(target_os = "none"))]
mod global {
    use super::WallClock;
    std::thread_local! {
        static CLOCK: core::cell::Cell<WallClock> = const { core::cell::Cell::new(WallClock::new()) };
    }

    pub fn with<T>(f: impl FnOnce(&mut WallClock) -> T) -> T {
        CLOCK.with(|cell| {
            let mut clock = cell.get();
            let result = f(&mut clock);
            cell.set(clock);
            result
        })
    }
}

fn millis() -> u64 {
    crate::timer::now_ms().unwrap_or(0)
}

#[cfg(target_os = "none")]
fn hardware() -> Option<i64> {
    crate::rtc::unix_now()
}

#[cfg(not(target_os = "none"))]
fn hardware() -> Option<i64> {
    None
}

/// UNIX seconds now (UTC), or None if the clock cannot be read yet.
pub fn now() -> Option<i64> {
    let ms = millis();
    global::with(|clock| clock.read(ms, hardware))
}

/// The local date and time now, `offset` minutes east of UTC.
pub fn local(offset: i32) -> Option<DateTime> {
    now().map(|unix| at(unix, offset))
}

/// Set the clock to `unix` (e.g. from internet time).
pub fn set(unix: i64) {
    let ms = millis();
    let rtc = hardware();
    global::with(|clock| clock.set(unix, ms, rtc));
}

/// Ask the internet time server and set the clock. Waits a few seconds at
/// worst (DHCP the first time, DNS, then one UDP exchange).
pub fn sync() -> Result<i64, &'static str> {
    settle(crate::net::sync_time())
}

/// Record a sync's result: set the clock, or keep the problem.
fn settle(result: Result<i64, &'static str>) -> Result<i64, &'static str> {
    match result {
        Ok(unix) => {
            set(unix);
            Ok(unix)
        }
        Err(problem) => {
            global::with(|clock| {
                clock.sync_error = Some(problem);
                clock.report = Some(Err(problem));
            });
            Err(problem)
        }
    }
}

/// Sync once per boot, the first time this is called (after the network
/// has worked). Later calls do nothing.
pub fn sync_once() {
    let first = global::with(|clock| {
        let first = clock.synced_ms.is_none() && clock.sync_error.is_none();
        if first {
            clock.sync_error = Some("Syncing...");
        }
        first
    });
    if first {
        start_sync();
    }
}

/// Terminals (bit per window) waiting for the background sync's result.
static WAITERS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Start syncing in the background (the desktop): DHCP, DNS and SNTP run a
/// slice per frame from `pump`, so no window waits. Nothing happens if a
/// sync already runs.
pub fn start_sync() {
    if let Err(problem) = crate::net::time_begin() {
        let _ = settle(Err(problem));
    }
}

/// Terminal window `owner` wants the result of the running sync.
pub fn wait_for_sync(owner: u8) {
    WAITERS.fetch_or(1 << owner.min(31), core::sync::atomic::Ordering::Relaxed);
}

pub fn syncing() -> bool {
    crate::net::time_busy()
}

/// Advance the background sync: Some(result) once it ends (the clock is
/// already set), with the Terminals that asked for it.
pub fn pump() -> Option<(Result<i64, &'static str>, u32)> {
    let result = crate::net::time_step(crate::net::STEP_BUDGET)?;
    let waiters = WAITERS.swap(0, core::sync::atomic::Ordering::Relaxed);
    Some((settle(result), waiters))
}

/// Why the last sync failed, if it did.
pub fn sync_error() -> Option<&'static str> {
    global::with(|clock| clock.sync_error)
}

/// The last sync's result for the serial log, once.
pub fn take_report() -> Option<Result<i64, &'static str>> {
    global::with(|clock| clock.report.take())
}

/// Milliseconds since the clock was last set from outside, if ever.
pub fn since_sync() -> Option<u64> {
    let ms = millis();
    global::with(|clock| clock.synced_ms.map(|at| ms.saturating_sub(at)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String;

    fn text(f: impl FnOnce(&mut String) -> core::fmt::Result) -> String {
        let mut s = String::new();
        f(&mut s).unwrap();
        s
    }

    #[test]
    fn calendar_round_trips_and_knows_leap_years() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        for days in (-800_000..800_000).step_by(997) {
            let (y, m, d) = civil_from_days(days);
            assert!(d >= 1 && d <= month_len(y, m));
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert!(is_leap(2000) && is_leap(2024) && !is_leap(1900) && !is_leap(2026));
        assert_eq!(month_len(2024, 2), 29);
        assert_eq!(month_len(2026, 2), 28);
        assert_eq!(month_len(2026, 12), 31);
        assert_eq!(month_len(2026, 11), 30);
    }

    #[test]
    fn local_time_in_moscow_and_elsewhere() {
        // 2026-12-01 08:58:00 UTC, the moment in the photo of the Dock.
        let unix = days_from_civil(2026, 12, 1) * 86_400 + 8 * 3600 + 58 * 60;
        let moscow = at(unix, DEFAULT_OFFSET);
        assert_eq!((moscow.year, moscow.month, moscow.day, moscow.hour, moscow.minute), (2026, 12, 1, 11, 58));
        assert_eq!(WEEKDAYS[moscow.weekday as usize], "Tue");
        let utc = at(unix, 0);
        assert_eq!((utc.hour, utc.minute), (8, 58));
        // Across midnight and with half-hour zones.
        let late = at(days_from_civil(2026, 12, 31) * 86_400 + 23 * 3600, 180);
        assert_eq!((late.year, late.month, late.day, late.hour), (2027, 1, 1, 2));
        let kolkata = at(unix, 330);
        assert_eq!((kolkata.hour, kolkata.minute), (14, 28));
        let newfoundland = at(unix, -210);
        assert_eq!((newfoundland.day, newfoundland.hour, newfoundland.minute), (1, 5, 28));
        assert_eq!(clamp_offset(900), MAX_OFFSET);
        assert_eq!(clamp_offset(-800), MIN_OFFSET);
        assert_eq!(clamp_offset(187), 180);
        assert_eq!(unix_of(&moscow), unix);
        assert_eq!(unix_of(&kolkata), unix);
        let tokyo = at(unix_of(&moscow), WORLD[2].1);
        assert_eq!((tokyo.hour, tokyo.minute), (17, 58));
    }

    #[test]
    fn formats_times_dates_and_zones() {
        let t = at(days_from_civil(2026, 12, 1) * 86_400 + 13 * 3600 + 5 * 60 + 9, 0);
        assert_eq!(text(|s| write_time(s, &t, false, false)), "13:05");
        assert_eq!(text(|s| write_time(s, &t, false, true)), "13:05:09");
        assert_eq!(text(|s| write_time(s, &t, true, false)), "1:05 PM");
        assert_eq!(text(|s| write_time(s, &t, true, true)), "1:05:09 PM");
        let midnight = at(days_from_civil(2026, 12, 1) * 86_400 + 30 * 60, 0);
        assert_eq!(text(|s| write_time(s, &midnight, true, false)), "12:30 AM");
        assert_eq!(text(|s| write_short_date(s, &t)), "Tue 1 Dec");
        assert_eq!(text(|s| write_long_date(s, &t)), "Tuesday, 1 December 2026");
        assert_eq!(text(|s| write_zone(s, 0)), "UTC");
        assert_eq!(text(|s| write_zone(s, 180)), "UTC+3");
        assert_eq!(text(|s| write_zone(s, -210)), "UTC-3:30");
        assert_eq!(text(|s| write_zone(s, 345)), "UTC+5:45");
        let mut buf = [0u8; 5];
        let mut out = Out::new(&mut buf);
        let _ = write_long_date(&mut out, &t);
        assert_eq!(out.text(), b"Tuesd", "a full buffer truncates instead of failing");
    }

    #[test]
    fn the_wall_clock_ticks_from_the_tsc_and_follows_the_rtc() {
        let mut clock = WallClock::new();
        assert_eq!(clock.read(0, || None), None, "no RTC yet, no time");
        assert_eq!(clock.read(10, || Some(1_000)), Some(1_000));
        // Within the minute the RTC is not read again; the TSC counts.
        assert_eq!(clock.read(2_510, || panic!("RTC read too soon")), Some(1_002));
        // A minute on: RTC agrees within a second, so no jump.
        assert_eq!(clock.read(60_010, || Some(1_060)), Some(1_060));
        // The TSC ran fast: the RTC says 3 s less, so re-anchor.
        assert_eq!(clock.read(120_010, || Some(1_117)), Some(1_117));
        // Internet time says the RTC is 30 s slow; that sticks.
        clock.set(1_200, 200_000, Some(1_170));
        assert_eq!(clock.correction(), 30);
        assert_eq!(clock.read(260_000, || Some(1_230)), Some(1_260));
        assert_eq!(clock.synced_ms, Some(200_000));
        assert_eq!(clock.report, Some(Ok(1_200 - 1_196)), "moved 4 s forward (it read 1 196)");
    }
}
