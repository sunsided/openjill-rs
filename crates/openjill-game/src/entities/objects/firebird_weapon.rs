//! Shot of the firebird player (JN object type 62).
//!
//! Mirrors `FirebirdWeaponManager` from the last working Java version: the
//! shot flies straight, hurts every enemy it passes, and ends at a wall.
//!
//! REVERSE-ENGINEERED: all constants come from `FirebirdWeaponManager` in the
//! Java `object_conf.json`.

use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, ObjectEntity, Rect,
    RenderCommand, RuntimeState,
};
use openjill_data::jn::JnObject;

use super::enemy_shared::slide_x;
use crate::asset_cache::AssetCache;

/// JN object type of the shot.
pub const FIREBIRD_WEAPON_TYPE: u8 = 62;
/// SHA tileset with the shot frames.
const TILESET_INDEX: u8 = 26;
/// Number of frames.
const FRAMES: u16 = 4;
/// Width and height of the shot.
const SIZE: i32 = 16;
/// Horizontal speed (`initXD`).
const X_SPEED: i32 = 8;
/// Distance from the firebird where a shot starts (`offsetX`).
const START_OFFSET_X: i32 = 24;

/// Firebird shot entity.
pub struct FirebirdWeaponEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Horizontal speed.
    x_speed: i32,
    /// Animation frame.
    frame: u16,
    /// `true` once the shot hit a wall or left the view.
    removed: bool,
    /// The JN record this entity was built from.
    origin: JnObject,
}

/// Builds the `SpawnAt` payload for a shot fired by a firebird at `(x, y)` that
/// faces `direction` (`-1` or `1`).
pub fn shot_from(x: i32, y: i32, direction: i32) -> MessagePayload {
    MessagePayload::SpawnAt {
        object_type: FIREBIRD_WEAPON_TYPE,
        x: x + START_OFFSET_X * direction,
        y,
        xd: X_SPEED * direction,
        yd: 0,
    }
}

impl FirebirdWeaponEntity {
    /// Builds a shot from a JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self::from_record(item)
    }

    /// Builds a shot from a JN record.
    pub fn from_record(item: &JnObject) -> Self {
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            x_speed: i32::from(item.x_speed()),
            frame: 0,
            removed: false,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for FirebirdWeaponEntity {
    /// Flies on until something solid stops it.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        self.frame = (self.frame + 1) % FRAMES;
        self.removed |= slide_x(backgrounds, &mut self.x, self.y, SIZE, SIZE, self.x_speed) == 0;
    }

    /// Draws the current frame.
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: self.frame,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// The shot does not touch the player.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// No-op: the shot passes through whatever it hits.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The shot hurts killable enemies.
    fn is_projectile(&self) -> bool {
        true
    }

    /// A shot that left the view is lost.
    fn on_out_of_view(&mut self) {
        self.removed = true;
    }

    /// Returns the sprite rectangle.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, SIZE, SIZE)
    }

    /// Returns `true` once the shot is gone.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Snapshots a flying shot for a save game.
    fn snapshot(&self) -> Option<JnObject> {
        if self.removed {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, obj.y_speed());
        Some(obj)
    }
}
