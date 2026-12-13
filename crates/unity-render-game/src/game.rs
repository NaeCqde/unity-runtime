//! The match rules as pure state transitions, so they are unit-testable without a GPU or a window.
//!
//! [`GameState::step`] advances one frame: it moves the player along a camera-relative direction with gravity and jumping, collects nearby orbs, chases the player with the enemies (penalising time on contact while the invulnerability window is up) and runs the countdown that decides win or loss. Everything here is plain arithmetic over [`Handles`]; the renderer and window loop only read the resulting positions and flags.

use crate::world::{Handles, ARENA_HALF};

/// Countdown length of one match, in seconds.
pub const TIME_LIMIT: f32 = 90.0;
/// Base horizontal speed of the player, units per second.
pub const BASE_SPEED: f32 = 6.0;
/// Speed multiplier while sprinting.
pub const SPRINT_MULT: f32 = 1.8;
/// Downward acceleration applied each frame, units per second squared.
pub const GRAVITY: f32 = 20.0;
/// Upward velocity granted by a jump.
pub const JUMP_V: f32 = 7.0;
/// Horizontal distance at which an orb is collected.
pub const COLLECT_R: f32 = 1.4;
/// Enemy chase speed, units per second.
pub const ENEMY_SPEED: f32 = 3.0;
/// Distance at which an enemy touches the player and costs time.
pub const TOUCH_R: f32 = 1.6;
/// Seconds subtracted from the clock on a hit.
pub const HIT_PENALTY: f32 = 5.0;
/// Length of the invulnerability window after a hit, seconds.
pub const INVULN: f32 = 1.5;

/// One frame of player intent, already expressed in world space by the caller (camera-relative for movement).
#[derive(Clone, Copy, Default)]
pub struct Input {
    pub move_x: f32,
    pub move_z: f32,
    pub jump: bool,
    pub sprint: bool,
}

/// What one [`GameState::step`] changed beyond position, so the loop can react (sound, flash) without re-deriving it.
#[derive(Default)]
pub struct StepEvents {
    pub collected: Vec<usize>,
    pub hit: bool,
}

/// The mutable match state: player transform and velocity, camera orbit is owned by the app's [`unity_render_core::camera::Camera`], plus score, clock, orb/enemy status and win/loss flags.
pub struct GameState {
    pub player: [f32; 3],
    pub vel_y: f32,
    pub grounded: bool,
    pub score: i32,
    pub time_left: f32,
    pub won: bool,
    pub lost: bool,
    pub orb_taken: Vec<bool>,
    pub enemy_pos: Vec<[f32; 3]>,
    pub invuln: f32,
}

impl GameState {
    /// A fresh match with the player at centre and every orb present.
    pub fn new(handles: &Handles) -> Self {
        Self {
            player: [0.0, crate::world::ACTOR_HEIGHT, 0.0],
            vel_y: 0.0,
            grounded: true,
            score: 0,
            time_left: TIME_LIMIT,
            won: false,
            lost: false,
            orb_taken: vec![false; handles.orbs.len()],
            enemy_pos: handles.enemies.iter().map(|e| e.home).collect(),
            invuln: 0.0,
        }
    }

    /// Restart the match in place.
    pub fn reset(&mut self, handles: &Handles) {
        *self = Self::new(handles);
    }

    /// Advance one frame by `dt` seconds under `input`, returning what changed. Frozen once won or lost.
    pub fn step(&mut self, dt: f32, input: &Input, handles: &Handles) -> StepEvents {
        let mut events = StepEvents::default();
        if self.won || self.lost {
            return events;
        }

        // Horizontal movement along the camera-relative direction, clamped to the arena.
        let speed = BASE_SPEED * if input.sprint { SPRINT_MULT } else { 1.0 };
        let len = (input.move_x * input.move_x + input.move_z * input.move_z).sqrt();
        if len > 1e-4 {
            self.player[0] += input.move_x / len * speed * dt;
            self.player[2] += input.move_z / len * speed * dt;
        }
        self.player = clamp_to_arena(self.player);

        // Gravity and jumping.
        if input.jump && self.grounded {
            self.vel_y = JUMP_V;
            self.grounded = false;
        }
        self.vel_y -= GRAVITY * dt;
        self.player[1] += self.vel_y * dt;
        if self.player[1] <= crate::world::ACTOR_HEIGHT {
            self.player[1] = crate::world::ACTOR_HEIGHT;
            self.vel_y = 0.0;
            self.grounded = true;
        }

        // Collect orbs within range.
        for (i, orb) in handles.orbs.iter().enumerate() {
            if self.orb_taken[i] {
                continue;
            }
            let dx = self.player[0] - orb.home[0];
            let dz = self.player[2] - orb.home[2];
            if dx * dx + dz * dz < COLLECT_R * COLLECT_R {
                self.orb_taken[i] = true;
                self.score += 1;
                events.collected.push(i);
            }
        }
        if self.orb_taken.iter().all(|t| *t) {
            self.won = true;
        }

        // Enemies chase and touch.
        self.invuln = (self.invuln - dt).max(0.0);
        for (i, enemy) in handles.enemies.iter().enumerate() {
            self.enemy_pos[i] = chase(
                self.enemy_pos[i],
                [self.player[0], enemy.home[1], self.player[2]],
                ENEMY_SPEED,
                dt,
                TOUCH_R,
            );
            let dx = self.enemy_pos[i][0] - self.player[0];
            let dz = self.enemy_pos[i][2] - self.player[2];
            if dx * dx + dz * dz < TOUCH_R * TOUCH_R && self.invuln <= 0.0 {
                self.time_left -= HIT_PENALTY;
                self.invuln = INVULN;
                events.hit = true;
            }
        }

        // Countdown decides the loss.
        self.time_left -= dt;
        if self.time_left <= 0.0 {
            self.time_left = 0.0;
            self.lost = true;
        }
        events
    }

    /// Number of orbs still on the field.
    pub fn orbs_left(&self) -> usize {
        self.orb_taken.iter().filter(|t| !**t).count()
    }
}

/// Keep a position inside the square arena, leaving a one-unit margin for the actor radius.
pub fn clamp_to_arena(p: [f32; 3]) -> [f32; 3] {
    let lim = ARENA_HALF - 1.0;
    [p[0].clamp(-lim, lim), p[1], p[2].clamp(-lim, lim)]
}

/// Move `from` toward `to` at `speed` for `dt`, stopping `stop_r` short so chasers never overlap the target exactly.
pub fn chase(from: [f32; 3], to: [f32; 3], speed: f32, dt: f32, stop_r: f32) -> [f32; 3] {
    let dx = to[0] - from[0];
    let dz = to[2] - from[2];
    let dist = (dx * dx + dz * dz).sqrt();
    if dist <= stop_r || dist < 1e-5 {
        return from;
    }
    let step = (speed * dt).min(dist - stop_r);
    [
        from[0] + dx / dist * step,
        from[1],
        from[2] + dz / dist * step,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::build;

    fn handles() -> Handles {
        build(7).1
    }

    #[test]
    fn new_match_starts_centre_with_all_orbs_and_full_clock() {
        let h = handles();
        let s = GameState::new(&h);
        assert_eq!(s.player, [0.0, crate::world::ACTOR_HEIGHT, 0.0]);
        assert_eq!(s.score, 0);
        assert!((s.time_left - TIME_LIMIT).abs() < 1e-4);
        assert_eq!(s.orbs_left(), h.orbs.len());
        assert!(!s.won && !s.lost);
    }

    #[test]
    fn movement_stays_inside_the_arena() {
        let h = handles();
        let mut s = GameState::new(&h);
        for _ in 0..600 {
            s.step(
                1.0 / 60.0,
                &Input {
                    move_x: 1.0,
                    move_z: 1.0,
                    jump: false,
                    sprint: true,
                },
                &h,
            );
        }
        let lim = ARENA_HALF - 1.0;
        assert!(s.player[0].abs() <= lim + 1e-3);
        assert!(s.player[2].abs() <= lim + 1e-3);
    }

    #[test]
    fn jumping_returns_to_the_ground() {
        let h = handles();
        let mut s = GameState::new(&h);
        s.step(
            1.0 / 60.0,
            &Input {
                jump: true,
                ..Default::default()
            },
            &h,
        );
        assert!(s.player[1] > crate::world::ACTOR_HEIGHT);
        assert!(!s.grounded);
        for _ in 0..240 {
            s.step(1.0 / 60.0, &Input::default(), &h);
        }
        assert!(s.grounded);
        assert!((s.player[1] - crate::world::ACTOR_HEIGHT).abs() < 1e-3);
    }

    #[test]
    fn collecting_an_orb_scores_and_removes_it() {
        let h = handles();
        let mut s = GameState::new(&h);
        let orb = h.orbs[0];
        s.player[0] = orb.home[0];
        s.player[2] = orb.home[2];
        let events = s.step(1.0 / 60.0, &Input::default(), &h);
        assert_eq!(events.collected, vec![0]);
        assert_eq!(s.score, 1);
        assert_eq!(s.orbs_left(), h.orbs.len() - 1);
    }

    #[test]
    fn chasing_an_enemy_moves_toward_but_not_past_it() {
        let from = [0.0, 1.0, 0.0];
        let to = [4.0, 1.0, 0.0];
        let moved = chase(from, to, 2.0, 1.0, 1.5);
        assert!(moved[0] > from[0] && moved[0] < to[0]);
        // A second step from just short of the stop radius must not overshoot it.
        let near = chase(to, from, 2.0, 1.0, 1.5);
        assert!(near[0] < to[0]);
    }

    #[test]
    fn enemy_contact_costs_time_and_then_respects_invulnerability() {
        let h = handles();
        let mut s = GameState::new(&h);
        s.enemy_pos[0] = [s.player[0], s.enemy_pos[0][1], s.player[2]];
        let before = s.time_left;
        let events = s.step(1.0 / 60.0, &Input::default(), &h);
        assert!(events.hit);
        assert!(s.time_left < before);
        assert!(s.invuln > 0.0);
        // Immediate second contact within the window costs nothing extra.
        s.enemy_pos[0] = [s.player[0], s.enemy_pos[0][1], s.player[2]];
        let after_first = s.time_left;
        let events2 = s.step(1.0 / 60.0, &Input::default(), &h);
        assert!(!events2.hit);
        assert!((s.time_left - (after_first - 1.0 / 60.0)).abs() < 1e-3);
    }

    #[test]
    fn collecting_every_orb_wins() {
        let h = handles();
        let mut s = GameState::new(&h);
        for orb in &h.orbs {
            s.player[0] = orb.home[0];
            s.player[2] = orb.home[2];
            s.step(1.0 / 60.0, &Input::default(), &h);
        }
        assert!(s.won);
        assert_eq!(s.score, h.orbs.len() as i32);
    }

    #[test]
    fn clock_running_out_loses() {
        let h = handles();
        let mut s = GameState::new(&h);
        for _ in 0..(TIME_LIMIT as usize * 60 + 5) {
            s.step(1.0 / 60.0, &Input::default(), &h);
        }
        assert!(s.lost);
        assert_eq!(s.time_left, 0.0);
    }

    #[test]
    fn world_has_unique_dynamic_geometry_ids_and_expected_counts() {
        let (scene, h) = build(7);
        // The ids the game addresses by: every orb, enemy and the default capsule body.
        let dyn_ids: Vec<u64> = h
            .orbs
            .iter()
            .map(|o| o.geometry_id)
            .chain(h.enemies.iter().map(|e| e.geometry_id))
            .chain(std::iter::once(h.player_geo))
            .collect();
        // Every dynamic object carries an explicit id and they are all distinct.
        assert_eq!(dyn_ids.len(), h.orbs.len() + h.enemies.len() + 1);
        let mut sorted = dyn_ids.clone();
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(sorted.len(), before, "dynamic geometry ids must be unique");
        // Each dynamic id is present on exactly one mesh, so a single-instance batch can address it.
        for id in &dyn_ids {
            let hits = scene
                .meshes
                .iter()
                .filter(|m| m.geometry_id == Some(*id))
                .count();
            assert_eq!(hits, 1, "dynamic id {id} must appear on exactly one mesh");
        }
        // Static decor shares primitive ids, so total distinct ids is fewer than mesh count.
        assert!(scene.meshes.len() > dyn_ids.len());
    }
}
