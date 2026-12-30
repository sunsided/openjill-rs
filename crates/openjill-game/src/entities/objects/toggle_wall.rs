//! Toggle-wall entity (JN object type 26).
//!
//! Rust translation of `ToggleWallManager` from the Java reference
//! (`open-jill-object-background`).
//!
//! The object itself is invisible.  It owns a run of background cells: a wall
//! (`y_speed == 1`) covers a column downwards, a floor (anything else) a row to
//! the right.  Each matching [`MessageType::Trigger`] swaps the whole run
//! between the solid tile (`ELEVBOT` for walls, `BRIDGE` for floors) and the
//! tile next to it, so the player can pass or is blocked by the normal
//! background collision.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use openjill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// DMA name of the solid wall tile (`object_conf.json` `wallBackgroundName`).
const WALL_TILE_NAME: &str = "ELEVBOT";
/// DMA name of the solid floor tile (`object_conf.json` `floorBackgroundName`).
const FLOOR_TILE_NAME: &str = "BRIDGE";
/// JN `y_speed` value that marks a wall; every other value is a floor.
const WALL_Y_SPEED: i16 = 1;

/// Background cells one toggle wall controls.
struct ToggleRun {
    /// Grid positions of the cells.
    cells: Vec<(i32, i32)>,
    /// Map code written to open the run.
    open_code: u16,
}

/// Toggle-wall entity.
pub struct ToggleWallEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// Link identifier used to match incoming `Trigger` messages.
    ///
    /// Copied from the JN `counter` field.
    link_id: i32,
    /// `true` for a wall (column of cells), `false` for a floor (row).
    is_wall: bool,
    /// Map codes of the solid wall and floor tiles.
    wall_code: Option<u16>,
    /// Map code of the solid floor tile.
    floor_code: Option<u16>,
    /// Controlled cells; found on the first update, before anything changes.
    run: Option<ToggleRun>,
    /// `true` when a trigger arrived and the run must flip on the next update.
    flip: bool,
    /// The JN object record this entity was built from, re-emitted unchanged by
    /// [`ObjectEntity::snapshot`]: the open/closed state lives in the
    /// background layer.
    origin: JnObject,
}

impl ToggleWallEntity {
    /// Builds a toggle-wall entity from a JN object record.
    pub fn new(item: &JnObject, cache: &AssetCache) -> Self {
        let code = |name| cache.dma.get_by_name(name).map(|entry| entry.map_code());
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(BLOCK_SIZE_I),
            h: i32::from(item.height()).max(BLOCK_SIZE_I),
            link_id: i32::from(item.counter()),
            is_wall: item.y_speed() == WALL_Y_SPEED,
            wall_code: code(WALL_TILE_NAME),
            floor_code: code(FLOOR_TILE_NAME),
            run: None,
            flip: false,
            origin: item.clone(),
        }
    }

    /// Finds the controlled cells and the tile that opens them.
    ///
    /// The run holds every following cell with the same tile as the first one.
    /// The opening tile is the first one left of a wall (or at / above a floor)
    /// that is not the solid tile itself, because solid runs can be adjacent.
    fn find_run(&self, backgrounds: &BackgroundGrid) -> ToggleRun {
        let (x, y) = (
            self.x.div_euclid(BLOCK_SIZE_I),
            self.y.div_euclid(BLOCK_SIZE_I),
        );
        let (width, height) = (backgrounds.width as i32, backgrounds.height as i32);
        let code = |(cx, cy): (i32, i32)| {
            backgrounds
                .get(usize::try_from(cx).ok()?, usize::try_from(cy).ok()?)?
                .dma_map_code()
        };
        let first = code((x, y));
        let solid = self.solid_code();
        let is_open_tile = |&cell: &(i32, i32)| code(cell) != solid;
        let same = |&cell: &(i32, i32)| code(cell) == first;
        let (cells, open_cell) = if self.is_wall {
            (
                (y..height).map(|cy| (x, cy)).take_while(same).collect(),
                (0..x).rev().map(|cx| (cx, y)).find(is_open_tile),
            )
        } else {
            (
                (x..width).map(|cx| (cx, y)).take_while(same).collect(),
                (0..=y).rev().map(|cy| (x, cy)).find(is_open_tile),
            )
        };
        ToggleRun {
            cells,
            open_code: open_cell.and_then(code).unwrap_or(0),
        }
    }

    /// Returns the map code that closes this run.
    fn solid_code(&self) -> Option<u16> {
        if self.is_wall {
            self.wall_code
        } else {
            self.floor_code
        }
    }
}

impl ObjectEntity for ToggleWallEntity {
    /// Finds the controlled cells on the first tick and flips them after a
    /// trigger.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        if self.run.is_none() {
            self.run = Some(self.find_run(backgrounds));
        }
        if !std::mem::take(&mut self.flip) {
            return;
        }
        let (Some(run), Some(solid)) = (&self.run, self.solid_code()) else {
            return;
        };
        let current = run.cells.first().and_then(|&(cx, cy)| {
            backgrounds
                .get(cx as usize, cy as usize)
                .and_then(|cell| cell.dma_map_code())
        });
        let closed = current.is_some() && (current == self.wall_code || current == self.floor_code);
        let map_code = if closed { run.open_code } else { solid };
        for &(cell_x, cell_y) in &run.cells {
            dispatcher.send(
                MessageType::Background,
                MessagePayload::SetBackground {
                    cell_x,
                    cell_y,
                    map_code,
                },
            );
        }
    }

    /// The background layer draws the wall.
    fn draw(&self) -> Option<RenderCommand> {
        None
    }

    /// Toggle walls do not react to player touch directly.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Toggle walls are not destroyed by weapons.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the object's bounding box.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Always active: the switch can be far away from the wall.
    fn always_active(&self) -> bool {
        true
    }

    /// Returns `true`: the object is invisible, so a thrown knife passes it.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Snapshots the wall for a save game (always persisted, unchanged).
    fn snapshot(&self) -> Option<JnObject> {
        Some(self.origin.clone())
    }

    /// Requests a flip when `link_id` matches, which uses the trigger up.
    fn receive_trigger(&mut self, link_id: i32) -> bool {
        let matches = link_id == self.link_id;
        self.flip ^= matches;
        matches
    }
}
