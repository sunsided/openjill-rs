//! Collapsing ceiling hazard entity (JN object type 25).
//!
//! Mirrors `org.jill.game.entities.obj.CollapsingCeilingManager` from the Java
//! reference: a matching `Trigger` message makes the block drop at a fixed
//! rate.  It fills every cell it passes with the tile above its start and
//! disappears when the next cell is solid.  Touching it does no harm; the
//! danger is the shaft it closes.
//!
//! Tile / tileset identity comes from `object_conf.json`:
//! `tileSet = 14`, `tile = 16`, `speedFall = 4`.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundEntity, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload,
    MessageType, ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use openjill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset that owns the falling-block frame.
const TILESET_INDEX: u8 = 14;

/// Tile index inside [`TILESET_INDEX`] for the falling block.
const TILE_INDEX: u16 = 16;

/// Per-tick downward motion in pixels (`CollapsingCeilingManager.speedFall`).
const SPEED_FALL: i32 = 4;

/// Collapsing ceiling entity.
pub struct CollapsingCeilingEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// `true` once a matching trigger arrived.
    triggered: bool,
    /// `true` once the falling block lands on a solid cell and the level loop
    /// should drop it from the active object list.
    removed: bool,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live (possibly fallen) position
    /// written back.
    origin: JnObject,
}

impl CollapsingCeilingEntity {
    /// Builds a collapsing ceiling from a JN object record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            triggered: item.state() != 0,
            removed: false,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for CollapsingCeilingEntity {
    /// Fills the current cell and falls [`SPEED_FALL`] pixels, or disappears
    /// when the cell below is solid.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        if self.removed || !self.triggered {
            return;
        }
        let cell_x = (self.x / BLOCK_SIZE_I) as usize;
        let cell_y = (self.y / BLOCK_SIZE_I) as usize;
        // The cell above holds the tile to copy: at the start by design, later
        // because this block put it there.
        if let Some(map_code) = cell_y
            .checked_sub(1)
            .and_then(|above| backgrounds.get(cell_x, above))
            .and_then(BackgroundEntity::dma_map_code)
        {
            dispatcher.send(
                MessageType::Background,
                MessagePayload::SetBackground {
                    cell_x: cell_x as i32,
                    cell_y: cell_y as i32,
                    map_code,
                },
            );
        }
        if backgrounds
            .get(cell_x, cell_y + 1)
            .is_some_and(BackgroundEntity::is_passthrough)
        {
            self.y += SPEED_FALL;
        } else {
            self.removed = true;
        }
    }

    /// Emits a [`RenderCommand::Blit`] for the falling block tile while the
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

    /// Starts the fall on a matching trigger.  Several blocks may share one
    /// trigger, and Java keeps it, so it is not used up.
    fn receive_trigger(&mut self, link_id: i32) -> bool {
        self.triggered |= link_id == i32::from(self.origin.counter());
        false
    }

    /// The block itself is harmless.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Collapsing ceilings are indestructible; weapons leave them untouched.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the entity's bounding box for collision tests.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Returns `true` once the ceiling has landed and the level loop should
    /// purge it from the active object list.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Snapshots the live ceiling for a save game, or `None` once it has landed.
    ///
    /// Persists the live position and whether the fall started.
    fn snapshot(&self) -> Option<JnObject> {
        if self.removed {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_state(i16::from(self.triggered));
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::{CollapsingCeilingEntity, TILE_INDEX, TILESET_INDEX};
    use crate::asset_cache::AssetCache;
    use openjill_core::{ObjectEntity, RenderCommand};
    use openjill_data::jn::JnFile;

    /// Object record byte length used by the synthetic JN buffer helper.
    const OBJECT_RECORD_BYTES: usize = 31;

    /// Builds a one-object synthetic JN whose record carries the supplied x/y
    /// position; the rest of the fields default to zero.
    fn synthetic_collapsing_ceiling_at(x: i32, y: i32) -> openjill_data::jn::JnObject {
        let total = 128 * 64 * 2 + 2 + OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total];
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let record_off = count_off + 2;
        bytes[record_off] = 25; // object_type = CollapsingCeilingManager
        bytes[record_off + 1..record_off + 3].copy_from_slice(&(x as u16).to_le_bytes());
        bytes[record_off + 3..record_off + 5].copy_from_slice(&(y as u16).to_le_bytes());
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        jn.objects()[0].clone()
    }

    /// Unit under test: [`CollapsingCeilingEntity::draw`] uses the SHA-verified
    /// `(tileset, tile)` pair.
    #[test]
    fn collapsing_ceiling_draw_targets_verified_sha_tile() {
        let cache = AssetCache::synthetic();
        let ceiling = CollapsingCeilingEntity::new(&synthetic_collapsing_ceiling_at(0, 0), &cache);
        match ceiling.draw().expect("active ceiling must draw") {
            RenderCommand::Blit { tileset, tile, .. } => {
                assert_eq!(tileset, TILESET_INDEX);
                assert_eq!(tile, TILE_INDEX);
            }
            other => panic!("expected Blit, got {other:?}"),
        }
    }
}
