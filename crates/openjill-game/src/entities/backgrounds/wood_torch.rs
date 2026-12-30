//! Wooden torch that spits a flame every 45 ticks.
//!
//! Mirrors `WoodTorchBackgroundEntity` from the last working Java version.
//! The cell column shifts the rhythm, so neighbouring torches burn one after
//! another.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    BackgroundEntity, MessageDispatcher, MessagePayload, MessageType, ObjectEntity, RenderCommand,
};
use openjill_data::dma::DmaFile;

use crate::entities::backgrounds::standard::StdBackgroundEntity;
use crate::entities::objects::flame::{FLAME_H, FLAME_TYPE};

/// Last value of the torch clock before it starts over.
///
/// REVERSE-ENGINEERED: `WOODTORCH.maxCounter = 44` in `background_conf.json`.
const MAX_COUNTER: i32 = 44;

/// Torch cell.
pub struct WoodTorchBackground {
    /// Standard cell that draws the torch.
    inner: StdBackgroundEntity,
    /// Torch clock, `0..=MAX_COUNTER`.  Java shares one clock between all
    /// torches; here each torch in view runs its own.
    counter: i32,
}

impl WoodTorchBackground {
    /// Builds a torch from a DMA `map_code`.
    pub fn for_map_code(map_code: u16, dma: &DmaFile) -> Self {
        Self {
            inner: StdBackgroundEntity::for_map_code(map_code, dma),
            counter: 0,
        }
    }
}

impl BackgroundEntity for WoodTorchBackground {
    /// Draws the torch.
    fn draw(&self, screen_x: i32, screen_y: i32) -> Option<RenderCommand> {
        self.inner.draw(screen_x, screen_y)
    }

    /// Spawns a flame above the torch when its turn comes.
    fn update(&mut self, cell_x: i32, cell_y: i32, dispatcher: &mut MessageDispatcher) {
        self.counter = (self.counter + 1) % (MAX_COUNTER + 1);
        // Java `isCreateObject`: the column, reduced to `1..=MAX_COUNTER`.
        if self.counter == (cell_x - 1).rem_euclid(MAX_COUNTER) + 1 {
            dispatcher.send(
                MessageType::CreateObject,
                MessagePayload::SpawnAt {
                    object_type: FLAME_TYPE,
                    x: cell_x * BLOCK_SIZE_I,
                    y: cell_y * BLOCK_SIZE_I - i32::from(FLAME_H) + BLOCK_SIZE_I / 2,
                    xd: 0,
                    yd: 0,
                },
            );
        }
    }

    /// The torch itself is harmless.
    fn on_player_touch(
        &mut self,
        _player: &mut dyn ObjectEntity,
        _dispatcher: &mut MessageDispatcher,
    ) {
    }

    /// Follows the DMA flag.
    fn is_passthrough(&self) -> bool {
        self.inner.is_passthrough()
    }

    /// Torches cannot be climbed.
    fn is_climbable(&self) -> bool {
        false
    }

    /// Follows the DMA flag.
    fn is_stair(&self) -> bool {
        self.inner.is_stair()
    }

    /// The clock runs every tick.
    fn needs_update(&self) -> bool {
        true
    }

    /// Returns the DMA map code.
    fn dma_map_code(&self) -> Option<u16> {
        self.inner.dma_map_code()
    }
}
