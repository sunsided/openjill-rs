//! Lift entity (JN object type 61).
//!
//! Rust translation of `LiftManager` from the Java reference
//! (`open-jill-object-background`).
//!
//! The player rides the lift with Up and Down, one block per tick.  Going up,
//! the lift leaves a solid shaft tile (`ELEVMID`) below itself that carries the
//! player; going down it replaces the shaft tile with the scenery again.  A lift
//! the player left sinks back to the bottom, unless its JN `counter` is `-1`.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, InputCommand, MessageDispatcher, MessagePayload,
    MessageType, ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use openjill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// DMA name of the shaft tile (`object_conf.json` `noStopBlockName`).
const SHAFT_TILE_NAME: &str = "ELEVMID";
/// SHA tileset of the lift picture (`object_conf.json` `LiftManager`).
const TILESET_INDEX: u8 = 14;
/// Tile of the lift picture inside [`TILESET_INDEX`].
const TILE: u16 = 44;
/// JN `counter` value of a lift that stays where the player left it.
const COUNTER_STAYS: i16 = -1;
/// Hint shown when the player first steps on the lift.
const HINT: &str = "Press UP/DOWN to use elevator";

/// Lift entity.
pub struct LiftEntity {
    /// Bounding box in world pixels; `x` and `y` are block-aligned.
    bbox: Rect,
    /// Map code of the shaft tile, when the DMA file has one.
    shaft_code: Option<u16>,
    /// Bounding box of the player while it overlaps the lift.
    rider: Option<Rect>,
    /// `true` once [`HINT`] was shown.
    hint_shown: bool,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live position written back.
    origin: JnObject,
}

impl LiftEntity {
    /// Builds a lift entity from a JN object record.
    pub fn new(item: &JnObject, cache: &AssetCache) -> Self {
        Self {
            bbox: Rect::new(
                i32::from(item.x()),
                i32::from(item.y()),
                i32::from(item.width()).max(BLOCK_SIZE_I),
                i32::from(item.height()).max(BLOCK_SIZE_I),
            ),
            shaft_code: cache
                .dma
                .get_by_name(SHAFT_TILE_NAME)
                .map(|entry| entry.map_code()),
            rider: None,
            hint_shown: false,
            origin: item.clone(),
        }
    }

    /// Returns the map code `rows` cells below the lift's own cell.
    fn code_below(&self, backgrounds: &BackgroundGrid, rows: i32) -> Option<u16> {
        let (cell_x, cell_y) = self.cell();
        backgrounds
            .get(
                usize::try_from(cell_x).ok()?,
                usize::try_from(cell_y + rows).ok()?,
            )?
            .dma_map_code()
    }

    /// Returns the grid position of the lift.
    fn cell(&self) -> (i32, i32) {
        (
            self.bbox.x.div_euclid(BLOCK_SIZE_I),
            self.bbox.y.div_euclid(BLOCK_SIZE_I),
        )
    }

    /// Moves one block up with `rider`, unless something blocks the rider.
    fn rise(
        &mut self,
        rider: Rect,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        let Some(map_code) = self.shaft_code else {
            return;
        };
        let above = Rect::new(rider.x, rider.y - BLOCK_SIZE_I, rider.w, BLOCK_SIZE_I);
        if above.y < 0 || !is_free(backgrounds, above, -1, None) {
            return;
        }
        let (cell_x, cell_y) = self.cell();
        dispatcher.send(
            MessageType::PlayerMove,
            MessagePayload::Move(0, -BLOCK_SIZE_I),
        );
        dispatcher.send(
            MessageType::Background,
            MessagePayload::SetBackground {
                cell_x,
                cell_y,
                map_code,
            },
        );
        self.bbox.y -= BLOCK_SIZE_I;
    }

    /// Moves one block down and restores the scenery there.  Returns `false`
    /// when the lift is at the bottom of its shaft.
    fn sink(&mut self, backgrounds: &BackgroundGrid, dispatcher: &mut MessageDispatcher) -> bool {
        if self.shaft_code.is_none() || self.code_below(backgrounds, 1) != self.shaft_code {
            return false;
        }
        let (cell_x, cell_y) = self.cell();
        dispatcher.send(
            MessageType::Background,
            MessagePayload::SetBackground {
                cell_x,
                cell_y: cell_y + 1,
                map_code: self.code_below(backgrounds, 0).unwrap_or(0),
            },
        );
        self.bbox.y += BLOCK_SIZE_I;
        true
    }
}

/// Returns `true` when no cell of `area` blocks vertical motion in direction
/// `yd`.  Cells in column `shaft_x` are ignored: the lift clears its own shaft.
fn is_free(backgrounds: &BackgroundGrid, area: Rect, yd: i32, shaft_x: Option<i32>) -> bool {
    let cells = |start: i32, len: i32| {
        start.div_euclid(BLOCK_SIZE_I)..=(start + len - 1).div_euclid(BLOCK_SIZE_I)
    };
    cells(area.y, area.h).all(|cy| {
        cells(area.x, area.w)
            .filter(|&cx| Some(cx) != shaft_x)
            .all(|cx| {
                backgrounds
                    .get(cx as usize, cy as usize)
                    .is_none_or(|cell| !cell.blocks_vertical(yd))
            })
    })
}

impl ObjectEntity for LiftEntity {
    /// Carries the player up or down, or sinks back when nobody rides.
    fn update(
        &mut self,
        input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        let Some(rider) = self.rider else {
            if self.origin.counter() != COUNTER_STAYS {
                self.sink(backgrounds, dispatcher);
            }
            return;
        };
        if !self.hint_shown {
            self.hint_shown = true;
            dispatcher.send(
                MessageType::StatusBarText,
                MessagePayload::Text(HINT.to_string()),
            );
        }
        // `rider` is where the player was before this tick, so a walking player
        // could be carried into a wall.
        if input.contains(&InputCommand::MoveLeft) || input.contains(&InputCommand::MoveRight) {
            return;
        }
        let below = Rect::new(rider.x, rider.y + rider.h, rider.w, BLOCK_SIZE_I);
        if input.contains(&InputCommand::Up) {
            self.rise(rider, backgrounds, dispatcher);
        } else if input.contains(&InputCommand::Duck)
            && is_free(backgrounds, below, 1, Some(self.cell().0))
            && self.sink(backgrounds, dispatcher)
        {
            dispatcher.send(
                MessageType::PlayerMove,
                MessagePayload::Move(0, BLOCK_SIZE_I),
            );
        }
    }

    /// Draws the lift platform.
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: TILE,
            x: self.bbox.x,
            y: self.bbox.y,
            opaque: false,
            clip: None,
        })
    }

    /// Touching alone does nothing; the keys are read in [`Self::update`].
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Lifts are not destroyed by weapons.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the lift's bounding box.
    fn bounding_box(&self) -> Rect {
        self.bbox
    }

    /// Snapshots the live lift for a save game (always persisted).
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.bbox.x as u16, self.bbox.y as u16);
        Some(obj)
    }

    /// Records the player while it stands in the lift.
    fn observe_player(&mut self, player_bbox: Rect) {
        self.rider = player_bbox.intersects(&self.bbox).then_some(player_bbox);
    }
}
