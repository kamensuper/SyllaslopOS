//! Line and sector specials: doors, lifts, moving floors and ceilings,
//! stairs, switches, teleporters, exits and light effects.

use super::fixed::{Fixed, UNIT};
use super::gfx::{Gfx, NONE};
use super::level::{Level, SECRET};
use super::play::{Button, Mover, Sim, State, MAX_MOVERS, PLAYER_HEIGHT, SHOOTABLE, SOLID, TELEPORT};

const DOOR_SPEED: Fixed = 2 * UNIT;
const BLAZE_SPEED: Fixed = 8 * UNIT;
const DOOR_WAIT: i16 = 150;
const LIFT_SPEED: Fixed = 4 * UNIT;
const LIFT_WAIT: i16 = 105;
const FLOOR_SPEED: Fixed = UNIT;
const TURBO_SPEED: Fixed = 4 * UNIT;
const BUTTON_TIME: i16 = 35;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Trigger {
    /// Pressed on the line itself; acts on the sector behind it.
    Manual,
    Switch,
    Walk,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Door {
    OpenClose,
    Open,
    Close,
    CloseOpen,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Floor {
    LowestNeighbor,
    HighestNeighbor,
    HighestPlus8,
    NextHigher,
    LowestCeiling,
    LowestCeilingMinus8,
    Raise(i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Light {
    Value(i32),
    Brightest,
    Darkest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Door(Door, Fixed),
    Floor(Floor, Fixed),
    CeilingToFloor(Fixed),
    Lift(Fixed),
    Stairs(i32, Fixed),
    Exit(bool),
    Teleport,
    Light(Light),
}

struct Special {
    trigger: Trigger,
    repeat: bool,
    action: Action,
    /// Index of the key needed (blue, yellow, red), if any.
    key: Option<usize>,
}

const fn sp(trigger: Trigger, repeat: bool, action: Action) -> Special {
    Special {
        trigger,
        repeat,
        action,
        key: None,
    }
}

const fn locked(trigger: Trigger, repeat: bool, action: Action, key: usize) -> Special {
    Special {
        trigger,
        repeat,
        action,
        key: Some(key),
    }
}

fn special(number: u16) -> Option<Special> {
    use Action as A;
    use Trigger::{Manual as M, Switch as S, Walk as W};
    let door = |kind, speed| A::Door(kind, speed);
    let floor = |target, speed| A::Floor(target, speed);
    Some(match number {
        1 => sp(M, true, door(Door::OpenClose, DOOR_SPEED)),
        26 => locked(M, true, door(Door::OpenClose, DOOR_SPEED), 0),
        27 => locked(M, true, door(Door::OpenClose, DOOR_SPEED), 1),
        28 => locked(M, true, door(Door::OpenClose, DOOR_SPEED), 2),
        31 => sp(M, false, door(Door::Open, DOOR_SPEED)),
        32 => locked(M, false, door(Door::Open, DOOR_SPEED), 0),
        33 => locked(M, false, door(Door::Open, DOOR_SPEED), 2),
        34 => locked(M, false, door(Door::Open, DOOR_SPEED), 1),
        117 => sp(M, true, door(Door::OpenClose, BLAZE_SPEED)),
        118 => sp(M, false, door(Door::Open, BLAZE_SPEED)),
        // Switches.
        7 => sp(S, false, A::Stairs(8, UNIT / 4)),
        11 => sp(S, false, A::Exit(false)),
        51 => sp(S, false, A::Exit(true)),
        14 => sp(S, false, floor(Floor::Raise(32), FLOOR_SPEED)),
        15 => sp(S, false, floor(Floor::Raise(24), FLOOR_SPEED)),
        18 | 20 => sp(S, false, floor(Floor::NextHigher, FLOOR_SPEED)),
        21 => sp(S, false, A::Lift(LIFT_SPEED)),
        23 => sp(S, false, floor(Floor::LowestNeighbor, FLOOR_SPEED)),
        29 => sp(S, false, door(Door::OpenClose, DOOR_SPEED)),
        41 => sp(S, false, A::CeilingToFloor(FLOOR_SPEED)),
        42 => sp(S, true, door(Door::Close, DOOR_SPEED)),
        43 => sp(S, true, A::CeilingToFloor(FLOOR_SPEED)),
        45 => sp(S, true, floor(Floor::HighestNeighbor, FLOOR_SPEED)),
        50 => sp(S, false, door(Door::Close, DOOR_SPEED)),
        55 | 101 => sp(S, false, floor(Floor::LowestCeiling, FLOOR_SPEED)),
        60 => sp(S, true, floor(Floor::LowestNeighbor, FLOOR_SPEED)),
        61 => sp(S, true, door(Door::Open, DOOR_SPEED)),
        62 => sp(S, true, A::Lift(LIFT_SPEED)),
        63 => sp(S, true, door(Door::OpenClose, DOOR_SPEED)),
        64 | 65 => sp(S, true, floor(Floor::LowestCeiling, FLOOR_SPEED)),
        66 => sp(S, true, floor(Floor::Raise(24), FLOOR_SPEED)),
        67 => sp(S, true, floor(Floor::Raise(32), FLOOR_SPEED)),
        68 | 69 => sp(S, true, floor(Floor::NextHigher, FLOOR_SPEED)),
        70 => sp(S, true, floor(Floor::HighestPlus8, TURBO_SPEED)),
        71 => sp(S, false, floor(Floor::HighestPlus8, TURBO_SPEED)),
        102 => sp(S, false, floor(Floor::HighestNeighbor, FLOOR_SPEED)),
        103 => sp(S, false, door(Door::Open, DOOR_SPEED)),
        111 => sp(S, false, door(Door::OpenClose, BLAZE_SPEED)),
        112 => sp(S, false, door(Door::Open, BLAZE_SPEED)),
        113 => sp(S, false, door(Door::Close, BLAZE_SPEED)),
        114 => sp(S, true, door(Door::OpenClose, BLAZE_SPEED)),
        115 => sp(S, true, door(Door::Open, BLAZE_SPEED)),
        116 => sp(S, true, door(Door::Close, BLAZE_SPEED)),
        122 => sp(S, false, A::Lift(BLAZE_SPEED)),
        123 => sp(S, true, A::Lift(BLAZE_SPEED)),
        127 => sp(S, false, A::Stairs(16, TURBO_SPEED)),
        131 => sp(S, false, floor(Floor::NextHigher, TURBO_SPEED)),
        132 => sp(S, true, floor(Floor::NextHigher, TURBO_SPEED)),
        133 | 99 => locked(S, number == 99, door(Door::Open, BLAZE_SPEED), 0),
        135 | 134 => locked(S, number == 134, door(Door::Open, BLAZE_SPEED), 2),
        137 | 136 => locked(S, number == 136, door(Door::Open, BLAZE_SPEED), 1),
        // Lines crossed on foot.
        2 => sp(W, false, door(Door::Open, DOOR_SPEED)),
        3 => sp(W, false, door(Door::Close, DOOR_SPEED)),
        4 => sp(W, false, door(Door::OpenClose, DOOR_SPEED)),
        5 => sp(W, false, floor(Floor::LowestCeiling, FLOOR_SPEED)),
        8 => sp(W, false, A::Stairs(8, UNIT / 4)),
        10 => sp(W, false, A::Lift(LIFT_SPEED)),
        12 => sp(W, false, A::Light(Light::Brightest)),
        13 => sp(W, false, A::Light(Light::Value(255))),
        16 => sp(W, false, door(Door::CloseOpen, DOOR_SPEED)),
        19 => sp(W, false, floor(Floor::HighestNeighbor, FLOOR_SPEED)),
        22 | 119 => sp(W, false, floor(Floor::NextHigher, FLOOR_SPEED)),
        35 => sp(W, false, A::Light(Light::Value(35))),
        36 => sp(W, false, floor(Floor::HighestPlus8, TURBO_SPEED)),
        37 | 38 => sp(W, false, floor(Floor::LowestNeighbor, FLOOR_SPEED)),
        39 => sp(W, false, A::Teleport),
        44 => sp(W, false, A::CeilingToFloor(FLOOR_SPEED)),
        52 => sp(W, false, A::Exit(false)),
        56 => sp(W, false, floor(Floor::LowestCeilingMinus8, FLOOR_SPEED)),
        58 => sp(W, false, floor(Floor::Raise(24), FLOOR_SPEED)),
        59 => sp(W, false, floor(Floor::Raise(24), FLOOR_SPEED)),
        75 => sp(W, true, door(Door::Close, DOOR_SPEED)),
        76 => sp(W, true, door(Door::CloseOpen, DOOR_SPEED)),
        79 => sp(W, true, A::Light(Light::Value(35))),
        80 => sp(W, true, A::Light(Light::Brightest)),
        81 => sp(W, true, A::Light(Light::Value(255))),
        82 | 84 => sp(W, true, floor(Floor::LowestNeighbor, FLOOR_SPEED)),
        83 => sp(W, true, floor(Floor::HighestNeighbor, FLOOR_SPEED)),
        86 => sp(W, true, door(Door::Open, DOOR_SPEED)),
        88 => sp(W, true, A::Lift(LIFT_SPEED)),
        90 => sp(W, true, door(Door::OpenClose, DOOR_SPEED)),
        91 | 94 => sp(W, true, floor(Floor::LowestCeiling, FLOOR_SPEED)),
        92 | 93 => sp(W, true, floor(Floor::Raise(24), FLOOR_SPEED)),
        95 | 128 => sp(W, true, floor(Floor::NextHigher, FLOOR_SPEED)),
        97 => sp(W, true, A::Teleport),
        98 => sp(W, true, floor(Floor::HighestPlus8, TURBO_SPEED)),
        100 => sp(W, false, A::Stairs(16, TURBO_SPEED)),
        104 => sp(W, false, A::Light(Light::Darkest)),
        105 => sp(W, true, door(Door::OpenClose, BLAZE_SPEED)),
        106 => sp(W, true, door(Door::Open, BLAZE_SPEED)),
        107 => sp(W, true, door(Door::Close, BLAZE_SPEED)),
        108 => sp(W, false, door(Door::OpenClose, BLAZE_SPEED)),
        109 => sp(W, false, door(Door::Open, BLAZE_SPEED)),
        110 => sp(W, false, door(Door::Close, BLAZE_SPEED)),
        120 => sp(W, true, A::Lift(BLAZE_SPEED)),
        121 => sp(W, false, A::Lift(BLAZE_SPEED)),
        124 => sp(W, false, A::Exit(true)),
        129 => sp(W, true, floor(Floor::NextHigher, TURBO_SPEED)),
        130 => sp(W, false, floor(Floor::NextHigher, TURBO_SPEED)),
        _ => return None,
    })
}

const KEY_NAMES: [&str; 3] = [
    "You need a blue key to open this door.",
    "You need a yellow key to open this door.",
    "You need a red key to open this door.",
];

impl Sim {
    /// The player pressed use: act on the first special line in reach.
    pub(super) fn use_lines(&mut self, level: &mut Level, gfx: &Gfx) {
        let (x1, y1) = (self.player.x, self.player.y);
        let range = 64 * UNIT;
        let x2 = x1 + super::fixed::mul(range, super::fixed::cosine(self.player.angle));
        let y2 = y1 + super::fixed::mul(range, super::fixed::sine(self.player.angle));
        let mut found = None;
        self.trace(level, x1, y1, x2, y2, |level, index, _| {
            let line = &level.lines()[index];
            if line.special != 0 {
                found = Some(index);
                return false;
            }
            matches!(level.opening(line), Some((top, bottom, _)) if top > bottom)
        });
        let Some(index) = found else {
            return;
        };
        let line = level.lines()[index];
        if level.line_side(&line, x1, y1) != 0 {
            return;
        }
        let Some(special) = special(line.special) else {
            return;
        };
        if special.trigger == Trigger::Walk {
            return;
        }
        if let Some(key) = special.key {
            if !self.player.keys[key] && !self.player.keys[key + 3] {
                self.player.say(KEY_NAMES[key]);
                return;
            }
        }
        if self.activate(level, index, &special, false) {
            if special.trigger == Trigger::Switch {
                self.flip_switch(level, gfx, index, special.repeat);
            }
            if !special.repeat {
                level.lines_mut()[index].special = 0;
            }
        }
    }

    /// The player walked over line `index`.
    pub(super) fn cross_line(&mut self, level: &mut Level, _gfx: &Gfx, index: usize, from_front: bool) {
        let line = level.lines()[index];
        let Some(special) = special(line.special) else {
            return;
        };
        if special.trigger != Trigger::Walk {
            return;
        }
        if special.action == Action::Teleport && !from_front {
            return;
        }
        if self.activate(level, index, &special, false) && !special.repeat {
            level.lines_mut()[index].special = 0;
        }
    }

    /// A monster bumped into special line `index`: it may open plain doors.
    pub(super) fn monster_use(&mut self, level: &mut Level, index: usize) {
        let line = level.lines()[index];
        if line.flags & SECRET != 0 || !matches!(line.special, 1 | 32 | 33 | 34) {
            return;
        }
        if let Some(special) = special(line.special) {
            self.activate(level, index, &special, true);
        }
    }

    fn activate(&mut self, level: &mut Level, index: usize, special: &Special, monster: bool) -> bool {
        let line = level.lines()[index];
        match special.action {
            Action::Exit(secret) => {
                if monster {
                    return false;
                }
                self.events.exit = Some(secret);
                true
            }
            Action::Teleport => self.teleport(level, line.tag),
            Action::Light(light) => {
                for sector in 0..level.sectors().len() {
                    if line.tag == 0 || level.sectors()[sector].tag != line.tag {
                        continue;
                    }
                    let value = match light {
                        Light::Value(v) => v,
                        Light::Brightest => neighbors(level, sector).map(|s| level.sectors()[s].light).max().unwrap_or(255),
                        Light::Darkest => neighbors(level, sector).map(|s| level.sectors()[s].light).min().unwrap_or(0),
                    };
                    let s = &mut level.sectors_mut()[sector];
                    s.light = value;
                    s.base_light = value;
                }
                true
            }
            Action::Door(kind, speed) if special.trigger == Trigger::Manual => {
                let back = line.sector[1];
                if back == NONE {
                    return false;
                }
                self.door(level, usize::from(back), kind, speed, special.repeat && !monster, monster)
            }
            _ => {
                let mut any = false;
                let mut sectors = [0u16; 64];
                let mut count = 0;
                for sector in tagged(level, line.tag) {
                    if count < sectors.len() {
                        sectors[count] = sector as u16;
                        count += 1;
                    }
                }
                for &sector in &sectors[..count] {
                    any |= self.act_on(level, usize::from(sector), special.action);
                }
                any
            }
        }
    }

    fn act_on(&mut self, level: &mut Level, sector: usize, action: Action) -> bool {
        let s = level.sectors()[sector];
        match action {
            Action::Door(kind, speed) => self.door(level, sector, kind, speed, false, false),
            Action::Floor(target, speed) => {
                let goal = match target {
                    Floor::LowestNeighbor => lowest_floor(level, sector),
                    Floor::HighestNeighbor => highest_floor(level, sector),
                    Floor::HighestPlus8 => {
                        let h = highest_floor(level, sector);
                        if h != s.floor {
                            h + 8 * UNIT
                        } else {
                            h
                        }
                    }
                    Floor::NextHigher => next_higher_floor(level, sector),
                    Floor::LowestCeiling => lowest_ceiling(level, sector).min(s.ceil),
                    Floor::LowestCeilingMinus8 => lowest_ceiling(level, sector).min(s.ceil) - 8 * UNIT,
                    Floor::Raise(units) => s.floor + units * UNIT,
                };
                self.start(level, sector, false, false, goal, speed, 0, s.floor)
            }
            Action::CeilingToFloor(speed) => self.start(level, sector, true, false, s.floor, speed, 0, s.ceil),
            Action::Lift(speed) => {
                let low = lowest_floor(level, sector);
                self.start(level, sector, false, false, low, speed, LIFT_WAIT, s.floor)
            }
            Action::Stairs(step, speed) => self.stairs(level, sector, step * UNIT, speed),
            _ => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        level: &mut Level,
        sector: usize,
        ceiling: bool,
        door: bool,
        target: Fixed,
        speed: Fixed,
        wait: i16,
        back: Fixed,
    ) -> bool {
        if level.sectors()[sector].mover != 0 {
            return false;
        }
        let Some(slot) = self.world.movers.iter().position(|m| !m.active) else {
            return false;
        };
        self.world.movers[slot] = Mover {
            active: true,
            sector: sector as u16,
            ceiling,
            door,
            speed,
            target,
            back,
            wait,
            delay: 0,
            phase: 0,
        };
        level.sectors_mut()[sector].mover = slot as u16 + 1;
        true
    }

    fn door(&mut self, level: &mut Level, sector: usize, kind: Door, speed: Fixed, reversible: bool, monster: bool) -> bool {
        let s = level.sectors()[sector];
        if s.mover != 0 {
            let slot = usize::from(s.mover - 1);
            let mover = &mut self.world.movers[slot];
            if !(reversible && mover.door) || monster {
                return false;
            }
            // Pressing a moving door again sends it the other way.
            mover.phase = if mover.phase == 2 { 0 } else { 2 };
            return true;
        }
        let top = lowest_ceiling(level, sector) - 4 * UNIT;
        match kind {
            Door::OpenClose => self.start(level, sector, true, true, top, speed, DOOR_WAIT, s.floor),
            Door::Open => self.start(level, sector, true, true, top, speed, 0, top),
            Door::Close => self.start(level, sector, true, true, s.floor, speed, 0, s.floor),
            Door::CloseOpen => self.start(level, sector, true, true, s.floor, speed, 30 * 35, s.ceil),
        }
    }

    fn stairs(&mut self, level: &mut Level, first: usize, step: Fixed, speed: Fixed) -> bool {
        let pic = level.sectors()[first].floorpic;
        let mut sector = first;
        let mut height = level.sectors()[first].floor + step;
        if !self.start(level, sector, false, false, height, speed, 0, height) {
            return false;
        }
        for _ in 0..64 {
            let next = level.sector_lines(sector).iter().find_map(|&l| {
                let line = level.lines()[usize::from(l)];
                if line.sector[0] != sector as u16 || line.sector[1] == NONE {
                    return None;
                }
                let back = usize::from(line.sector[1]);
                let b = level.sectors()[back];
                (b.floorpic == pic && b.mover == 0).then_some(back)
            });
            let Some(next) = next else {
                break;
            };
            height += step;
            sector = next;
            self.start(level, sector, false, false, height, speed, 0, height);
        }
        true
    }

    fn teleport(&mut self, level: &Level, tag: u16) -> bool {
        let destination = self.world.mobjs[..self.count].iter().find(|m| {
            m.state != State::Free && m.flags & TELEPORT != 0 && level.sectors().get(usize::from(m.sector)).is_some_and(|s| s.tag == tag)
        });
        let Some(&destination) = destination else {
            return false;
        };
        let (ox, oy, oz) = (self.player.x, self.player.y, self.player.z);
        let sector = usize::from(destination.sector);
        let floor = level.sectors()[sector].floor;
        let p = &mut self.player;
        p.x = destination.x;
        p.y = destination.y;
        p.z = floor;
        p.floorz = floor;
        p.angle = destination.angle;
        p.momx = 0;
        p.momy = 0;
        p.momz = 0;
        p.freeze = 18;
        p.viewheight = super::play::VIEW_HEIGHT;
        p.sector = sector as u16;
        let fog = super::info::S::TFOG;
        self.spawn_effect(level, fog, b"ABCDEFGHIJ", 6, ox, oy, oz, true);
        let ahead = (
            destination.x + super::fixed::mul(20 * UNIT, super::fixed::cosine(destination.angle)),
            destination.y + super::fixed::mul(20 * UNIT, super::fixed::sine(destination.angle)),
        );
        self.spawn_effect(level, fog, b"ABCDEFGHIJ", 6, ahead.0, ahead.1, floor, true);
        true
    }

    fn flip_switch(&mut self, level: &mut Level, gfx: &Gfx, index: usize, repeat: bool) {
        let side_index = level.lines()[index].side[0];
        let Some(&side) = level.sides().get(usize::from(side_index)) else {
            return;
        };
        for (part, texture) in [(0u8, side.top), (1, side.mid), (2, side.bottom)] {
            if texture == NONE {
                continue;
            }
            let mut name = gfx.texture_name(texture);
            if name[..2] != *b"SW" || !(name[2] == b'1' || name[2] == b'2') {
                continue;
            }
            name[2] = if name[2] == b'1' { b'2' } else { b'1' };
            let other = gfx.texture(&name);
            if other == NONE {
                continue;
            }
            set_part(level, side_index, part, other);
            if repeat {
                if let Some(button) = self.world.buttons.iter_mut().find(|b| b.timer == 0) {
                    *button = Button {
                        side: side_index,
                        part,
                        texture,
                        timer: BUTTON_TIME,
                    };
                }
            }
        }
    }

    pub(super) fn run_buttons(&mut self, level: &mut Level) {
        for index in 0..self.world.buttons.len() {
            let button = self.world.buttons[index];
            if button.timer <= 0 {
                continue;
            }
            self.world.buttons[index].timer -= 1;
            if button.timer == 1 {
                set_part(level, button.side, button.part, button.texture);
            }
        }
    }

    pub(super) fn run_movers(&mut self, level: &mut Level) {
        for slot in 0..MAX_MOVERS {
            let mover = self.world.movers[slot];
            if !mover.active {
                continue;
            }
            let sector = usize::from(mover.sector);
            if mover.phase == 1 {
                let m = &mut self.world.movers[slot];
                m.delay -= 1;
                if m.delay <= 0 {
                    m.phase = 2;
                }
                continue;
            }
            let goal = if mover.phase == 0 { mover.target } else { mover.back };
            let s = level.sectors()[sector];
            let current = if mover.ceiling { s.ceil } else { s.floor };
            let next = if current < goal {
                (current + mover.speed).min(goal)
            } else {
                (current - mover.speed).max(goal)
            };
            if mover.ceiling && next < current && self.squeezed(level, sector, s.floor, next) {
                if mover.door && mover.phase == 2 {
                    // Something is in the doorway: open again.
                    self.world.movers[slot].phase = 0;
                }
                continue;
            }
            if !mover.ceiling && next > current && self.squeezed(level, sector, next, s.ceil) {
                continue;
            }
            {
                let s = &mut level.sectors_mut()[sector];
                if mover.ceiling {
                    s.ceil = next;
                } else {
                    s.floor = next;
                }
            }
            if !mover.ceiling && usize::from(self.player.sector) == sector && self.player.z < next {
                self.player.z = next;
            }
            if next != goal {
                continue;
            }
            let m = &mut self.world.movers[slot];
            if m.phase == 0 && m.wait > 0 {
                m.phase = 1;
                m.delay = m.wait;
            } else if m.phase == 0 && m.back != m.target && m.door && m.wait < 0 {
                m.phase = 2;
            } else {
                m.active = false;
                level.sectors_mut()[sector].mover = 0;
            }
        }
    }

    /// Whether something standing in `sector` would not fit between
    /// `floor` and `ceil`.
    fn squeezed(&self, level: &Level, sector: usize, floor: Fixed, ceil: Fixed) -> bool {
        let p = &self.player;
        if !p.dead && usize::from(p.sector) == sector && ceil - floor.max(p.z) < PLAYER_HEIGHT {
            return true;
        }
        let _ = level;
        self.world.mobjs[..self.count].iter().any(|m| {
            m.state != State::Free
                && m.flags & (SOLID | SHOOTABLE) != 0
                && usize::from(m.sector) == sector
                && ceil - floor.max(m.z) < m.height
        })
    }

    pub(super) fn run_sectors(&mut self, level: &mut Level) {
        for sector in 0..level.sectors().len() {
            let s = level.sectors()[sector];
            if !matches!(s.special, 1 | 2 | 3 | 4 | 8 | 12 | 13 | 17) {
                continue;
            }
            let timer = s.timer - 1;
            let low = || {
                let min = neighbors(level, sector).map(|n| level.sectors()[n].light).min().unwrap_or(0);
                if min >= s.base_light {
                    0
                } else {
                    min
                }
            };
            let (light, timer) = match s.special {
                1 if timer <= 0 => {
                    if s.light == s.base_light {
                        (low(), (self.rng.next() & 7) as i32 + 1)
                    } else {
                        (s.base_light, (self.rng.next() & 63) as i32 + 1)
                    }
                }
                2 | 3 | 4 | 12 | 13 if timer <= 0 => {
                    let dark = if matches!(s.special, 3 | 13) { 35 } else { 15 };
                    if s.light == s.base_light {
                        (low(), dark)
                    } else {
                        (s.base_light, 5)
                    }
                }
                8 => {
                    // Glow: the timer's sign is the direction.
                    let min = low();
                    let rising = s.timer >= 0;
                    let mut light = s.light + if rising { 8 } else { -8 };
                    let mut direction = if rising { 1 } else { -1 };
                    if light >= s.base_light {
                        light = s.base_light;
                        direction = -1;
                    } else if light <= min {
                        light = min;
                        direction = 1;
                    }
                    (light, direction)
                }
                17 if timer <= 0 => {
                    let amount = (self.rng.next() & 3) as i32 * 16;
                    ((s.base_light - amount).max(low()), 4)
                }
                _ => (s.light, timer),
            };
            let target = &mut level.sectors_mut()[sector];
            target.light = light.clamp(0, 255);
            target.timer = timer;
        }
    }
}

fn set_part(level: &mut Level, side: u16, part: u8, texture: u16) {
    if let Some(side) = level.sides_mut().get_mut(usize::from(side)) {
        match part {
            0 => side.top = texture,
            1 => side.mid = texture,
            _ => side.bottom = texture,
        }
    }
}

/// Sectors with tag `tag` (none for tag 0).
fn tagged(level: &Level, tag: u16) -> impl Iterator<Item = usize> + '_ {
    level
        .sectors()
        .iter()
        .enumerate()
        .filter(move |(_, s)| tag != 0 && s.tag == tag)
        .map(|(i, _)| i)
}

/// The sectors sharing a two-sided line with `sector`.
fn neighbors(level: &Level, sector: usize) -> impl Iterator<Item = usize> + '_ {
    level.sector_lines(sector).iter().filter_map(move |&l| {
        let line = level.lines()[usize::from(l)];
        if line.sector[1] == NONE {
            return None;
        }
        let other = if usize::from(line.sector[0]) == sector { line.sector[1] } else { line.sector[0] };
        (usize::from(other) != sector).then_some(usize::from(other))
    })
}

fn lowest_floor(level: &Level, sector: usize) -> Fixed {
    let own = level.sectors()[sector].floor;
    neighbors(level, sector).map(|s| level.sectors()[s].floor).fold(own, Fixed::min)
}

fn highest_floor(level: &Level, sector: usize) -> Fixed {
    neighbors(level, sector).map(|s| level.sectors()[s].floor).fold(-500 * UNIT, Fixed::max)
}

fn next_higher_floor(level: &Level, sector: usize) -> Fixed {
    let own = level.sectors()[sector].floor;
    neighbors(level, sector)
        .map(|s| level.sectors()[s].floor)
        .filter(|&f| f > own)
        .min()
        .unwrap_or(own)
}

fn lowest_ceiling(level: &Level, sector: usize) -> Fixed {
    let own = level.sectors()[sector].ceil;
    neighbors(level, sector).map(|s| level.sectors()[s].ceil).min().unwrap_or(own)
}
