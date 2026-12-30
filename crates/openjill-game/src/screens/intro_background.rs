//! Shared helper for rendering an INTRO.JN1 background viewport.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{ClipRect, RenderCommand};
use openjill_data::dma::DmaFile;
use openjill_data::jn::JnFile;

/// Renders the part of an INTRO.JN1 background that fits into `area` of the
/// framebuffer.
///
/// `offset_x` and `offset_y` follow OpenJill sign convention: a **negative**
/// value shifts the source image left/up by `|offset|` pixels, revealing
/// world content at position `(-offset_x, -offset_y)`.  For example the start
/// menu uses `(-1808, -864)`, which starts the viewport at world pixel
/// `(1808, 864)`.
///
/// Only map codes that resolve to a DMA entry are rendered; unknown codes are
/// silently skipped.
pub fn render_intro_background(
    jn: &JnFile,
    dma: &DmaFile,
    offset_x: i32,
    offset_y: i32,
    area: ClipRect,
) -> Vec<RenderCommand> {
    // World coordinate of the top-left corner of the viewport.
    let world_x = -offset_x;
    let world_y = -offset_y;

    // Tile coordinate of the first (possibly partially visible) tile column/row.
    let start_tile_x = world_x.div_euclid(BLOCK_SIZE_I);
    let start_tile_y = world_y.div_euclid(BLOCK_SIZE_I);

    // Sub-tile pixel offset: how many pixels of the first tile are hidden.
    let sub_x = world_x.rem_euclid(BLOCK_SIZE_I);
    let sub_y = world_y.rem_euclid(BLOCK_SIZE_I);

    // Number of tile columns/rows needed to fill `area` plus one extra
    // for the partially clipped edge tiles.
    let tiles_x = (area.width as i32) / BLOCK_SIZE_I + 2;
    let tiles_y = (area.height as i32) / BLOCK_SIZE_I + 2;

    let mut commands = Vec::new();
    for row in 0..tiles_y {
        for col in 0..tiles_x {
            let tile_x = start_tile_x + col;
            let tile_y = start_tile_y + row;

            // Reject negative tile coordinates before casting to `usize`.
            if tile_x < 0 || tile_y < 0 {
                continue;
            }

            // map_code returns None for out-of-bounds tile coordinates.
            let Some(map_code) = jn.background().map_code(tile_x as usize, tile_y as usize) else {
                continue;
            };

            let Some(entry) = dma.get_by_map_code(map_code) else {
                continue;
            };

            commands.push(RenderCommand::Blit {
                tileset: entry.tileset(),
                tile: u16::from(entry.tile()),
                x: area.x + col * BLOCK_SIZE_I - sub_x,
                y: area.y + row * BLOCK_SIZE_I - sub_y,
                opaque: false,
                clip: Some(area),
            });
        }
    }
    commands
}
