//! Pictures of background cells that need more than their one DMA tile.
//!
//! Mirrors the animated background classes of the last working Java version:
//! all cells of a kind show the same frame at the same time.  Terrain on the
//! world map gets round corners, and pillars and red platforms are drawn over
//! the tile next to them.

use std::collections::HashMap;

use openjill_data::dma::DmaFile;

/// A tileset and a tile in it.
type Tile = (u8, u16);

/// SHA tileset with the corner masks for terrain.
///
/// REVERSE-ENGINEERED: `AbstractBaseBackgroundEntity.msgDraw`; tiles 1 to 4 are
/// the corners (top left, top right, bottom left, bottom right), tile 5 is a
/// single round cell.
const CORNER_TILESET: u8 = 42;

/// Name prefix of the terrain cells on the world map.
const TERRAIN: &str = "BASE";

/// Animations: name prefix, first tile relative to the DMA tile, frames, and
/// ticks per frame.
///
/// REVERSE-ENGINEERED: `background_conf.json`; `PictureSynchronizer` shows a
/// frame for `cycle + 1` ticks.
const ANIMATIONS: [(&str, i16, u16, u32); 9] = [
    ("MAPDOOR", 0, 4, 4),
    ("BASETREE", 0, 3, 11),
    ("BASEWATER", 0, 3, 11),
    ("BASECLIFF", 0, 3, 11),
    ("BASESHORE", 0, 3, 51),
    ("SPIKE", 0, 4, 4),
    ("MIST", 0, 4, 11),
    ("FFLOOR", -2, 3, 11),
    ("FROOF", -2, 3, 11),
];

/// Animations of liquids: name prefix, first tile, step to the next tile, and
/// frames.  All numbered variants of a name look the same.
///
/// REVERSE-ENGINEERED: `background_conf.json`, with `cycle = 1` for all.
const LIQUIDS: [(&str, u16, i16, u16); 7] = [
    ("LAVA", 0, 1, 5),
    ("WATERTL", 1, 1, 4),
    ("WATERTR", 4, -1, 4),
    ("WATERRD", 12, 1, 3),
    ("WATERLD", 9, 1, 3),
    ("WATERML", 5, 1, 4),
    ("WATERMR", 8, -1, 4),
];

/// Ticks per frame of a liquid.
const LIQUID_TICKS: u32 = 2;

/// Cells drawn over a neighbor, and the offset of that neighbor
/// (`DoubleImageCopyRight` and `DoubleImageCopyTop` in Java).
const OVERLAYS: [(&str, (i32, i32)); 6] = [
    ("PILT", (-1, 0)),
    ("PILM", (-1, 0)),
    ("PILB", (-1, 0)),
    ("REDPLATL", (0, -1)),
    ("REDPLATM", (0, -1)),
    ("REDPLATR", (0, -1)),
];

/// How one kind of cell looks.
struct Look {
    /// SHA tileset of all frames.
    tileset: u8,
    /// Tiles of the animation; one for a plain cell.
    frames: Vec<u16>,
    /// Ticks per frame.
    ticks: u32,
    /// Offset of the neighbor below this cell's picture.
    under: Option<(i32, i32)>,
    /// Whether this is terrain with round corners.
    terrain: bool,
}

impl Look {
    /// Returns the tile to show at `clock`.
    fn tile(&self, clock: u32) -> Tile {
        let frame = clock / self.ticks % self.frames.len() as u32;
        (self.tileset, self.frames[frame as usize])
    }
}

/// Looks of all cells, by DMA map code.
pub struct CellLooks(HashMap<u16, Look>);

impl CellLooks {
    /// Collects the looks of every entry in `dma`.
    pub fn new(dma: &DmaFile) -> Self {
        let looks = dma.entries().iter().map(|entry| {
            let name = entry.name();
            let tile = u16::from(entry.tile());
            let mut ticks = 1;
            let mut frames = vec![tile];
            if let Some(&(_, first, count, frame_ticks)) =
                ANIMATIONS.iter().find(|(known, ..)| *known == name)
            {
                let first = tile.saturating_add_signed(first);
                frames = (first..first + count).collect();
                ticks = frame_ticks;
            }
            let kind = name.trim_end_matches(|c: char| c.is_ascii_digit());
            if let Some(&(_, first, step, count)) =
                LIQUIDS.iter().find(|(known, ..)| *known == kind)
            {
                frames = (0..count as i16)
                    .map(|frame| first.saturating_add_signed(frame * step))
                    .collect();
                ticks = LIQUID_TICKS;
            }
            let look = Look {
                tileset: entry.tileset(),
                frames,
                ticks,
                under: OVERLAYS
                    .iter()
                    .find(|(known, _)| *known == name)
                    .map(|&(_, offset)| offset),
                terrain: name.starts_with(TERRAIN),
            };
            (entry.map_code(), look)
        });
        Self(looks.collect())
    }

    /// Returns the tiles of a cell at `clock`, from bottom to top, or `None`
    /// when its DMA tile alone is right.
    ///
    /// `code_at` returns the map code of the cell at an offset from this one,
    /// or `None` outside the map.
    pub fn tiles(
        &self,
        clock: u32,
        code_at: impl Fn(i32, i32) -> Option<u16>,
    ) -> Option<Vec<Tile>> {
        let look_at = |dx, dy| code_at(dx, dy).and_then(|code| self.0.get(&code));
        let look = look_at(0, 0)?;
        if look.frames.len() == 1 && look.under.is_none() && !look.terrain {
            return None;
        }
        let under = look.under.and_then(|(dx, dy)| look_at(dx, dy));
        let mut tiles: Vec<Tile> = under.map(|look| look.tile(clock)).into_iter().collect();
        tiles.push(look.tile(clock));
        if look.terrain {
            // The edge of the map counts as terrain.
            let open =
                |dx, dy| code_at(dx, dy).is_some() && !look_at(dx, dy).is_some_and(|l| l.terrain);
            let corner = match (open(0, -1), open(0, 1), open(-1, 0), open(1, 0)) {
                (true, true, true, true) => Some(5),
                (true, _, true, _) => Some(1),
                (true, _, _, true) => Some(2),
                (_, true, true, _) => Some(3),
                (_, true, _, true) => Some(4),
                _ => None,
            };
            tiles.extend(corner.map(|tile| (CORNER_TILESET, tile)));
        }
        Some(tiles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unit under test: [`CellLooks::tiles`].
    ///
    /// Preconditions: DMA entries 1 to 5 for a plain cell, terrain, a pillar,
    /// a water variant that runs backwards, and a fall-through floor.
    ///
    /// Invariants asserted: plain cells are left alone; the others show the
    /// expected frames, corner, and neighbor.
    #[test]
    fn special_cells_get_their_tiles() {
        let mut dma = Vec::new();
        for (code, tile, tileset, name) in [
            (1, 9, 2, "DIRT"),
            (2, 0, 27, "BASETREE"),
            (3, 1, 14, "PILM"),
            (4, 3, 28, "WATERTR2"),
            (5, 53, 23, "FFLOOR"),
        ] {
            dma.extend([code, 0, tile, tileset, 0, 0, name.len() as u8]);
            dma.extend(name.bytes());
        }
        let looks = CellLooks::new(&DmaFile::from_bytes(dma).expect("DMA parses"));
        // `code` surrounded by plain cells.
        let tiles = |code, clock| {
            looks.tiles(clock, |dx, dy| {
                Some(if (dx, dy) == (0, 0) { code } else { 1 })
            })
        };
        assert_eq!(tiles(1, 0), None);
        assert_eq!(tiles(2, 11), Some(vec![(27, 1), (42, 5)]));
        assert_eq!(tiles(3, 0), Some(vec![(2, 9), (14, 1)]));
        assert_eq!(tiles(4, 0), Some(vec![(28, 4)]));
        assert_eq!(tiles(4, 2), Some(vec![(28, 3)]));
        assert_eq!(tiles(5, 22), Some(vec![(23, 53)]));

        // Terrain that is open only to the top and left, at the map edge.
        let corner = looks.tiles(0, |dx, dy| match (dx, dy) {
            (0, 0) => Some(2),
            (0, -1) | (-1, 0) => Some(1),
            _ => None,
        });
        assert_eq!(corner, Some(vec![(27, 0), (42, 1)]));
    }
}
