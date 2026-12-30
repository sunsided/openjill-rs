//! Falling spike hazard entity (JN object type 38).
//!
//! Mirrors `org.jill.game.entities.obj.FallingSpikeManager` from the Java
//! reference: a spike pinned to the ceiling that falls when triggered, kills
//! the player on contact, and removes itself once it lands on a solid cell.
//!
//! A matching `Trigger` message (from a touch trigger or switch) starts the
//! fall.  A falling spike costs four health points; touching a resting one is
//! fatal.  Either way the hit uses the spike up.
//!
//! Java also removes the source of *every* trigger, even of one meant for
//! another object.  That is a bug there and not copied.
//!
//! Tile / tileset identity comes from `object_conf.json`: `tileSet = 14`,
//! `tile = 33`, `fallingSpeed = 2`, `fallingSpeedMax = 16`.  Falling speed
//! accelerates by `fallingSpeed` each tick up to `fallingSpeedMax`, mirroring
//! `FallingSpikeManager.msgUpdate`'s `ySpeed += fallingSpeed` accumulator.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use openjill_data::jn::JnObject;

use super::enemy_shared::slide_y;
use crate::asset_cache::AssetCache;

/// SHA tileset that owns the falling spike sprite.
const TILESET_INDEX: u8 = 14;

/// Tile index inside [`TILESET_INDEX`] for the falling spike.
const TILE_INDEX: u16 = 33;

/// Per-tick downward acceleration (`FallingSpikeManager.fallingSpeed`).
const FALLING_SPEED: i32 = 2;

/// Terminal fall speed cap (`FallingSpikeManager.fallingSpeedMax`).
const FALLING_SPEED_MAX: i32 = 16;

/// Health points a falling spike costs.
///
/// REVERSE-ENGINEERED: `FallingSpikeManager.killForce = -4` in
/// `object_conf.json`.
const FALLING_DAMAGE: i32 = 4;

/// Falling spike entity.
pub struct FallingSpikeEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// Current downward speed in pixels per tick; `0` while parked, positive
    /// once the trigger arms.
    y_speed: i32,
    /// `true` once the spike landed or hit the player.
    removed: bool,
    /// Pending player-kill classification armed in [`Self::on_touch`] and
    /// drained by the level loop via [`ObjectEntity::take_player_kill`].
    pending_kill: Option<DeathKind>,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live position and fall speed
    /// written back.
    origin: JnObject,
}

impl FallingSpikeEntity {
    /// Builds a falling spike from a JN object record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            // Seed the fall speed from the JN record so a mid-fall spike
            // restores; authored spikes carry y_speed = 0 (parked).
            y_speed: i32::from(item.y_speed()),
            removed: false,
            pending_kill: None,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for FallingSpikeEntity {
    /// Falls once triggered: accelerates by [`FALLING_SPEED`] per tick up to
    /// [`FALLING_SPEED_MAX`] and breaks when it cannot move any further.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        if self.removed || self.y_speed <= 0 {
            return;
        }
        let y_speed = self.y_speed;
        if slide_y(backgrounds, self.x, &mut self.y, self.w, self.h, y_speed) == 0 {
            self.removed = true;
        } else if y_speed < FALLING_SPEED_MAX {
            self.y_speed += FALLING_SPEED;
        }
    }

    /// Emits a [`RenderCommand::Blit`] for the falling spike tile while the
    /// entity is still active.
    fn draw(&self) -> Option<RenderCommand> {
        if self.removed {
            return None;
        }
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: TILE_INDEX,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Starts the fall on a matching trigger and uses it up.
    fn receive_trigger(&mut self, link_id: i32) -> bool {
        let matches = link_id == i32::from(self.origin.counter());
        if matches {
            self.y_speed = FALLING_SPEED;
        }
        matches
    }

    /// A falling spike costs [`FALLING_DAMAGE`]; a resting one is fatal.
    fn touch_damage(&self) -> i32 {
        if self.y_speed == 0 {
            i32::MAX
        } else {
            FALLING_DAMAGE
        }
    }

    /// Hurts the player and breaks.  The level loop drains the hit through
    /// [`Self::take_player_kill`].
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        if !self.removed {
            self.pending_kill = Some(DeathKind::OtherBackground);
            self.removed = true;
        }
    }

    /// Falling spikes are indestructible; weapons leave them untouched.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the entity's bounding box for collision tests.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Returns `true` once the spike landed or hit the player.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Returns the pending kill classification (and clears it) so the level
    /// loop can apply it to the player after the touch dispatch pass.
    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.pending_kill.take()
    }

    /// Snapshots the live spike for a save game, or `None` once it is gone.
    ///
    /// Persists position and the live fall speed so a mid-fall spike resumes.
    fn snapshot(&self) -> Option<JnObject> {
        if self.removed {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(obj.x_speed(), self.y_speed as i16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::{FALLING_SPEED, FALLING_SPEED_MAX, FallingSpikeEntity, TILE_INDEX, TILESET_INDEX};
    use crate::asset_cache::AssetCache;
    use openjill_core::{
        ActiveInput, BackgroundEntity, BackgroundGrid, MessageDispatcher, ObjectEntity,
        RenderCommand, RuntimeState,
    };
    use openjill_data::jn::JnFile;

    const OBJECT_RECORD_BYTES: usize = 31;

    struct SolidIf {
        solid: bool,
    }

    impl BackgroundEntity for SolidIf {
        fn draw(&self, _x: i32, _y: i32) -> Option<RenderCommand> {
            None
        }
        fn update(&mut self, _cx: i32, _cy: i32, _dispatcher: &mut MessageDispatcher) {}
        fn on_player_touch(
            &mut self,
            _player: &mut dyn ObjectEntity,
            _dispatcher: &mut MessageDispatcher,
        ) {
        }
        fn is_passthrough(&self) -> bool {
            !self.solid
        }
        fn is_climbable(&self) -> bool {
            false
        }
        fn is_stair(&self) -> bool {
            false
        }
    }

    fn open_grid(width: usize, height: usize) -> BackgroundGrid {
        let mut rows: Vec<Vec<Box<dyn BackgroundEntity>>> = Vec::with_capacity(height);
        for _ in 0..height {
            let mut row: Vec<Box<dyn BackgroundEntity>> = Vec::with_capacity(width);
            for _ in 0..width {
                row.push(Box::new(SolidIf { solid: false }));
            }
            rows.push(row);
        }
        BackgroundGrid::new(rows)
    }

    fn synthetic_falling_spike_at(x: i32, y: i32) -> openjill_data::jn::JnObject {
        let total = 128 * 64 * 2 + 2 + OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total];
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let record_off = count_off + 2;
        bytes[record_off] = 38; // object_type = FallingSpikeManager
        bytes[record_off + 1..record_off + 3].copy_from_slice(&(x as u16).to_le_bytes());
        bytes[record_off + 3..record_off + 5].copy_from_slice(&(y as u16).to_le_bytes());
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        jn.objects()[0].clone()
    }

    /// Unit under test: [`FallingSpikeEntity::receive_trigger`] and
    /// [`FallingSpikeEntity::update`].
    ///
    /// Invariants asserted: only the matching trigger starts (and uses up) the
    /// fall; the spike accelerates to at most [`FALLING_SPEED_MAX`] and is gone
    /// after it reached the bottom of the map.
    #[test]
    fn matching_trigger_makes_the_spike_fall() {
        let mut item = synthetic_falling_spike_at(32, 32);
        item.set_counter(5);
        let mut spike = FallingSpikeEntity::new(&item, &AssetCache::synthetic());
        let backgrounds = open_grid(8, 16);
        let tick = |spike: &mut FallingSpikeEntity| {
            let before = spike.bounding_box().y;
            spike.update(
                &ActiveInput::default(),
                &RuntimeState::new(),
                &backgrounds,
                &mut MessageDispatcher::new(),
            );
            spike.bounding_box().y - before
        };

        assert!(!spike.receive_trigger(4));
        assert_eq!(tick(&mut spike), 0);
        assert!(spike.receive_trigger(5));
        assert_eq!(tick(&mut spike), FALLING_SPEED);
        assert_eq!(tick(&mut spike), 2 * FALLING_SPEED);
        for _ in 0..32 {
            assert!(tick(&mut spike) <= FALLING_SPEED_MAX);
        }
        assert!(spike.should_remove());
    }

    /// A resting spike kills, a falling one costs four points, and both break.
    #[test]
    fn touching_a_spike_hurts_and_breaks_it() {
        let cache = AssetCache::synthetic();
        for (falling, damage) in [(false, i32::MAX), (true, 4)] {
            let mut spike = FallingSpikeEntity::new(&synthetic_falling_spike_at(0, 0), &cache);
            if falling {
                spike.receive_trigger(0);
            }
            assert_eq!(spike.touch_damage(), damage);
            spike.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
            assert!(spike.take_player_kill().is_some());
            assert!(spike.should_remove());
        }
    }

    /// Unit under test: [`FallingSpikeEntity::draw`] uses the SHA-verified
    /// `(tileset, tile)` pair for the active spike.
    #[test]
    fn falling_spike_draw_targets_verified_sha_tile() {
        let cache = AssetCache::synthetic();
        let spike = FallingSpikeEntity::new(&synthetic_falling_spike_at(0, 0), &cache);
        match spike.draw().expect("active spike must draw") {
            RenderCommand::Blit { tileset, tile, .. } => {
                assert_eq!(tileset, TILESET_INDEX);
                assert_eq!(tile, TILE_INDEX);
            }
            other => panic!("expected Blit, got {other:?}"),
        }
    }
}
