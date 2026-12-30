//! Rolling rock hazard entity (JN object type 35).
//!
//! Mirrors `org.jill.game.entities.obj.RollingRockManager` from the Java
//! reference: the rock rolls until it hits a wall, pauses for a tick, and
//! rolls back.  It rolls off ledges, falls with growing speed, and always
//! continues to the right after landing.
//!
//! Tile / tileset identity comes from `object_conf.json`: `tileSet = 14`,
//! `tile = 24`, `numberTileSet = 4`, `counterFall = 0`, `counterMoveMax = 3`,
//! `counterMoveValue = 1`, `xSpeedFall = 4`.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use openjill_data::jn::JnObject;

use crate::asset_cache::AssetCache;
use crate::entities::objects::enemy_shared::{slide_x, slide_y};

/// SHA tileset that owns the rolling-rock frames.
///
/// REVERSE-ENGINEERED: `RollingRockManager.tileSet = 14` in
/// `object_conf.json`. Tileset 14 is multi-purpose (45 tiles total, shared
/// with falling spikes, keys, etc.); rolling rock uses tiles 24-27. Not
/// derivable from SHA structure; future engine config file should expose
/// this.
const TILESET_INDEX: u8 = 14;

/// Base tile index for the four rolling-rock animation frames.
///
/// REVERSE-ENGINEERED: `RollingRockManager.tile = 24` in `object_conf.json`.
const TILE_BASE: u16 = 24;

/// Number of distinct frames in the animation.
///
/// REVERSE-ENGINEERED: `RollingRockManager.numberTileSet = 4` in
/// `object_conf.json`. Verified at construction by
/// [`AssetCache::assert_tile_subset`].
const NUMBER_TILE_SET: u16 = 4;

/// Counter slot reserved for the airborne / falling sprite.
///
/// REVERSE-ENGINEERED: `RollingRockManager.counterFall = 0` in
/// `object_conf.json`.
const COUNTER_FALL: i32 = 0;

/// Rolling animation counter cap.
///
/// REVERSE-ENGINEERED: `RollingRockManager.counterMoveMax = 3` in
/// `object_conf.json`.
const COUNTER_MOVE_MAX: i32 = 3;

/// Counter value the animation wraps to after exceeding [`COUNTER_MOVE_MAX`].
///
/// REVERSE-ENGINEERED: `RollingRockManager.counterMoveValue = 1` in
/// `object_conf.json`.
const COUNTER_MOVE_VALUE: i32 = 1;

/// Fall acceleration, also the first step of a fall.
///
/// REVERSE-ENGINEERED: `RollingRockManager.ySpeedFall = 2` in
/// `object_conf.json`.
const Y_SPEED_FALL: i32 = 2;

/// Fastest fall in pixels per tick.
///
/// REVERSE-ENGINEERED: `RollingRockManager.ySpeedMax = 12` in
/// `object_conf.json`.
const Y_SPEED_MAX: i32 = 12;

/// Per-tick horizontal motion in pixels.
///
/// REVERSE-ENGINEERED: `RollingRockManager.xSpeedFall = 4` in
/// `object_conf.json`.
const X_SPEED_FALL: i32 = 4;

/// Rolling rock entity.
pub struct RollingRockEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// Horizontal speed in pixels per tick; `0` while the rock picks a
    /// direction.
    x_speed: i32,
    /// Fall speed in pixels per tick; `0` on the ground.
    y_speed: i32,
    /// Animation frame: [`COUNTER_FALL`] until the first landing and in the
    /// air, else `1..=COUNTER_MOVE_MAX`.
    counter: i32,
    /// Pending player-kill classification armed in [`Self::on_touch`] and
    /// drained by the level loop via [`ObjectEntity::take_player_kill`].
    pending_kill: Option<DeathKind>,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live position and roll direction
    /// written back.
    origin: JnObject,
}

impl RollingRockEntity {
    /// Builds a rolling rock from a JN object record.
    pub fn new(item: &JnObject, cache: &AssetCache) -> Self {
        cache.assert_tile_subset(
            TILESET_INDEX,
            TILE_BASE + NUMBER_TILE_SET,
            "RollingRockEntity NUMBER_TILE_SET",
        );
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            x_speed: i32::from(item.x_speed()),
            y_speed: i32::from(item.y_speed()),
            counter: i32::from(item.counter()),
            pending_kill: None,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for RollingRockEntity {
    /// Rolls, then falls, like Java `msgUpdate`.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        let (w, h, y) = (self.w, self.h, self.y);
        let mut roll = |dx| slide_x(backgrounds, &mut self.x, y, w, h, dx) != 0;
        if self.x_speed == 0 {
            // At rest or stopped by a wall: go right if there is room.
            self.x_speed = if roll(X_SPEED_FALL) {
                X_SPEED_FALL
            } else {
                -X_SPEED_FALL
            };
        } else if !roll(self.x_speed) {
            self.x_speed = 0;
        } else if self.counter != COUNTER_FALL {
            self.counter += 1;
            if self.counter > COUNTER_MOVE_MAX {
                self.counter = COUNTER_MOVE_VALUE;
            }
        }

        let dy = self.y_speed.max(Y_SPEED_FALL);
        if slide_y(backgrounds, self.x, &mut self.y, w, h, dy) != 0 {
            self.counter = COUNTER_FALL;
            self.y_speed = (self.y_speed + Y_SPEED_FALL).min(Y_SPEED_MAX);
        } else if self.y_speed > 0 {
            self.y_speed = 0;
            self.counter = COUNTER_MOVE_VALUE;
            self.x_speed = X_SPEED_FALL;
        }
    }

    /// Emits a [`RenderCommand::Blit`] for the current animation frame.
    fn draw(&self) -> Option<RenderCommand> {
        let frame = self.counter.clamp(0, (NUMBER_TILE_SET as i32) - 1) as u16;
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: TILE_BASE + frame,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Arms a [`DeathKind::Enemy`] kill that the level loop drains
    /// via [`Self::take_player_kill`] and applies to the player.  No direct
    /// `DieRestartLevel` dispatch: the player's `Die` sub-state fires it once
    /// the die animation finishes.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        self.pending_kill = Some(DeathKind::Enemy);
    }

    /// Rolling rocks are indestructible; weapons leave them untouched.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the entity's bounding box for collision tests.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Returns the pending kill classification (and clears it) so the level
    /// loop can apply it to the player after the touch dispatch pass.
    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.pending_kill.take()
    }

    /// Snapshots the live rolling rock for a save game (always persisted).
    ///
    /// Persists position, speeds and animation frame.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, self.y_speed as i16);
        obj.set_counter(self.counter as i16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::{RollingRockEntity, TILE_BASE, TILESET_INDEX, X_SPEED_FALL};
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

    /// Builds a grid where row `floor_row` is entirely solid and everything
    /// else is open air.  Use this to give the rock something to roll on.
    fn grid_with_floor_row(width: usize, height: usize, floor_row: usize) -> BackgroundGrid {
        let mut rows: Vec<Vec<Box<dyn BackgroundEntity>>> = Vec::with_capacity(height);
        for y in 0..height {
            let mut row: Vec<Box<dyn BackgroundEntity>> = Vec::with_capacity(width);
            for _ in 0..width {
                row.push(Box::new(SolidIf {
                    solid: y == floor_row,
                }));
            }
            rows.push(row);
        }
        BackgroundGrid::new(rows)
    }

    /// Replaces cell `(x, y)` with a wall for the
    /// wall test.
    fn set_solid(grid: &mut BackgroundGrid, x: usize, y: usize, solid: bool) {
        grid.cells[y][x] = Box::new(SolidIf { solid });
    }

    fn synthetic_rock_at(x: i32, y: i32) -> openjill_data::jn::JnObject {
        let total = 128 * 64 * 2 + 2 + OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total];
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let record_off = count_off + 2;
        bytes[record_off] = 35; // object_type = RollingRockManager
        bytes[record_off + 1..record_off + 3].copy_from_slice(&(x as u16).to_le_bytes());
        bytes[record_off + 3..record_off + 5].copy_from_slice(&(y as u16).to_le_bytes());
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        jn.objects()[0].clone()
    }

    /// Ticks `rock` once and returns its position.
    fn tick(rock: &mut RollingRockEntity, grid: &BackgroundGrid) -> (i32, i32) {
        rock.update(
            &ActiveInput::default(),
            &RuntimeState::new(),
            grid,
            &mut MessageDispatcher::new(),
        );
        (rock.bounding_box().x, rock.bounding_box().y)
    }

    /// Unit under test: [`RollingRockEntity::update`] at a wall.
    ///
    /// Preconditions: a rock at rest stands on a floor with a wall to its right.
    ///
    /// Invariants asserted: it cannot go right, so it rolls left from the next
    /// tick on.
    #[test]
    fn rock_turns_at_a_wall() {
        let mut rock = RollingRockEntity::new(&synthetic_rock_at(32, 32), &AssetCache::synthetic());
        let mut grid = grid_with_floor_row(8, 6, 3);
        set_solid(&mut grid, 3, 2, true);
        assert_eq!(tick(&mut rock, &grid), (32, 32));
        assert_eq!(tick(&mut rock, &grid), (32 - X_SPEED_FALL, 32));
    }

    /// Unit under test: [`RollingRockEntity::update`] in the air.
    ///
    /// Preconditions: a rock rolls left in the air, 64 pixels above a floor.
    ///
    /// Invariants asserted: it falls faster every tick, lands flush on the
    /// floor, and rolls right from there.
    #[test]
    fn rock_falls_and_rolls_right_after_landing() {
        let mut item = synthetic_rock_at(160, 0);
        item.set_speed(-X_SPEED_FALL as i16, 0);
        let mut rock = RollingRockEntity::new(&item, &AssetCache::synthetic());
        let grid = grid_with_floor_row(32, 6, 5);
        let mut y = [0; 4];
        for y in &mut y {
            *y = tick(&mut rock, &grid).1;
        }
        assert_eq!(y, [2, 4, 8, 14]);
        for _ in 0..10 {
            tick(&mut rock, &grid);
        }
        let (x, y) = tick(&mut rock, &grid);
        assert_eq!(y, 64);
        assert_eq!(tick(&mut rock, &grid), (x + X_SPEED_FALL, 64));
    }

    /// Unit under test: [`RollingRockEntity::draw`] selects a tile in the
    /// SHA-verified animation range.
    #[test]
    fn rolling_rock_draw_targets_verified_sha_range() {
        let cache = AssetCache::synthetic();
        let rock = RollingRockEntity::new(&synthetic_rock_at(0, 0), &cache);
        match rock.draw().expect("rock must draw") {
            RenderCommand::Blit { tileset, tile, .. } => {
                assert_eq!(tileset, TILESET_INDEX);
                assert!(
                    (TILE_BASE..TILE_BASE + 4).contains(&tile),
                    "rolling rock tile must fall in {TILE_BASE}..{}",
                    TILE_BASE + 4
                );
            }
            other => panic!("expected Blit, got {other:?}"),
        }
    }
}
