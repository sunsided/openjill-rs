//! Burst of fire on a burned player (JN object type 37).
//!
//! Mirrors `HitFireManager` from the Java reference: a short, harmless
//! animation that flames and lava start at the player's position.

use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use openjill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// JN object type of the burst.
pub const HIT_FIRE_TYPE: u8 = 37;
/// SHA tileset with the burst frames.
///
/// REVERSE-ENGINEERED: `HitFireManager.tileSet = 14` in `object_conf.json`.
const TILESET_INDEX: u8 = 14;
/// Tiles of the animation, one per tick: the fire shrinks and grows again.
///
/// REVERSE-ENGINEERED: `HitFireManager.tile = 28`, `numberTileSet = 5`,
/// ordered as `HitFireManager.init` does.
const FRAMES: [u16; 9] = [32, 31, 30, 29, 28, 29, 30, 31, 32];

/// Burst entity.
pub struct HitFireEntity {
    /// Index into [`FRAMES`]; past the end the burst is over.
    frame: usize,
    /// The JN record this entity was built from.
    origin: JnObject,
}

/// Starts a burst at `player`, the bounding box of the burned player.
pub fn burn(player: Rect, dispatcher: &mut MessageDispatcher) {
    dispatcher.send(
        MessageType::CreateObject,
        MessagePayload::SpawnAt {
            object_type: HIT_FIRE_TYPE,
            x: player.x,
            y: player.y,
            xd: 0,
            yd: 0,
        },
    );
}

impl HitFireEntity {
    /// Builds a burst from a JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self::from_record(item)
    }

    /// Builds a burst from a JN record.
    pub fn from_record(item: &JnObject) -> Self {
        Self {
            frame: usize::try_from(item.counter()).unwrap_or(0),
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for HitFireEntity {
    /// Advances the animation.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        self.frame += 1;
    }

    /// Draws the current frame.
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: *FRAMES.get(self.frame)?,
            x: i32::from(self.origin.x()),
            y: i32::from(self.origin.y()),
            opaque: false,
            clip: None,
        })
    }

    /// The burst is only for show.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// The burst cannot be killed.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the sprite rectangle.
    fn bounding_box(&self) -> Rect {
        Rect::new(
            i32::from(self.origin.x()),
            i32::from(self.origin.y()),
            i32::from(self.origin.width()),
            i32::from(self.origin.height()),
        )
    }

    /// Returns `true` after the last frame.
    fn should_remove(&self) -> bool {
        self.frame >= FRAMES.len()
    }

    /// Snapshots a running burst for a save game.
    fn snapshot(&self) -> Option<JnObject> {
        if self.should_remove() {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_counter(self.frame as i16);
        Some(obj)
    }
}
