//! Thrown spinning blade (JN object type 50).
//!
//! Mirrors `org.jill.game.entities.obj.BladeManager` from the last working
//! Java version.  The blade bounces off walls and floors, cuts through every
//! enemy it touches, and breaks `BREAKWALL` cells.  It ends after 63 ticks
//! (each broken wall costs 11 of them), out of view, or when the player
//! touches it.  The player keeps the inventory item, so one blade per carried
//! item can fly at a time.
//!
//! REVERSE-ENGINEERED: all constants come from `BladeManager` in the Java
//! `object_conf.json`.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundEntity, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload,
    MessageType, ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use openjill_data::dma::DmaFile;
use openjill_data::jn::JnObject;

use super::enemy_shared::{fly_y, slide_x, slide_y};
use crate::asset_cache::AssetCache;

/// JN object type of the blade.
pub const BLADE_TYPE: u8 = 50;
/// SHA tileset with the blade frames.
const TILESET_INDEX: u8 = 45;
/// Number of blade frames, played backwards.
const FRAMES: i32 = 4;
/// Width and height of a blade sprite.
const SIZE: u16 = 16;
/// Distance from the player where a thrown blade starts (`initX`).
const START_OFFSET_X: i32 = 8;
/// Drop below the player's top edge where a thrown blade starts (`initY`).
const START_OFFSET_Y: i32 = 2;
/// Horizontal speed (`initXD`).
const X_SPEED: i32 = 6;
/// Age that ends the blade (`subStateToRemoveMe`).
const MAX_AGE: i32 = 63;
/// Last age at which the blade ignores the player (`subStateLaunchEnd`).
const LAUNCH_END: i32 = 7;
/// Ticks of life a broken wall costs (`hitBlockSubStateIncrease`).
const WALL_AGE: i32 = 11;
/// DMA name of the breakable wall (`breakWallBlockName`).
const WALL_NAME: &str = "BREAKWALL";
/// DMA name of the cell that replaces it (`replaceBlockName`).
const OPEN_NAME: &str = "0";

/// Thrown blade entity.
pub struct BladeEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Horizontal speed; changes sign at walls.
    x_speed: i32,
    /// Vertical speed; grows by one per tick and changes sign on a bounce.
    y_speed: i32,
    /// Animation frame, counts down.
    frame: i32,
    /// Ticks since the throw plus [`WALL_AGE`] per broken wall.
    age: i32,
    /// `true` once the blade is gone.
    removed: bool,
    /// Map code of a breakable wall, when the DMA has one.
    wall_code: Option<u16>,
    /// Map code that replaces a broken wall.
    open_code: u16,
}

/// Builds the `SpawnAt` payload for a blade thrown by a player at `(x, y)`
/// that faces `direction` (`-1` or `1`).
pub fn throw_from(x: i32, y: i32, direction: i32) -> MessagePayload {
    MessagePayload::SpawnAt {
        object_type: BLADE_TYPE,
        x: x + START_OFFSET_X * direction,
        y: y + START_OFFSET_Y,
        xd: X_SPEED * direction,
        yd: 0,
    }
}

impl BladeEntity {
    /// Builds a flying blade from a saved JN record.
    pub fn new(item: &JnObject, cache: &AssetCache) -> Self {
        Self {
            y_speed: i32::from(item.y_speed()),
            frame: i32::from(item.counter()).clamp(0, FRAMES - 1),
            age: i32::from(item.sub_state()),
            ..Self::thrown(
                i32::from(item.x()),
                i32::from(item.y()),
                i32::from(item.x_speed()),
                &cache.dma,
            )
        }
    }

    /// Builds a freshly thrown blade.
    pub fn thrown(x: i32, y: i32, x_speed: i32, dma: &DmaFile) -> Self {
        let code = |name| dma.get_by_name(name).map(|entry| entry.map_code());
        Self {
            x,
            y,
            x_speed,
            y_speed: 0,
            frame: 0,
            age: 0,
            removed: false,
            wall_code: code(WALL_NAME),
            open_code: code(OPEN_NAME).unwrap_or(0),
        }
    }

    /// Opens every breakable wall the next move can reach.  Returns `true`
    /// when there was one.
    fn break_walls(&self, grid: &BackgroundGrid, dispatcher: &mut MessageDispatcher) -> bool {
        let size = i32::from(SIZE);
        let (x, y) = (self.x + self.x_speed, self.y + self.y_speed);
        let mut broke = false;
        for cell_x in x.div_euclid(BLOCK_SIZE_I)..=(x + size).div_euclid(BLOCK_SIZE_I) {
            for cell_y in y.div_euclid(BLOCK_SIZE_I)..=(y + size).div_euclid(BLOCK_SIZE_I) {
                let code = usize::try_from(cell_x)
                    .ok()
                    .zip(usize::try_from(cell_y).ok())
                    .and_then(|(cx, cy)| grid.get(cx, cy))
                    .and_then(BackgroundEntity::dma_map_code);
                if code.is_some() && code == self.wall_code {
                    broke = true;
                    dispatcher.send(
                        MessageType::Background,
                        MessagePayload::SetBackground {
                            cell_x,
                            cell_y,
                            map_code: self.open_code,
                        },
                    );
                }
            }
        }
        broke
    }
}

impl ObjectEntity for BladeEntity {
    /// Breaks walls or moves and bounces.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        self.frame = (self.frame + FRAMES - 1) % FRAMES;
        self.age += 1;
        self.removed |= self.age >= MAX_AGE;

        // The walls open at the end of the tick; moving now would bounce off
        // them, so the blade flies on in the next tick.
        if self.break_walls(backgrounds, dispatcher) {
            self.age += WALL_AGE;
            return;
        }

        let (w, h) = (i32::from(SIZE), i32::from(SIZE));
        if slide_x(backgrounds, &mut self.x, self.y, w, h, self.x_speed) == 0 {
            self.x_speed = -self.x_speed;
        }
        self.y_speed += 1;
        let slide = if self.y_speed > 0 { fly_y } else { slide_y };
        if slide(backgrounds, self.x, &mut self.y, w, h, self.y_speed) == 0 {
            self.y_speed = -self.y_speed;
        }
    }

    /// Draws the current spin frame.
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: self.frame as u16,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// The player takes the blade back, except right after the throw.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        self.removed |= self.age > LAUNCH_END;
    }

    /// No-op: the blade cuts through whatever it hits.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The blade hurts killable enemies.
    fn is_projectile(&self) -> bool {
        true
    }

    /// The blade is lost once it is out of view, so the next one can be thrown.
    fn on_out_of_view(&mut self) {
        self.removed = true;
    }

    /// Returns the sprite rectangle.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, i32::from(SIZE), i32::from(SIZE))
    }

    /// Returns `true` once the blade is gone.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Snapshots a flying blade for a save game.
    fn snapshot(&self) -> Option<JnObject> {
        if self.removed {
            return None;
        }
        let mut obj = JnObject::spawned(BLADE_TYPE, self.x as u16, self.y as u16, SIZE, SIZE);
        obj.set_speed(self.x_speed as i16, self.y_speed as i16);
        obj.set_counter(self.frame as i16);
        obj.set_sub_state(self.age as u16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::backgrounds::make_background_entity;

    /// Ticks `blade` once in `grid`.
    fn tick(blade: &mut BladeEntity, grid: &BackgroundGrid) {
        blade.update(
            &ActiveInput::new(),
            &RuntimeState::new(),
            grid,
            &mut MessageDispatcher::new(),
        );
    }

    /// Unit under test: [`BladeEntity::update`] in a closed room.
    ///
    /// Preconditions: an open 8x8 room with a solid column and a solid row at
    /// its end; the blade flies right.
    ///
    /// Invariants asserted: the blade bounces off the wall and the floor
    /// without entering them, and it is gone at the end of its life.  The
    /// player catches it only after the launch.
    #[test]
    fn blade_bounces_and_ends() {
        // One solid tile: map code 1, tile 0, tileset 7, flags 0, name "W".
        let dma = DmaFile::from_bytes(vec![1, 0, 0, 7, 0, 0, 1, b'W']).expect("DMA parses");
        let cells = |y: usize| {
            (0..9)
                .map(move |x| u16::from(x == 8 || y == 8))
                .collect::<Vec<_>>()
        };
        let grid = BackgroundGrid::new(
            (0..9)
                .map(|y| {
                    cells(y)
                        .into_iter()
                        .map(|code| make_background_entity(code, &dma))
                        .collect()
                })
                .collect(),
        );
        let mut blade = BladeEntity::thrown(64, 64, X_SPEED, &dma);
        blade.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert!(!blade.should_remove(), "launching blade ignores the player");
        let (mut left, mut up) = (false, false);
        for _ in 0..MAX_AGE - 1 {
            tick(&mut blade, &grid);
            assert!(blade.x <= 112 && blade.y <= 112, "blade is in a wall");
            left |= blade.x_speed < 0;
            up |= blade.y_speed < 0;
        }
        assert!(left && up, "no bounce");
        assert!(!blade.should_remove());
        tick(&mut blade, &grid);
        assert!(blade.should_remove());
    }
}
