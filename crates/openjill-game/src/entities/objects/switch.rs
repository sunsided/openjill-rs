//! Switch entity (JN object type 32).
//!
//! Rust translation of `SwitchManager` from the Java reference
//! (`open-jill-object-background`).
//!
//! While the player overlaps the switch, Up turns it off (state 0) and Down
//! turns it on (state 1).  Each change dispatches one [`MessageType::Trigger`]
//! message carrying the switch's link identifier (the JN `counter` field) to
//! toggle walls and doors.
//!
//! The Java reference deletes the switch after it moved a wall.  The port keeps
//! it, so the player can flip the wall back.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, InputCommand, MessageDispatcher, MessagePayload,
    MessageType, ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use openjill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// JN `state` value of a switch that is off (Up pressed last).
const SWITCH_OFF: i16 = 0;
/// JN `state` value of a switch that is on (Down pressed last).
const SWITCH_ON: i16 = 1;
/// SHA tileset of the switch pictures (`object_conf.json` `SwitchManager`).
const TILESET_INDEX: u8 = 60;
/// Hint shown when the player first touches the switch.
const HINT: &str = "Press UP/DOWN to toggle switch";

/// Switch entity.
pub struct SwitchEntity {
    /// Bounding box in world pixels.
    bbox: Rect,
    /// Link identifier used to target the matching receivers.
    link_id: i32,
    /// Current position: [`SWITCH_OFF`] or [`SWITCH_ON`].
    state: i16,
    /// `true` while the player overlaps the switch.
    player_near: bool,
    /// `true` once [`HINT`] was shown.
    hint_shown: bool,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live state written back.
    origin: JnObject,
}

impl SwitchEntity {
    /// Builds a switch entity from a JN object record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self {
            bbox: Rect::new(
                i32::from(item.x()),
                i32::from(item.y()),
                i32::from(item.width()).max(BLOCK_SIZE_I),
                i32::from(item.height()).max(BLOCK_SIZE_I),
            ),
            link_id: i32::from(item.counter()),
            state: item.state(),
            player_near: false,
            hint_shown: false,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for SwitchEntity {
    /// Moves the switch when the player presses Up or Down next to it.
    fn update(
        &mut self,
        input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        if !self.player_near {
            return;
        }
        if !self.hint_shown {
            self.hint_shown = true;
            dispatcher.send(
                MessageType::StatusBarText,
                MessagePayload::Text(HINT.to_string()),
            );
        }
        let wanted = if input.contains(&InputCommand::Up) {
            SWITCH_OFF
        } else if input.contains(&InputCommand::Duck) {
            SWITCH_ON
        } else {
            return;
        };
        if self.state != wanted {
            self.state = wanted;
            dispatcher.send(MessageType::Trigger, MessagePayload::Count(self.link_id));
        }
    }

    /// Draws the off or on picture.
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: u16::from(self.state == SWITCH_ON),
            x: self.bbox.x,
            y: self.bbox.y,
            opaque: false,
            clip: None,
        })
    }

    /// Touching alone does nothing; the keys are read in [`Self::update`].
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Switches are not destroyed by weapons.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the switch's bounding box for collision detection.
    fn bounding_box(&self) -> Rect {
        self.bbox
    }

    /// Records whether the player stands at the switch.
    fn observe_player(&mut self, player_bbox: Rect) {
        self.player_near = player_bbox.intersects(&self.bbox);
    }

    /// Snapshots the switch with its position (off or on) for a save game.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_state(self.state);
        Some(obj)
    }
}
