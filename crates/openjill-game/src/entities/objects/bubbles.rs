//! Air bubble that rises from an underwater rock (JN object type 58).
//!
//! Mirrors `BubblesManager` from the Java reference: the bubble sways, grows
//! and gets faster, and bursts where the water ends.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundEntity, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity,
    Rect, RenderCommand, RuntimeState,
};
use openjill_data::dma::DmaFile;
use openjill_data::jn::JnObject;

use super::enemy_shared::EnemyRng;

/// JN object type of the bubble.
pub const BUBBLES_TYPE: u8 = 58;

/// Tileset of the bubble.
///
/// REVERSE-ENGINEERED: `BubblesManager.tileSet` in `object_conf.json`.
const TILESET: u8 = 51;

/// Tile of the smallest bubble.
///
/// REVERSE-ENGINEERED: `BubblesManager.tile`.
const TILE: u16 = 6;

/// Largest size, and also the additional speed.
///
/// REVERSE-ENGINEERED: `BubblesManager.maxCounter`.
const MAX_SIZE: i16 = 2;

/// Edge length of the sprite in pixels.
const SIZE: i32 = 8;

/// Start of the DMA names of water (`BubblesManager.waterRegEx`).
const WATER: &str = "WATER";

/// Rising bubble; the size is the `counter` of its record.
pub struct BubblesEntity {
    /// The JN object record with the live position and size.
    origin: JnObject,
    /// Map codes of water.
    water: Vec<u16>,
    /// Decides how the bubble sways and grows.
    rng: EnemyRng,
    /// `true` once the bubble has left the water.
    removed: bool,
}

impl BubblesEntity {
    /// Builds a bubble from a JN object record.
    pub fn from_record(item: &JnObject, dma: &DmaFile) -> Self {
        let water = dma.entries().iter();
        Self {
            origin: item.clone(),
            water: water
                .filter(|entry| entry.name().starts_with(WATER))
                .map(|entry| entry.map_code())
                .collect(),
            rng: EnemyRng::new(u32::from(item.x()) << 16 | u32::from(item.y())),
            removed: false,
        }
    }
}

impl ObjectEntity for BubblesEntity {
    /// Moves the bubble up by one to three pixels and sideways by at most one.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        let size = self.origin.counter();
        let sway = self.rng.range(-1, 2);
        let x = i32::from(self.origin.x()) + sway;
        let y = i32::from(self.origin.y()) - 1 - i32::from(size);
        if sway == 0 && size < MAX_SIZE {
            self.origin.set_counter(size + self.rng.range(0, 2) as i16);
        }
        let in_water = usize::try_from(x.div_euclid(BLOCK_SIZE_I))
            .ok()
            .zip(usize::try_from(y.div_euclid(BLOCK_SIZE_I)).ok())
            .and_then(|(cell_x, cell_y)| backgrounds.get(cell_x, cell_y))
            .and_then(BackgroundEntity::dma_map_code)
            .is_some_and(|code| self.water.contains(&code));
        if in_water {
            self.origin.set_position(x as u16, y as u16);
        } else {
            self.removed = true;
        }
    }

    /// Draws the bubble in its current size.
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: TILESET,
            tile: TILE + self.origin.counter().clamp(0, MAX_SIZE) as u16,
            x: i32::from(self.origin.x()),
            y: i32::from(self.origin.y()),
            opaque: false,
            clip: None,
        })
    }

    /// Bubbles do not react to the player.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Weapons do nothing here.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the sprite's rectangle.
    fn bounding_box(&self) -> Rect {
        let (x, y) = (self.origin.x(), self.origin.y());
        Rect::new(i32::from(x), i32::from(y), SIZE, SIZE)
    }

    /// Returns `true` once the bubble has left the water.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Snapshots the live bubble.
    fn snapshot(&self) -> Option<JnObject> {
        (!self.removed).then(|| self.origin.clone())
    }
}
