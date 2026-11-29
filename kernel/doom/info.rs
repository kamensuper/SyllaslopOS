//! What each kind of map object is: its sprite and animation, its size,
//! and how it behaves. Thing numbers and sprite names follow the original
//! game, so any compatible IWAD (Freedoom, shareware or registered) works.

macro_rules! sprites {
    ($($name:ident),* $(,)?) => {
        /// Sprite names, indexed by `S`.
        pub const SPRITE_NAMES: &[[u8; 4]] = &[$(four(stringify!($name)),)*];

        #[allow(clippy::upper_case_acronyms)]
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(u16)]
        pub enum S { $($name,)* }
    };
}

const fn four(name: &str) -> [u8; 4] {
    let b = name.as_bytes();
    [b[0], b[1], b[2], b[3]]
}

sprites!(
    PLAY, POSS, SPOS, CPOS, TROO, SARG, SKUL, HEAD, BOSS, BAR1, BEXP, PUFF, BLUD, TFOG, BAL1,
    BAL2, BAL7, CLIP, AMMO, SHEL, SBOX, ROCK, BROK, CELL, CELP, STIM, MEDI, BON1, BON2, ARM1,
    ARM2, SOUL, MEGA, SHOT, MGUN, LAUN, PLAS, BFUG, CSAW, SGN2, BPAK, BKEY, YKEY, RKEY, BSKU,
    YSKU, RSKU, PINV, PSTR, PINS, SUIT, PMAP, PVIS, COLU, CAND, CBRA, TBLU, TGRN, TRED, SMBT,
    SMGT, SMRT, ELEC, COL1, COL2, COL3, COL4, COL5, COL6, CEYE, FSKU, TRE1, TRE2, SMIT, TLMP,
    TLP2, FCAN, POL1, POL2, POL3, POL4, POL5, POL6, GOR1, GOR2, GOR3, GOR4, GOR5, POB1, POB2,
    BRS1, PISG, PISF, SHTG, SHTF, CHGG, CHGF, PUNG,
);

/// Frames per sprite in the lookup table: A to \.
pub const FRAMES: usize = 29;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pickup {
    Clip,
    AmmoBox,
    Shells,
    ShellBox,
    Rocket,
    RocketBox,
    Cell,
    CellPack,
    Stimpack,
    Medikit,
    HealthBonus,
    ArmorBonus,
    GreenArmor,
    BlueArmor,
    Soulsphere,
    Megasphere,
    Shotgun,
    Chaingun,
    Launcher,
    Plasma,
    Bfg,
    Chainsaw,
    SuperShotgun,
    Backpack,
    Key(u8),
    Invulnerability,
    Berserk,
    Invisibility,
    Suit,
    Map,
    Goggles,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    Decoration,
    Obstacle,
    Item(Pickup),
    Monster(u8),
    Barrel,
}

pub struct ThingType {
    pub number: u16,
    pub sprite: S,
    /// The frame letters of its idle animation, cycled every `tics`.
    pub frames: &'static [u8],
    pub tics: u8,
    pub bright: bool,
    pub radius: i32,
    pub height: i32,
    pub class: Class,
    pub hanging: bool,
}

const fn t(number: u16, sprite: S, frames: &'static [u8], radius: i32, class: Class) -> ThingType {
    ThingType {
        number,
        sprite,
        frames,
        tics: 6,
        bright: false,
        radius,
        height: 16,
        class,
        hanging: false,
    }
}

const fn lit(mut thing: ThingType) -> ThingType {
    thing.bright = true;
    thing
}

const fn tall(mut thing: ThingType, height: i32) -> ThingType {
    thing.height = height;
    thing
}

const fn hang(mut thing: ThingType) -> ThingType {
    thing.hanging = true;
    thing.height = 68;
    thing
}

use Class::{Barrel, Decoration as D, Item as I, Monster as M, Obstacle as O};
use Pickup as P;

pub const ZOMBIEMAN: u8 = 0;
pub const SERGEANT: u8 = 1;
pub const CHAINGUNNER: u8 = 2;
pub const IMP: u8 = 3;
pub const DEMON: u8 = 4;
pub const SPECTRE: u8 = 5;
pub const LOST_SOUL: u8 = 6;
pub const CACODEMON: u8 = 7;
pub const BARON: u8 = 8;

pub const THINGS: &[ThingType] = &[
    tall(t(3004, S::POSS, b"AB", 20, M(ZOMBIEMAN)), 56),
    tall(t(9, S::SPOS, b"AB", 20, M(SERGEANT)), 56),
    tall(t(65, S::CPOS, b"AB", 20, M(CHAINGUNNER)), 56),
    tall(t(3001, S::TROO, b"AB", 20, M(IMP)), 56),
    tall(t(3002, S::SARG, b"AB", 30, M(DEMON)), 56),
    tall(t(58, S::SARG, b"AB", 30, M(SPECTRE)), 56),
    lit(tall(t(3006, S::SKUL, b"AB", 16, M(LOST_SOUL)), 56)),
    tall(t(3005, S::HEAD, b"A", 31, M(CACODEMON)), 56),
    tall(t(3003, S::BOSS, b"AB", 24, M(BARON)), 64),
    tall(t(2035, S::BAR1, b"AB", 10, Barrel), 42),
    t(2007, S::CLIP, b"A", 20, I(P::Clip)),
    t(2048, S::AMMO, b"A", 20, I(P::AmmoBox)),
    t(2008, S::SHEL, b"A", 20, I(P::Shells)),
    t(2049, S::SBOX, b"A", 20, I(P::ShellBox)),
    t(2010, S::ROCK, b"A", 20, I(P::Rocket)),
    t(2046, S::BROK, b"A", 20, I(P::RocketBox)),
    t(2047, S::CELL, b"A", 20, I(P::Cell)),
    t(17, S::CELP, b"A", 20, I(P::CellPack)),
    t(2011, S::STIM, b"A", 20, I(P::Stimpack)),
    t(2012, S::MEDI, b"A", 20, I(P::Medikit)),
    t(2014, S::BON1, b"ABCDCB", 20, I(P::HealthBonus)),
    t(2015, S::BON2, b"ABCDCB", 20, I(P::ArmorBonus)),
    t(2018, S::ARM1, b"AB", 20, I(P::GreenArmor)),
    lit(t(2019, S::ARM2, b"AB", 20, I(P::BlueArmor))),
    lit(t(2013, S::SOUL, b"ABCDCB", 20, I(P::Soulsphere))),
    lit(t(83, S::MEGA, b"ABCD", 20, I(P::Megasphere))),
    t(2001, S::SHOT, b"A", 20, I(P::Shotgun)),
    t(2002, S::MGUN, b"A", 20, I(P::Chaingun)),
    t(2003, S::LAUN, b"A", 20, I(P::Launcher)),
    t(2004, S::PLAS, b"A", 20, I(P::Plasma)),
    t(2006, S::BFUG, b"A", 20, I(P::Bfg)),
    t(2005, S::CSAW, b"A", 20, I(P::Chainsaw)),
    t(82, S::SGN2, b"A", 20, I(P::SuperShotgun)),
    t(8, S::BPAK, b"A", 20, I(P::Backpack)),
    lit(t(5, S::BKEY, b"AB", 20, I(P::Key(0)))),
    lit(t(6, S::YKEY, b"AB", 20, I(P::Key(1)))),
    lit(t(13, S::RKEY, b"AB", 20, I(P::Key(2)))),
    lit(t(40, S::BSKU, b"AB", 20, I(P::Key(3)))),
    lit(t(39, S::YSKU, b"AB", 20, I(P::Key(4)))),
    lit(t(38, S::RSKU, b"AB", 20, I(P::Key(5)))),
    lit(t(2022, S::PINV, b"ABCD", 20, I(P::Invulnerability))),
    lit(t(2023, S::PSTR, b"A", 20, I(P::Berserk))),
    lit(t(2024, S::PINS, b"ABCD", 20, I(P::Invisibility))),
    lit(t(2025, S::SUIT, b"A", 20, I(P::Suit))),
    lit(t(2026, S::PMAP, b"ABCDCB", 20, I(P::Map))),
    lit(t(2045, S::PVIS, b"AB", 20, I(P::Goggles))),
    lit(t(2028, S::COLU, b"A", 16, O)),
    lit(t(34, S::CAND, b"A", 20, D)),
    lit(t(35, S::CBRA, b"A", 16, O)),
    lit(t(44, S::TBLU, b"ABCD", 16, O)),
    lit(t(45, S::TGRN, b"ABCD", 16, O)),
    lit(t(46, S::TRED, b"ABCD", 16, O)),
    lit(t(55, S::SMBT, b"ABCD", 16, O)),
    lit(t(56, S::SMGT, b"ABCD", 16, O)),
    lit(t(57, S::SMRT, b"ABCD", 16, O)),
    t(48, S::ELEC, b"A", 16, O),
    t(30, S::COL1, b"A", 16, O),
    t(31, S::COL2, b"A", 16, O),
    t(32, S::COL3, b"A", 16, O),
    t(33, S::COL4, b"A", 16, O),
    t(36, S::COL5, b"AB", 16, O),
    t(37, S::COL6, b"A", 16, O),
    lit(t(41, S::CEYE, b"ABCB", 16, O)),
    lit(t(42, S::FSKU, b"ABC", 16, O)),
    t(43, S::TRE1, b"A", 16, O),
    t(54, S::TRE2, b"A", 32, O),
    t(47, S::SMIT, b"A", 16, O),
    lit(t(85, S::TLMP, b"ABCD", 16, O)),
    lit(t(86, S::TLP2, b"ABCD", 16, O)),
    lit(t(70, S::FCAN, b"ABC", 10, O)),
    t(24, S::POL5, b"A", 20, D),
    t(25, S::POL1, b"A", 16, O),
    t(26, S::POL6, b"AB", 16, O),
    t(27, S::POL4, b"A", 16, O),
    t(28, S::POL2, b"A", 16, O),
    t(29, S::POL3, b"AB", 16, O),
    t(10, S::PLAY, b"W", 20, D),
    t(12, S::PLAY, b"W", 20, D),
    t(15, S::PLAY, b"N", 20, D),
    t(18, S::POSS, b"L", 20, D),
    t(19, S::SPOS, b"L", 20, D),
    t(20, S::TROO, b"M", 20, D),
    t(21, S::SARG, b"N", 20, D),
    t(22, S::HEAD, b"L", 20, D),
    hang(t(49, S::GOR1, b"ABCB", 16, O)),
    hang(t(50, S::GOR2, b"A", 16, O)),
    hang(t(51, S::GOR3, b"A", 16, O)),
    hang(t(52, S::GOR4, b"A", 16, O)),
    hang(t(53, S::GOR5, b"A", 16, O)),
    hang(t(59, S::GOR2, b"A", 20, D)),
    hang(t(60, S::GOR4, b"A", 20, D)),
    hang(t(61, S::GOR3, b"A", 20, D)),
    hang(t(62, S::GOR5, b"A", 20, D)),
    hang(t(63, S::GOR1, b"ABCB", 20, D)),
    t(79, S::POB1, b"A", 20, D),
    t(80, S::POB2, b"A", 20, D),
    t(81, S::BRS1, b"A", 20, D),
];

pub fn thing_type(number: u16) -> Option<usize> {
    THINGS.iter().position(|thing| thing.number == number)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attack {
    /// Hitscan bullets, each 3 to 15 damage.
    Bullets(u8),
    /// A melee strike up to `max` damage.
    Melee(i32),
    /// A fireball: projectile sprite, its speed and damage multiplier.
    Missile(S, i32, i32),
    /// A lost soul's charge.
    Charge,
}

pub struct MonsterType {
    pub health: i32,
    pub speed: i32,
    pub pain_chance: i32,
    pub walk: &'static [u8],
    pub attack_frames: &'static [u8],
    /// Index in `attack_frames` on which the attack lands.
    pub fire: usize,
    pub attack: Attack,
    /// Melee reach as well, for monsters with both.
    pub melee: Option<i32>,
    pub pain: u8,
    pub death: &'static [u8],
    pub vanish: bool,
    pub float: bool,
    pub fuzzy: bool,
}

pub static MONSTERS: [MonsterType; 9] = [
    MonsterType {
        health: 20,
        speed: 8,
        pain_chance: 200,
        walk: b"ABCD",
        attack_frames: b"EFE",
        fire: 1,
        attack: Attack::Bullets(1),
        melee: None,
        pain: b'G',
        death: b"HIJKL",
        vanish: false,
        float: false,
        fuzzy: false,
    },
    MonsterType {
        health: 30,
        speed: 8,
        pain_chance: 170,
        walk: b"ABCD",
        attack_frames: b"EFE",
        fire: 1,
        attack: Attack::Bullets(3),
        melee: None,
        pain: b'G',
        death: b"HIJKL",
        vanish: false,
        float: false,
        fuzzy: false,
    },
    MonsterType {
        health: 70,
        speed: 8,
        pain_chance: 170,
        walk: b"ABCD",
        attack_frames: b"EFEF",
        fire: 1,
        attack: Attack::Bullets(1),
        melee: None,
        pain: b'G',
        death: b"HIJKLMN",
        vanish: false,
        float: false,
        fuzzy: false,
    },
    MonsterType {
        health: 60,
        speed: 8,
        pain_chance: 200,
        walk: b"ABCD",
        attack_frames: b"EFG",
        fire: 2,
        attack: Attack::Missile(S::BAL1, 10, 3),
        melee: Some(3),
        pain: b'H',
        death: b"IJKLM",
        vanish: false,
        float: false,
        fuzzy: false,
    },
    MonsterType {
        health: 150,
        speed: 10,
        pain_chance: 180,
        walk: b"ABCD",
        attack_frames: b"EFG",
        fire: 1,
        attack: Attack::Melee(4),
        melee: None,
        pain: b'H',
        death: b"IJKLMN",
        vanish: false,
        float: false,
        fuzzy: false,
    },
    MonsterType {
        health: 150,
        speed: 10,
        pain_chance: 180,
        walk: b"ABCD",
        attack_frames: b"EFG",
        fire: 1,
        attack: Attack::Melee(4),
        melee: None,
        pain: b'H',
        death: b"IJKLMN",
        vanish: false,
        float: false,
        fuzzy: true,
    },
    MonsterType {
        health: 100,
        speed: 8,
        pain_chance: 256,
        walk: b"AB",
        attack_frames: b"CDCD",
        fire: 0,
        attack: Attack::Charge,
        melee: None,
        pain: b'E',
        death: b"FGHIJK",
        vanish: true,
        float: true,
        fuzzy: false,
    },
    MonsterType {
        health: 400,
        speed: 8,
        pain_chance: 128,
        walk: b"A",
        attack_frames: b"BCD",
        fire: 2,
        attack: Attack::Missile(S::BAL2, 10, 5),
        melee: Some(10),
        pain: b'E',
        death: b"GHIJKL",
        vanish: false,
        float: true,
        fuzzy: false,
    },
    MonsterType {
        health: 1000,
        speed: 8,
        pain_chance: 50,
        walk: b"ABCD",
        attack_frames: b"EFG",
        fire: 2,
        attack: Attack::Missile(S::BAL7, 15, 8),
        melee: Some(10),
        pain: b'H',
        death: b"IJKLMNO",
        vanish: false,
        float: false,
        fuzzy: false,
    },
];

/// One step of a weapon's firing sequence.
#[derive(Clone, Copy)]
pub struct Step {
    pub frame: u8,
    pub tics: u8,
    pub fire: bool,
    /// The muzzle flash frame shown with this step, if any.
    pub flash: Option<u8>,
}

const fn step(frame: u8, tics: u8) -> Step {
    Step {
        frame,
        tics,
        fire: false,
        flash: None,
    }
}

const fn shot(frame: u8, tics: u8, flash: Option<u8>) -> Step {
    Step {
        frame,
        tics,
        fire: true,
        flash,
    }
}

pub struct WeaponType {
    pub name: &'static str,
    pub sprite: S,
    pub flash: S,
    /// Index into the ammo table, or `None` for the fist.
    pub ammo: Option<usize>,
    pub ready: u8,
    pub steps: &'static [Step],
    pub pellets: u32,
    pub spread: u32,
}

pub const FIST: usize = 0;
pub const PISTOL: usize = 1;
pub const SHOTGUN: usize = 2;
pub const CHAINGUN: usize = 3;
pub const BULLETS: usize = 0;
pub const SHELLS: usize = 1;
pub const ROCKETS: usize = 2;
pub const CELLS: usize = 3;

pub static WEAPONS: [WeaponType; 4] = [
    WeaponType {
        name: "fist",
        sprite: S::PUNG,
        flash: S::PUNG,
        ammo: None,
        ready: b'A',
        steps: &[step(b'B', 4), shot(b'C', 4, None), step(b'D', 5), step(b'C', 4), step(b'B', 5)],
        pellets: 1,
        spread: 0,
    },
    WeaponType {
        name: "pistol",
        sprite: S::PISG,
        flash: S::PISF,
        ammo: Some(BULLETS),
        ready: b'A',
        steps: &[step(b'A', 4), shot(b'B', 6, Some(b'A')), step(b'C', 4), step(b'B', 5)],
        pellets: 1,
        spread: 0x0080_0000,
    },
    WeaponType {
        name: "shotgun",
        sprite: S::SHTG,
        flash: S::SHTF,
        ammo: Some(SHELLS),
        ready: b'A',
        steps: &[
            step(b'A', 3),
            shot(b'A', 7, Some(b'A')),
            step(b'B', 5),
            step(b'C', 5),
            step(b'D', 4),
            step(b'C', 5),
            step(b'B', 5),
            step(b'A', 3),
            step(b'A', 7),
        ],
        pellets: 7,
        spread: 0x0400_0000,
    },
    WeaponType {
        name: "chaingun",
        sprite: S::CHGG,
        flash: S::CHGF,
        ammo: Some(BULLETS),
        ready: b'A',
        steps: &[shot(b'A', 4, Some(b'A')), shot(b'B', 4, Some(b'B'))],
        pellets: 1,
        spread: 0x0100_0000,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_consistent() {
        assert_eq!(SPRITE_NAMES[S::POSS as usize], *b"POSS");
        assert_eq!(SPRITE_NAMES[S::PUNG as usize], *b"PUNG");
        assert_eq!(SPRITE_NAMES.len(), S::PUNG as usize + 1);
        for (index, thing) in THINGS.iter().enumerate() {
            assert_eq!(thing_type(thing.number), Some(index), "{}", thing.number);
            assert!(thing.frames.iter().all(|&f| (b'A'..b'A' + FRAMES as u8).contains(&f)));
            if let Class::Monster(m) = thing.class {
                let monster = &MONSTERS[m as usize];
                assert!(monster.fire < monster.attack_frames.len());
            }
        }
    }
}
