//! Monster behaviour, projectiles, barrels and short effects: what each
//! map object does on a tic.

use super::fixed::{approx_distance, cosine, mul, point_to_angle, sine, Fixed, ANG180, ANG45, ANG90, UNIT};
use super::info::{self, Attack, Class, CHAINGUNNER, MONSTERS, SERGEANT, THINGS, ZOMBIEMAN};
use super::level::Level;
use super::play::{
    blank, Sim, State, BRIGHT, COUNT_KILL, DIR_X, DIR_Y, DROPPED, EFFECTS, FLOAT, MAX_STEP, MELEE_RANGE, NO_DIR,
    PLAYER_HEIGHT, PLAYER_RADIUS, RADIAN, SHOOTABLE, SOLID, SPECIAL,
};

const ATTACK_TICS: i16 = 8;
const PAIN_TICS: i16 = 6;
const DEATH_TICS: i16 = 5;
const MISSILE_RADIUS: Fixed = 6 * UNIT;
const MISSILE_HEIGHT: Fixed = 8 * UNIT;
const EXPLODE: usize = 3;
const BARREL: usize = 4;
/// Damage marker on a barrel's explosion: hurt everything nearby on its third frame.
const BLAST: i32 = 128;

impl Sim {
    pub(super) fn think(&mut self, level: &mut Level, index: usize) {
        match self.world.mobjs[index].state {
            State::Static => self.animate(index),
            State::Idle => self.idle(level, index),
            State::Chase => self.chase(level, index),
            State::Attack => self.attack(level, index),
            State::Pain => self.pain(index),
            State::Dying => self.dying(index),
            State::Missile => self.missile(level, index),
            State::Exploding => self.exploding(level, index),
            State::Dead | State::Free => {}
        }
    }

    fn animate(&mut self, index: usize) {
        let m = &mut self.world.mobjs[index];
        if m.flags & SPECIAL == 0 && m.sprite == super::gfx::NONE {
            return;
        }
        let thing = &THINGS[usize::from(m.kind)];
        if thing.frames.len() < 2 {
            return;
        }
        m.tics -= 1;
        if m.tics <= 0 {
            m.step = ((usize::from(m.step) + 1) % thing.frames.len()) as u8;
            m.frame = thing.frames[usize::from(m.step)];
            m.tics = i16::from(thing.tics);
        }
    }

    fn distance_to_player(&self, index: usize) -> Fixed {
        let m = &self.world.mobjs[index];
        approx_distance(self.player.x - m.x, self.player.y - m.y)
    }

    fn sees_player(&mut self, level: &Level, index: usize) -> bool {
        if self.player.dead {
            return false;
        }
        let m = self.world.mobjs[index];
        let eye = m.z + m.height * 3 / 4;
        let target = (self.player.x, self.player.y, self.player.z + PLAYER_HEIGHT / 2);
        self.sight(level, (m.x, m.y, eye), target)
    }

    fn face_player(&mut self, index: usize) {
        let m = &mut self.world.mobjs[index];
        m.angle = point_to_angle(i64::from(self.player.x - m.x), i64::from(self.player.y - m.y));
    }

    fn wake(&mut self, index: usize) {
        let m = &mut self.world.mobjs[index];
        if m.state != State::Idle {
            return;
        }
        m.state = State::Chase;
        m.tics = 1;
        m.step = 0;
    }

    fn idle(&mut self, level: &Level, index: usize) {
        {
            let m = &mut self.world.mobjs[index];
            m.tics -= 1;
            if m.tics > 0 {
                return;
            }
            m.tics = 10;
            let frames = THINGS[usize::from(m.kind)].frames;
            m.step = ((usize::from(m.step) + 1) % frames.len()) as u8;
            m.frame = frames[usize::from(m.step)];
        }
        if self.player.dead {
            return;
        }
        let m = self.world.mobjs[index];
        let distance = self.distance_to_player(index);
        let direction = point_to_angle(i64::from(self.player.x - m.x), i64::from(self.player.y - m.y));
        let behind = direction.wrapping_sub(m.angle).wrapping_sub(ANG90) < ANG180;
        if behind && distance > MELEE_RANGE {
            return;
        }
        if self.sees_player(level, index) {
            self.wake(index);
        }
    }

    /// The player fired: wake monsters in earshot.
    pub(super) fn alert(&mut self, level: &Level) {
        let here = usize::from(self.player.sector);
        for index in 0..self.count {
            let m = self.world.mobjs[index];
            if m.state != State::Idle || self.distance_to_player(index) > 1200 * UNIT {
                continue;
            }
            if !level.may_see(usize::from(m.sector), here) {
                continue;
            }
            if m.flags & super::play::AMBUSH != 0 && !self.sees_player(level, index) {
                continue;
            }
            self.wake(index);
        }
    }

    fn chase(&mut self, level: &mut Level, index: usize) {
        let monster = &MONSTERS[usize::from(self.world.mobjs[index].monster)];
        {
            let m = &mut self.world.mobjs[index];
            m.tics -= 1;
            if m.tics > 0 {
                return;
            }
            m.tics = if monster.speed >= 10 {
                2
            } else if m.monster <= CHAINGUNNER {
                4
            } else {
                3
            };
            m.step = ((usize::from(m.step) + 1) % monster.walk.len()) as u8;
            m.frame = monster.walk[usize::from(m.step)];
            if m.reaction > 0 {
                m.reaction -= 1;
            }
            if m.movedir != NO_DIR {
                m.angle = ANG45.wrapping_mul(u32::from(m.movedir));
            }
        }
        if !self.player.dead {
            let distance = self.distance_to_player(index);
            let melee = matches!(monster.attack, Attack::Melee(_) | Attack::Charge) || monster.melee.is_some();
            let reach = match monster.attack {
                Attack::Charge => 160 * UNIT,
                _ => MELEE_RANGE + PLAYER_RADIUS - 4 * UNIT,
            };
            if melee && distance < reach && self.sees_player(level, index) {
                self.start_attack(level, index, true);
                return;
            }
            let ranged = !matches!(monster.attack, Attack::Melee(_));
            if ranged && self.world.mobjs[index].reaction == 0 && self.missile_range(level, index, distance) {
                self.start_attack(level, index, false);
                return;
            }
        }
        let m = &mut self.world.mobjs[index];
        m.movecount -= 1;
        if m.movecount < 0 || !self.step_move(level, index) {
            self.new_direction(level, index);
        }
    }

    fn missile_range(&mut self, level: &Level, index: usize, distance: Fixed) -> bool {
        if !self.sees_player(level, index) {
            return false;
        }
        let monster = &MONSTERS[usize::from(self.world.mobjs[index].monster)];
        let mut d = (distance - 64 * UNIT) >> 16;
        if monster.melee.is_none() {
            d -= 128;
        }
        if matches!(monster.attack, Attack::Charge) {
            d >>= 1;
        }
        let d = d.min(200);
        self.rng.byte() >= d
    }

    fn start_attack(&mut self, level: &mut Level, index: usize, melee: bool) {
        let monster = &MONSTERS[usize::from(self.world.mobjs[index].monster)];
        self.face_player(index);
        let m = &mut self.world.mobjs[index];
        m.state = State::Attack;
        m.step = 0;
        m.frame = monster.attack_frames[0];
        m.tics = ATTACK_TICS;
        m.damage = i32::from(melee);
        if monster.fire == 0 {
            self.monster_attack(level, index);
        }
    }

    fn attack(&mut self, level: &mut Level, index: usize) {
        let monster = &MONSTERS[usize::from(self.world.mobjs[index].monster)];
        {
            let m = &mut self.world.mobjs[index];
            m.tics -= 1;
            if m.tics > 0 {
                return;
            }
        }
        let next = usize::from(self.world.mobjs[index].step) + 1;
        if next >= monster.attack_frames.len() {
            let keep_firing = self.world.mobjs[index].monster == CHAINGUNNER
                && self.sees_player(level, index)
                && self.rng.byte() < 200;
            let m = &mut self.world.mobjs[index];
            if keep_firing {
                m.step = 0;
                m.frame = monster.attack_frames[0];
                m.tics = ATTACK_TICS / 2;
            } else {
                m.state = State::Chase;
                m.tics = 1;
                m.step = 0;
                m.frame = monster.walk[0];
            }
            return;
        }
        self.face_player(index);
        let m = &mut self.world.mobjs[index];
        m.step = next as u8;
        m.frame = monster.attack_frames[next];
        m.tics = ATTACK_TICS;
        if next == monster.fire {
            self.monster_attack(level, index);
        }
    }

    fn monster_attack(&mut self, level: &mut Level, index: usize) {
        let m = self.world.mobjs[index];
        let monster = &MONSTERS[usize::from(m.monster)];
        let distance = self.distance_to_player(index);
        let close = distance < MELEE_RANGE + PLAYER_RADIUS;
        let from = Some((m.x, m.y));
        match monster.attack {
            Attack::Bullets(pellets) => {
                for _ in 0..pellets {
                    if self.hitscan_hits(level, index, distance) {
                        let damage = (self.rng.below(5) as i32 + 1) * 3;
                        self.hurt_player(damage, from);
                    }
                }
            }
            Attack::Melee(multiplier) => {
                if close {
                    let damage = (self.rng.below(10) as i32 + 1) * multiplier;
                    self.hurt_player(damage, from);
                }
            }
            Attack::Missile(sprite, speed, multiplier) => match monster.melee {
                Some(claw) if close => {
                    let damage = (self.rng.below(8) as i32 + 1) * claw;
                    self.hurt_player(damage, from);
                }
                _ => self.spawn_missile(level, index, sprite, speed, multiplier),
            },
            Attack::Charge => {
                // Lunge toward the player, then bite if close enough.
                for _ in 0..4 {
                    let angle = point_to_angle(i64::from(self.player.x - m.x), i64::from(self.player.y - m.y));
                    let (x, y) = (self.world.mobjs[index].x, self.world.mobjs[index].y);
                    let (nx, ny) = (x + mul(20 * UNIT, cosine(angle)), y + mul(20 * UNIT, sine(angle)));
                    if self.move_mobj(level, index, nx, ny).is_err() {
                        break;
                    }
                }
                if self.distance_to_player(index) < MELEE_RANGE + PLAYER_RADIUS {
                    let damage = (self.rng.below(8) as i32 + 1) * 3;
                    self.hurt_player(damage, from);
                }
            }
        }
    }

    /// Whether a monster's bullet, thrown off by a random spread, hits.
    fn hitscan_hits(&mut self, level: &Level, index: usize, distance: Fixed) -> bool {
        if !self.sees_player(level, index) {
            return false;
        }
        let mut error = i64::from((self.rng.byte() - self.rng.byte()) << 20).abs();
        if self.player.invisible > 0 {
            error <<= 1;
        }
        let tolerance = i64::from(PLAYER_RADIUS) * RADIAN / i64::from(distance.max(UNIT));
        error <= tolerance
    }

    fn spawn_missile(&mut self, level: &Level, index: usize, sprite: info::S, speed: i32, multiplier: i32) {
        let source = self.world.mobjs[index];
        let Some(slot) = self.alloc() else {
            return;
        };
        let mut angle = point_to_angle(i64::from(self.player.x - source.x), i64::from(self.player.y - source.y));
        if self.player.invisible > 0 {
            angle = angle.wrapping_add(((self.rng.byte() - self.rng.byte()) << 21) as u32);
        }
        let mut missile = blank(source.x, source.y, angle);
        missile.state = State::Missile;
        missile.sprite = sprite as u16;
        missile.frame = b'A';
        missile.tics = 4;
        missile.radius = MISSILE_RADIUS;
        missile.height = MISSILE_HEIGHT;
        missile.z = source.z + 32 * UNIT;
        missile.flags = BRIGHT;
        missile.damage = multiplier;
        missile.sector = source.sector;
        let speed = speed * UNIT;
        missile.momx = mul(speed, cosine(angle));
        missile.momy = mul(speed, sine(angle));
        let travel = (approx_distance(self.player.x - source.x, self.player.y - source.y) / speed).max(1);
        missile.momz = (self.player.z + 28 * UNIT - missile.z) / travel;
        // Start clear of the shooter.
        let start = source.radius + MISSILE_RADIUS + UNIT;
        missile.x += mul(start, cosine(angle));
        missile.y += mul(start, sine(angle));
        missile.sector = level.sector_at(missile.x, missile.y) as u16;
        self.world.mobjs[slot] = missile;
    }

    fn missile(&mut self, level: &mut Level, index: usize) {
        let m = self.world.mobjs[index];
        {
            let m = &mut self.world.mobjs[index];
            m.tics -= 1;
            if m.tics <= 0 {
                m.frame = if m.frame == b'A' { b'B' } else { b'A' };
                m.tics = 4;
            }
        }
        let (nx, ny, nz) = (m.x + m.momx, m.y + m.momy, m.z + m.momz);
        let p = self.player;
        if !p.dead
            && (p.x - nx).abs() < PLAYER_RADIUS + m.radius
            && (p.y - ny).abs() < PLAYER_RADIUS + m.radius
            && nz + m.height >= p.z
            && nz <= p.z + PLAYER_HEIGHT
        {
            let damage = (self.rng.below(8) as i32 + 1) * m.damage;
            self.hurt_player(damage, Some((m.x - m.momx * 8, m.y - m.momy * 8)));
            self.explode(index);
            return;
        }
        match self.check(level, Some(index), nx, ny, m.radius, m.height, nz, true) {
            Some(probe) if nz >= probe.floor && nz + m.height <= probe.ceil => {
                let m = &mut self.world.mobjs[index];
                m.x = nx;
                m.y = ny;
                m.z = nz;
                m.sector = probe.sector;
            }
            Some(probe) if nz + m.height > probe.ceil && level.sectors()[usize::from(probe.sector)].ceilpic == super::gfx::SKY => {
                self.world.mobjs[index].state = State::Free;
            }
            _ => self.explode(index),
        }
    }

    fn explode(&mut self, index: usize) {
        let m = &mut self.world.mobjs[index];
        m.state = State::Exploding;
        m.kind = EXPLODE as u16;
        m.step = 0;
        m.frame = EFFECTS[EXPLODE][0];
        m.tics = 6;
        m.reaction = 6;
        m.momx = 0;
        m.momy = 0;
        m.momz = 0;
        m.damage = 0;
    }

    fn exploding(&mut self, level: &mut Level, index: usize) {
        {
            let m = &mut self.world.mobjs[index];
            m.tics -= 1;
            if m.tics > 0 {
                return;
            }
        }
        let m = self.world.mobjs[index];
        let frames = EFFECTS[usize::from(m.kind) % EFFECTS.len()];
        let next = usize::from(m.step) + 1;
        if next >= frames.len() {
            self.world.mobjs[index].state = State::Free;
            return;
        }
        {
            let m = &mut self.world.mobjs[index];
            m.step = next as u8;
            m.frame = frames[next];
            m.tics = m.reaction.max(1);
        }
        if m.damage == BLAST && next == 2 {
            self.world.mobjs[index].damage = 0;
            self.blast(level, index);
        }
    }

    /// A barrel's explosion: up to 128 damage, less with distance.
    fn blast(&mut self, level: &mut Level, index: usize) {
        let centre = self.world.mobjs[index];
        let reach = |x: Fixed, y: Fixed, radius: Fixed| {
            let d = approx_distance(x - centre.x, y - centre.y) - radius;
            (BLAST - (d.max(0) >> 16)).max(0)
        };
        let damage = reach(self.player.x, self.player.y, PLAYER_RADIUS);
        if damage > 0 && self.sight(level, (centre.x, centre.y, centre.z + 8 * UNIT), (self.player.x, self.player.y, self.player.z + PLAYER_HEIGHT / 2)) {
            self.hurt_player(damage, Some((centre.x, centre.y)));
        }
        for other in 0..self.count {
            let m = self.world.mobjs[other];
            if other == index || m.state == State::Free || m.flags & SHOOTABLE == 0 {
                continue;
            }
            let damage = reach(m.x, m.y, m.radius);
            if damage > 0 && self.sight(level, (centre.x, centre.y, centre.z + 8 * UNIT), (m.x, m.y, m.z + m.height / 2)) {
                self.damage(level, other, damage, false);
            }
        }
    }

    pub(super) fn damage(&mut self, level: &mut Level, index: usize, amount: i32, from_player: bool) {
        let m = self.world.mobjs[index];
        if m.flags & SHOOTABLE == 0 || m.health <= 0 {
            return;
        }
        self.world.mobjs[index].health -= amount;
        if m.health - amount <= 0 {
            self.kill(level, index);
            return;
        }
        if let Class::Monster(kind) = THINGS[usize::from(m.kind)].class {
            let monster = &MONSTERS[usize::from(kind)];
            if self.rng.below(256) < monster.pain_chance as u32 && m.state != State::Dying {
                let mobj = &mut self.world.mobjs[index];
                mobj.state = State::Pain;
                mobj.frame = monster.pain;
                mobj.tics = PAIN_TICS;
                mobj.reaction = 0;
                return;
            }
            if from_player {
                self.wake(index);
                self.world.mobjs[index].reaction = 0;
            }
        }
    }

    fn kill(&mut self, level: &Level, index: usize) {
        let m = self.world.mobjs[index];
        let class = THINGS[usize::from(m.kind)].class;
        {
            let mobj = &mut self.world.mobjs[index];
            mobj.flags &= !(SHOOTABLE | SOLID | FLOAT);
            mobj.health = 0;
        }
        if m.flags & COUNT_KILL != 0 {
            self.player.kills += 1;
        }
        match class {
            Class::Barrel => {
                let mobj = &mut self.world.mobjs[index];
                mobj.state = State::Exploding;
                mobj.sprite = info::S::BEXP as u16;
                mobj.kind = BARREL as u16;
                mobj.step = 0;
                mobj.frame = b'A';
                mobj.tics = DEATH_TICS;
                mobj.reaction = DEATH_TICS;
                mobj.flags |= BRIGHT;
                mobj.damage = BLAST;
            }
            Class::Monster(kind) => {
                let monster = &MONSTERS[usize::from(kind)];
                {
                    let mobj = &mut self.world.mobjs[index];
                    mobj.state = State::Dying;
                    mobj.step = 0;
                    mobj.frame = monster.death[0];
                    mobj.tics = DEATH_TICS;
                    mobj.height /= 4;
                    mobj.z = mobj.floorz;
                }
                let drop = match kind {
                    ZOMBIEMAN => Some(2007),
                    SERGEANT => Some(2001),
                    CHAINGUNNER => Some(2002),
                    _ => None,
                };
                if let Some(kind) = drop.and_then(info::thing_type) {
                    if let Some(item) = self.spawn_thing(level, kind, m.x, m.y, 0) {
                        self.world.mobjs[item].flags |= DROPPED;
                    }
                }
            }
            _ => self.world.mobjs[index].state = State::Free,
        }
    }

    fn pain(&mut self, index: usize) {
        let m = &mut self.world.mobjs[index];
        m.tics -= 1;
        if m.tics <= 0 {
            let monster = &MONSTERS[usize::from(m.monster)];
            m.state = State::Chase;
            m.tics = 1;
            m.frame = monster.walk[0];
        }
    }

    fn dying(&mut self, index: usize) {
        let m = &mut self.world.mobjs[index];
        m.tics -= 1;
        if m.tics > 0 {
            return;
        }
        let monster = &MONSTERS[usize::from(m.monster)];
        let next = usize::from(m.step) + 1;
        if next >= monster.death.len() {
            m.state = if monster.vanish { State::Free } else { State::Dead };
            return;
        }
        m.step = next as u8;
        m.frame = monster.death[next];
        m.tics = DEATH_TICS;
    }

    /// Try to move a map object to (x, y). On failure, report the special
    /// line that was in the way, if any, so monsters can open doors.
    fn move_mobj(&mut self, level: &Level, index: usize, x: Fixed, y: Fixed) -> Result<(), Option<u16>> {
        let m = self.world.mobjs[index];
        let Some(probe) = self.check(level, Some(index), x, y, m.radius, m.height, m.z, false) else {
            return Err(None);
        };
        let float = m.flags & FLOAT != 0;
        if probe.ceil - probe.floor < m.height {
            return Err(probe.door);
        }
        if !float && (probe.floor - m.z > MAX_STEP || probe.ceil - probe.floor.max(m.z) < m.height) {
            return Err(probe.door);
        }
        if !float && probe.floor - probe.dropoff > MAX_STEP {
            return Err(None);
        }
        let mobj = &mut self.world.mobjs[index];
        mobj.x = x;
        mobj.y = y;
        mobj.floorz = probe.floor;
        mobj.ceilz = probe.ceil;
        mobj.sector = probe.sector;
        if float {
            let goal = self.player.z + PLAYER_HEIGHT / 2 - mobj.height / 2;
            let dz = (goal - mobj.z).clamp(-4 * UNIT, 4 * UNIT);
            mobj.z = (mobj.z + dz).clamp(probe.floor, (probe.ceil - mobj.height).max(probe.floor));
        } else {
            mobj.z = probe.floor;
        }
        Ok(())
    }

    fn step_move(&mut self, level: &mut Level, index: usize) -> bool {
        let m = self.world.mobjs[index];
        if m.movedir == NO_DIR {
            return false;
        }
        let speed = MONSTERS[usize::from(m.monster)].speed * UNIT;
        let dir = usize::from(m.movedir);
        let (x, y) = (m.x + mul(speed, DIR_X[dir]), m.y + mul(speed, DIR_Y[dir]));
        match self.move_mobj(level, index, x, y) {
            Ok(()) => true,
            Err(Some(line)) => {
                self.monster_use(level, usize::from(line));
                false
            }
            Err(None) => false,
        }
    }

    fn try_direction(&mut self, level: &mut Level, index: usize, dir: u8) -> bool {
        self.world.mobjs[index].movedir = dir;
        if self.step_move(level, index) {
            self.world.mobjs[index].movecount = (self.rng.next() & 15) as i16;
            true
        } else {
            false
        }
    }

    fn new_direction(&mut self, level: &mut Level, index: usize) {
        let m = self.world.mobjs[index];
        let old = m.movedir;
        let turnaround = if old == NO_DIR { NO_DIR } else { (old + 4) % 8 };
        let (dx, dy) = (self.player.x - m.x, self.player.y - m.y);
        let x_dir = if dx > 10 * UNIT {
            0
        } else if dx < -10 * UNIT {
            4
        } else {
            NO_DIR
        };
        let y_dir = if dy < -10 * UNIT {
            6
        } else if dy > 10 * UNIT {
            2
        } else {
            NO_DIR
        };
        if x_dir != NO_DIR && y_dir != NO_DIR {
            let diagonal = match (x_dir, y_dir) {
                (0, 2) => 1,
                (4, 2) => 3,
                (4, 6) => 5,
                _ => 7,
            };
            if diagonal != turnaround && self.try_direction(level, index, diagonal) {
                return;
            }
        }
        let (mut first, mut second) = (x_dir, y_dir);
        if self.rng.byte() > 200 || dy.abs() > dx.abs() {
            core::mem::swap(&mut first, &mut second);
        }
        for dir in [first, second] {
            if dir != NO_DIR && dir != turnaround && self.try_direction(level, index, dir) {
                return;
            }
        }
        if old != NO_DIR && self.try_direction(level, index, old) {
            return;
        }
        let forward = self.rng.next() & 1 == 0;
        for n in 0..8u8 {
            let dir = if forward { n } else { 7 - n };
            if dir != turnaround && self.try_direction(level, index, dir) {
                return;
            }
        }
        if turnaround != NO_DIR && self.try_direction(level, index, turnaround) {
            return;
        }
        self.world.mobjs[index].movedir = NO_DIR;
    }
}
