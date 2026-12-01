//! Fixed-point arithmetic, binary angles and the trigonometry tables the
//! engine runs on. The kernel target has no hardware floating point, so,
//! as in the original game, positions are 16.16 fixed point and angles are
//! 32-bit fractions of a turn.

pub type Fixed = i32;
pub const FRAC: u32 = 16;
pub const UNIT: Fixed = 1 << FRAC;

pub type Angle = u32;
pub const ANG45: Angle = 0x2000_0000;
pub const ANG90: Angle = 0x4000_0000;
pub const ANG180: Angle = 0x8000_0000;

/// Entries in one turn of the fine sine table.
pub const FINE: usize = 8192;
const FINE_SHIFT: u32 = 19;
const QUARTER: usize = FINE / 4;
/// pi scaled by 2^30.
const PI_30: i64 = 3_373_259_426;

pub fn mul(a: Fixed, b: Fixed) -> Fixed {
    ((i64::from(a) * i64::from(b)) >> FRAC) as Fixed
}

pub fn div(a: Fixed, b: Fixed) -> Fixed {
    if b == 0 || (a.unsigned_abs() >> 14) >= b.unsigned_abs() {
        return if (a ^ b) < 0 { i32::MIN } else { i32::MAX };
    }
    ((i64::from(a) << FRAC) / i64::from(b)) as Fixed
}

/// sin(x) for x in [0, pi/2], both scaled by 2^30, by its Taylor series.
const fn taylor(x: i64) -> i64 {
    let mut sum = x;
    let mut term = x;
    let mut n = 1;
    while n < 12 {
        term = (term * x) >> 30;
        term = (term * x) >> 30;
        term = -term / ((2 * n) * (2 * n + 1));
        sum += term;
        n += 1;
    }
    sum
}

const fn build_sine() -> [Fixed; FINE + QUARTER] {
    let mut table = [0; FINE + QUARTER];
    let mut i = 0;
    while i < FINE + QUARTER {
        let a = i % FINE;
        let j = a % QUARTER;
        let mirrored = if (a / QUARTER) % 2 == 1 { QUARTER - 1 - j } else { j };
        let x = (2 * mirrored as i64 + 1) * PI_30 / (4 * QUARTER as i64);
        let value = (taylor(x) >> 14) as Fixed;
        table[i] = if a >= FINE / 2 { -value } else { value };
        i += 1;
    }
    table
}

/// sin((i + 0.5) * 2pi / FINE) in 16.16, with a quarter turn appended so
/// that cosines index the same table.
static SINE: [Fixed; FINE + QUARTER] = build_sine();

/// atan(i / 2048) as a binary angle, for i in 0..=2048, found by searching
/// the sine table for the first angle whose tangent reaches i / 2048.
const fn build_tangents() -> [Angle; 2049] {
    let sine = build_sine();
    let mut table = [0; 2049];
    let mut i = 0;
    while i <= 2048 {
        let (mut low, mut high) = (0usize, QUARTER / 2);
        while low < high {
            let mid = (low + high) / 2;
            let s = sine[mid] as i64;
            let c = sine[mid + QUARTER] as i64;
            if s * 2048 >= i as i64 * c {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        table[i] = (low as u32) << FINE_SHIFT;
        i += 1;
    }
    table
}

static TANGENTS: [Angle; 2049] = build_tangents();

pub fn sine(angle: Angle) -> Fixed {
    SINE[(angle >> FINE_SHIFT) as usize]
}

pub fn cosine(angle: Angle) -> Fixed {
    SINE[(angle >> FINE_SHIFT) as usize + QUARTER]
}

/// The binary angle of the vector (dx, dy), measured counterclockwise from
/// the positive x axis. Any common scale works.
pub fn point_to_angle(dx: i64, dy: i64) -> Angle {
    if dx == 0 && dy == 0 {
        return 0;
    }
    let (ax, ay) = (dx.abs(), dy.abs());
    let (small, large) = if ax >= ay { (ay, ax) } else { (ax, ay) };
    let base = TANGENTS[((small << 11) / large).clamp(0, 2048) as usize];
    let first = if ax >= ay { base } else { ANG90.wrapping_sub(base) };
    match (dx >= 0, dy >= 0) {
        (true, true) => first,
        (false, true) => ANG180.wrapping_sub(first),
        (false, false) => ANG180.wrapping_add(first),
        (true, false) => 0u32.wrapping_sub(first),
    }
}

/// The original's cheap distance estimate.
pub fn approx_distance(dx: Fixed, dy: Fixed) -> Fixed {
    let (dx, dy) = (dx.unsigned_abs(), dy.unsigned_abs());
    let d = dx + dy - (dx.min(dy) >> 1);
    d.min(i32::MAX as u32) as Fixed
}

pub fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// A small xorshift generator; the game needs no more than that.
#[derive(Clone, Copy)]
pub struct Rng(u32);

impl Rng {
    pub const fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x2545_f491 } else { seed })
    }

    pub fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// A value in 0..n.
    pub fn below(&mut self, n: u32) -> u32 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }

    /// A byte, like the original's random table.
    pub fn byte(&mut self) -> i32 {
        (self.next() >> 24) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sines_and_cosines_follow_the_unit_circle() {
        assert!((sine(0) - 25).abs() <= 2);
        assert!((sine(ANG90) - UNIT).abs() <= 2);
        assert!((cosine(0) - UNIT).abs() <= 2);
        assert!((sine(ANG180) + 25).abs() <= 2);
        assert!((cosine(ANG180) + UNIT).abs() <= 2);
        // The table samples the middle of each step, so ANG45 reads
        // sin(pi/4 + pi/8192) = 0.70738, not sin(pi/4).
        assert!((sine(ANG45) - 46358).abs() <= 8);
        for step in 0..64u32 {
            let a = step.wrapping_mul(0x0400_0000);
            let (s, c) = (i64::from(sine(a)), i64::from(cosine(a)));
            let r = s * s + c * c;
            assert!((r - (1i64 << 32)).abs() < (1i64 << 32) / 2000, "{step}");
        }
    }

    #[test]
    fn angles_point_the_right_way() {
        let close = |a: Angle, b: Angle| (a.wrapping_sub(b) as i32).unsigned_abs() < 0x0010_0000;
        assert!(close(point_to_angle(10, 0), 0));
        assert!(close(point_to_angle(0, 10), ANG90));
        assert!(close(point_to_angle(-10, 0), ANG180));
        assert!(close(point_to_angle(0, -10), ANG90.wrapping_mul(3)));
        assert!(close(point_to_angle(10, 10), ANG45));
        assert!(close(point_to_angle(-10, -10), ANG180 + ANG45));
        assert_eq!(div(UNIT, 2 * UNIT), UNIT / 2);
        assert_eq!(mul(3 * UNIT, UNIT / 2), 3 * UNIT / 2);
        assert_eq!(isqrt(1 << 20), 1024);
    }
}
