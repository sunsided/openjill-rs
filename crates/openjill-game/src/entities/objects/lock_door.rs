//! Locked door entity (JN object type 24).
//!
//! Mirrors `org.jill.game.entities.obj.LockedDoorManager` from the Java
//! reference.  The required inventory item is resolved from the background
//! DMA map code at the door's grid cell (MAPDOOR = 190 -> Gem, DOORT = 161
//! -> Key); the door opens in response to a `Trigger` message whose link
//! identifier matches the door's `counter` field, not on direct player touch.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundGrid, ClipRect, DeathKind, InventoryItemPayload, InventoryObject,
    MessageDispatcher, MessagePayload, MessageType, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use openjill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// DMA map code for a `MAPDOOR` cell (world-map gem gate).
const MAP_CODE_MAPDOOR: u16 = 190;

/// DMA map code for a `DOORT` cell (level door requiring a red key).
const MAP_CODE_DOORT: u16 = 161;

/// Tileset with the two halves of a door.
///
/// REVERSE-ENGINEERED: `LockedDoorManager.DOORT_tileset` in `object_conf.json`.
const DOOR_TILESET: u8 = 20;

/// Upper half of a door.
///
/// REVERSE-ENGINEERED: `LockedDoorManager.DOORT_tile` in `object_conf.json`.
const DOOR_TOP_TILE: u16 = 11;

/// Lower half of a door.
///
/// REVERSE-ENGINEERED: `LockedDoorManager.DOORB_tile` in `object_conf.json`.
const DOOR_BOTTOM_TILE: u16 = 12;

/// EGA color of the door messages (dark blue).
///
/// REVERSE-ENGINEERED: `LockedDoorManager.msgColor` in `object_conf.json`.
const DOOR_TEXT_COLOR: u8 = 1;

/// Locked door entity.
pub struct LockedDoorEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// Link identifier: the door opens when a `Trigger` message with this
    /// `link_id` arrives.  Matches the JN object `counter` field, which the
    /// touch trigger at the door entrance shares.
    counter: i32,
    /// `true` when a matching trigger has arrived this tick and `update`
    /// should evaluate the inventory and act.
    triggered: bool,
    /// Pixels the two halves of an unlocked door have slid apart; `0` while
    /// it is locked.
    opening: i32,
    /// `true` once the door has opened and should be removed.
    removed: bool,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live position written back.  The
    /// authored `counter` (trigger link id) is preserved untouched.
    origin: JnObject,
}

impl LockedDoorEntity {
    /// Builds a locked door from a JN object record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            counter: i32::from(item.counter()),
            triggered: false,
            opening: 0,
            origin: item.clone(),
            removed: false,
        }
    }
}

impl ObjectEntity for LockedDoorEntity {
    /// When a trigger has arrived, resolves the required key from the
    /// background cell at the door's position and either opens the door or
    /// shows the appropriate lock message.
    fn update(
        &mut self,
        _input: &ActiveInput,
        state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        if self.opening > 0 {
            self.opening += 1;
            self.removed = self.opening >= BLOCK_SIZE_I;
            return;
        }
        if !self.triggered {
            return;
        }
        self.triggered = false;

        let cell_x = self.x.div_euclid(BLOCK_SIZE_I) as usize;
        let cell_y = self.y.div_euclid(BLOCK_SIZE_I) as usize;
        let required_key = backgrounds
            .get(cell_x, cell_y)
            .and_then(|cell| cell.dma_map_code())
            .map(resolve_key_by_map_code)
            .unwrap_or(InventoryObject::RedKey);

        if state.inventory.contains(&required_key) {
            dispatcher.send(
                MessageType::InventoryItem,
                MessagePayload::InventoryItem(InventoryItemPayload::remove(required_key)),
            );
            let cx_end = (self.x + self.w - 1).div_euclid(BLOCK_SIZE_I);
            let cy_end = (self.y + self.h - 1).div_euclid(BLOCK_SIZE_I);
            for cx in (self.x.div_euclid(BLOCK_SIZE_I))..=cx_end {
                for cy in (self.y.div_euclid(BLOCK_SIZE_I))..=cy_end {
                    dispatcher.send(
                        MessageType::Background,
                        MessagePayload::SetBackground {
                            cell_x: cx,
                            cell_y: cy,
                            map_code: open_cell_code(backgrounds, cx, cy),
                        },
                    );
                }
            }
            dispatcher.send(
                MessageType::StatusBarText,
                door_text(open_message(required_key)),
            );
            // Doors slide open, the gates on the map vanish at once.
            if required_key == InventoryObject::Gem {
                self.removed = true;
            } else {
                self.opening = 1;
            }
        } else {
            dispatcher.send(
                MessageType::StatusBarText,
                door_text(lock_message(required_key)),
            );
        }
    }

    /// Always active: the trigger can be far away from the door.
    fn always_active(&self) -> bool {
        true
    }

    /// The background draws a locked door, so the entity draws nothing.
    fn draw(&self) -> Option<RenderCommand> {
        None
    }

    /// Draws the two halves of an unlocked door sliding apart.
    fn draw_multi(&self) -> Vec<RenderCommand> {
        if self.opening == 0 {
            return Vec::new();
        }
        let clip = Some(ClipRect {
            x: self.x,
            y: self.y,
            width: BLOCK_SIZE_I as u32,
            height: 2 * BLOCK_SIZE_I as u32,
        });
        [
            (DOOR_TOP_TILE, -self.opening),
            (DOOR_BOTTOM_TILE, BLOCK_SIZE_I + self.opening),
        ]
        .map(|(tile, dy)| RenderCommand::Blit {
            tileset: DOOR_TILESET,
            tile,
            x: self.x,
            y: self.y + dy,
            opaque: true,
            clip,
        })
        .to_vec()
    }

    /// Direct player touch does not open the door; opening is trigger-driven.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Doors are not damaged by weapons.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the door's bounding box for collision tests.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Returns `true` once the door has opened.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Snapshots the door for a save game, or `None` once opened.
    ///
    /// The trigger arming re-derives from the linked switch on restore, so only
    /// the authored record (position + link id via `counter`) is persisted.
    fn snapshot(&self) -> Option<JnObject> {
        if self.removed || self.opening > 0 {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        Some(obj)
    }

    /// Arms the door when a `Trigger` message with the matching link identifier
    /// arrives.  The actual inventory check and background clearing happen in
    /// [`Self::update`] on the following tick.
    fn receive_trigger(&mut self, link_id: i32) -> bool {
        if link_id == self.counter {
            self.triggered = true;
        }
        false
    }
}

/// Returns the map code that fills an opened door cell: the first passable
/// neighbour in the order left, right, up, else the cell below.
///
/// Mirrors `LockedDoorManager.replaceBackground` from the Java reference.
/// Falls back to `0` (open air) when the neighbour has no map code.
fn open_cell_code(backgrounds: &BackgroundGrid, cell_x: i32, cell_y: i32) -> u16 {
    let cell = |x: i32, y: i32| backgrounds.get(usize::try_from(x).ok()?, usize::try_from(y).ok()?);
    [
        cell(cell_x - 1, cell_y),
        cell(cell_x + 1, cell_y),
        cell(cell_x, cell_y - 1),
    ]
    .into_iter()
    .flatten()
    .find(|neighbour| neighbour.is_passthrough())
    .or_else(|| cell(cell_x, cell_y + 1))
    .and_then(|neighbour| neighbour.dma_map_code())
    .unwrap_or(0)
}

/// Builds a message bar payload with the timing and color of door messages.
fn door_text(text: &str) -> MessagePayload {
    MessagePayload::StatusText {
        text: text.to_string(),
        ticks: super::MESSAGE_TICKS,
        color: DOOR_TEXT_COLOR,
    }
}

/// Resolves a DMA map code to the inventory item the door requires.
fn resolve_key_by_map_code(map_code: u16) -> InventoryObject {
    match map_code {
        MAP_CODE_MAPDOOR => InventoryObject::Gem,
        MAP_CODE_DOORT => InventoryObject::RedKey,
        _ => InventoryObject::RedKey,
    }
}

/// Returns the status-bar text shown when the player triggers a locked door
/// without carrying the required key.
fn lock_message(required_key: InventoryObject) -> &'static str {
    match required_key {
        InventoryObject::Gem => "YOU NEED A GEM TO PASS",
        _ => "THE DOOR IS LOCKED",
    }
}

/// Returns the status-bar text shown when the player successfully opens a door.
fn open_message(required_key: InventoryObject) -> &'static str {
    match required_key {
        InventoryObject::Gem => "THE GATE OPENS",
        _ => "THE DOOR OPENS",
    }
}

#[cfg(test)]
mod tests {
    use super::LockedDoorEntity;
    use crate::asset_cache::AssetCache;
    use openjill_core::{
        BackgroundEntity, BackgroundGrid, InventoryItemPayload, InventoryObject, MessageDispatcher,
        MessageHandler, MessagePayload, MessageType, ObjectEntity, RuntimeState,
    };
    use openjill_data::jn::JnFile;
    use std::sync::{Arc, Mutex};

    /// Object record byte length used by the synthetic JN buffer helpers.
    const OBJECT_RECORD_BYTES: usize = 31;

    /// Shared recording buffer used by `RecordingHandler` in unit tests.
    type RecordingBuffer = Arc<Mutex<Vec<(MessageType, MessagePayload)>>>;

    /// Test helper: records every delivered message into a shared buffer.
    struct RecordingHandler(RecordingBuffer);

    impl MessageHandler for RecordingHandler {
        fn handle(&mut self, msg_type: MessageType, payload: &MessagePayload) {
            self.0.lock().unwrap().push((msg_type, payload.clone()));
        }
    }

    /// Minimal background entity that returns a fixed DMA map code for tests.
    struct FakeMapDoorCell(u16);

    impl BackgroundEntity for FakeMapDoorCell {
        fn draw(&self, _x: i32, _y: i32) -> Option<openjill_core::RenderCommand> {
            None
        }
        fn update(&mut self, _x: i32, _y: i32, _d: &mut MessageDispatcher) {}
        fn on_player_touch(&mut self, _p: &mut dyn ObjectEntity, _d: &mut MessageDispatcher) {}
        fn is_passthrough(&self) -> bool {
            false
        }
        fn is_climbable(&self) -> bool {
            false
        }
        fn is_stair(&self) -> bool {
            false
        }
        fn dma_map_code(&self) -> Option<u16> {
            Some(self.0)
        }
    }

    /// Builds a 1×1 BackgroundGrid with the given map code at cell (0, 0).
    fn grid_with_map_code(code: u16) -> BackgroundGrid {
        BackgroundGrid::new(vec![vec![Box::new(FakeMapDoorCell(code))]])
    }

    /// Builds a one-object JN file with a LockedDoor object at position (0, 0)
    /// with `counter = 1`.
    ///
    /// JnObject field layout (byte offsets from record start):
    /// 0:type 1:x(2) 3:y(2) 5:x_speed(2) 7:y_speed(2) 9:width(2) 11:height(2)
    /// 13:state(2) 15:sub_state(2) 17:state_count(2) 19:counter(2) ...
    fn synthetic_door_object() -> openjill_data::jn::JnObject {
        let total = 128 * 64 * 2 + 2 + OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total];
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&1u16.to_le_bytes());
        bytes[count_off + 2] = 24; // object_type = LockedDoor
        // counter is at offset 19 from start of object record
        bytes[count_off + 2 + 19..count_off + 2 + 21].copy_from_slice(&1i16.to_le_bytes());
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        jn.objects()[0].clone()
    }

    /// Unit under test: `LockedDoorEntity::receive_trigger` + `update` when the
    /// inventory contains the required gem (MAPDOOR, map_code=190).
    ///
    /// Invariants asserted: `update` dispatches `InventoryItem(Gem, remove)`,
    /// `Background(SetBackground)` with open air (no neighbours), and `StatusBarText("THE GATE OPENS")`;
    /// the door flags itself for removal.
    #[test]
    fn trigger_opens_mapdoor_when_gem_present() {
        let cache = AssetCache::synthetic();
        let mut door = LockedDoorEntity::new(&synthetic_door_object(), &cache);
        let buf: RecordingBuffer = Arc::new(Mutex::new(Vec::new()));
        let mut dispatcher = MessageDispatcher::new();
        for msg in [
            MessageType::InventoryItem,
            MessageType::Background,
            MessageType::StatusBarText,
        ] {
            dispatcher.subscribe(msg, Box::new(RecordingHandler(Arc::clone(&buf))));
        }

        door.receive_trigger(1);

        let mut state = RuntimeState::new();
        state.inventory.push(InventoryObject::Gem);
        let grid = grid_with_map_code(190); // MAPDOOR
        let input = openjill_core::ActiveInput::default();
        door.update(&input, &state, &grid, &mut dispatcher);

        let received = buf.lock().unwrap();
        assert!(
            received
                .iter()
                .any(|(t, p)| *t == MessageType::InventoryItem
                    && *p
                        == MessagePayload::InventoryItem(InventoryItemPayload::remove(
                            InventoryObject::Gem
                        ))),
            "should dispatch InventoryItem(Gem, remove)"
        );
        assert!(
            received
                .iter()
                .any(|(t, p)| *t == MessageType::StatusBarText
                    && *p == super::door_text("THE GATE OPENS")),
            "should dispatch status bar text"
        );
        assert!(
            received.contains(&(
                MessageType::Background,
                MessagePayload::SetBackground {
                    cell_x: 0,
                    cell_y: 0,
                    map_code: 0,
                }
            )),
            "should replace the door cell"
        );
        assert!(door.should_remove(), "door should be flagged for removal");
    }

    /// Unit under test: the opening animation of a red-key door.
    ///
    /// Invariants asserted: the halves move apart by one pixel per tick, a
    /// second trigger takes no second key, a saved game no longer holds the
    /// door, and it is gone after 16 ticks.
    #[test]
    fn red_key_door_slides_open() {
        let mut door = LockedDoorEntity::new(&synthetic_door_object(), &AssetCache::synthetic());
        let mut dispatcher = MessageDispatcher::new();
        let mut state = RuntimeState::new();
        state.inventory.push(InventoryObject::RedKey);
        let grid = grid_with_map_code(0);
        assert!(door.draw_multi().is_empty());
        for opened in 1..16 {
            door.receive_trigger(1);
            door.update(&Default::default(), &state, &grid, &mut dispatcher);
            assert!(!door.should_remove());
            assert!(door.snapshot().is_none());
            let tops = door.draw_multi().into_iter().map(|half| match half {
                openjill_core::RenderCommand::Blit { y, .. } => y,
                other => panic!("expected a sprite, got {other:?}"),
            });
            assert_eq!(tops.collect::<Vec<_>>(), [-opened, 16 + opened]);
        }
        door.update(&Default::default(), &state, &grid, &mut dispatcher);
        assert!(door.should_remove());
    }

    /// Unit under test: trigger when gem is missing shows lock message, door stays.
    #[test]
    fn trigger_shows_lock_message_when_gem_absent() {
        let cache = AssetCache::synthetic();
        let mut door = LockedDoorEntity::new(&synthetic_door_object(), &cache);
        let buf: RecordingBuffer = Arc::new(Mutex::new(Vec::new()));
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.subscribe(
            MessageType::StatusBarText,
            Box::new(RecordingHandler(Arc::clone(&buf))),
        );

        door.receive_trigger(1);

        let state = RuntimeState::new();
        let grid = grid_with_map_code(190); // MAPDOOR
        let input = openjill_core::ActiveInput::default();
        door.update(&input, &state, &grid, &mut dispatcher);

        let received = buf.lock().unwrap();
        assert_eq!(received.len(), 1);
        assert_eq!(
            received[0],
            (
                MessageType::StatusBarText,
                super::door_text("YOU NEED A GEM TO PASS"),
            )
        );
        assert!(
            !door.should_remove(),
            "door must remain when gem not carried"
        );
    }

    /// Unit under test: a trigger with a non-matching link_id is ignored.
    #[test]
    fn trigger_with_wrong_link_id_is_ignored() {
        let cache = AssetCache::synthetic();
        let mut door = LockedDoorEntity::new(&synthetic_door_object(), &cache);
        let buf: RecordingBuffer = Arc::new(Mutex::new(Vec::new()));
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.subscribe(
            MessageType::StatusBarText,
            Box::new(RecordingHandler(Arc::clone(&buf))),
        );

        door.receive_trigger(99); // wrong id

        let mut state = RuntimeState::new();
        state.inventory.push(InventoryObject::Gem);
        let grid = grid_with_map_code(190);
        let input = openjill_core::ActiveInput::default();
        door.update(&input, &state, &grid, &mut dispatcher);

        assert!(
            buf.lock().unwrap().is_empty(),
            "wrong link_id must not trigger"
        );
        assert!(!door.should_remove(), "door must remain");
    }
}
