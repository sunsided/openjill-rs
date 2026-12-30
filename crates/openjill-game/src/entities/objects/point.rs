//! Score popup (JN object type 27).
//!
//! Mirrors `org.jill.game.entities.obj.PointManager` from the Java reference:
//! the awarded points drop a little, then fly up in changing colors.

use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use openjill_data::jn::JnObject;

/// JN object type of the popup.
pub const POINT_TYPE: u8 = 27;

/// Lifetime in ticks.
///
/// REVERSE-ENGINEERED: `PointManager.counter` in `object_conf.json`.
const LIFETIME: i16 = 16;

/// Vertical start speed; falls by one per tick.
///
/// REVERSE-ENGINEERED: `PointManager.yd`.
const Y_SPEED: i16 = 3;

/// Font tileset of the digits and the size of one digit.
///
/// REVERSE-ENGINEERED: `TextManagerImpl.SMALL_NUMBER_TILESET`.
const DIGITS: (u8, i32, i32) = (4, 4, 5);

/// Gives the player `points` and shows them at `(x, y)`.
pub fn award(points: i32, x: i32, y: i32, dispatcher: &mut MessageDispatcher) {
    dispatcher.send(MessageType::InventoryPoint, MessagePayload::Count(points));
    dispatcher.send(
        MessageType::CreateObject,
        MessagePayload::SpawnAt {
            object_type: POINT_TYPE,
            x,
            y,
            xd: points,
            yd: 0,
        },
    );
}

/// Score popup; the points are the `state` of its record.
pub struct PointEntity {
    /// The JN object record with the live position, speed and lifetime.
    origin: JnObject,
}

impl PointEntity {
    /// Builds a popup from a JN object record.
    pub fn from_record(item: &JnObject) -> Self {
        Self {
            origin: item.clone(),
        }
    }

    /// Builds a fresh popup that shows `points`.
    pub fn showing(points: i32, x: i32, y: i32) -> Self {
        let (_, digit_w, digit_h) = DIGITS;
        let width = points.to_string().len() as i32 * digit_w;
        let mut origin =
            JnObject::spawned(POINT_TYPE, x as u16, y as u16, width as u16, digit_h as u16);
        origin.set_state(points as i16);
        origin.set_counter(LIFETIME);
        origin.set_speed(0, Y_SPEED);
        Self { origin }
    }
}

impl ObjectEntity for PointEntity {
    /// Moves the popup and counts down its lifetime.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        let popup = &mut self.origin;
        popup.set_counter(popup.counter() - 1);
        let y = i32::from(popup.y()) + i32::from(popup.y_speed());
        popup.set_position(popup.x(), y.max(0) as u16);
        popup.set_speed(0, popup.y_speed() - 1);
    }

    /// Not used: one popup has several digits.
    fn draw(&self) -> Option<RenderCommand> {
        None
    }

    /// Draws one glyph per digit.
    fn draw_multi(&self) -> Vec<RenderCommand> {
        let (tileset, digit_w, _) = DIGITS;
        let text = self.origin.state().max(0).to_string();
        text.bytes()
            .enumerate()
            .map(|(index, digit)| RenderCommand::BlitGlyph {
                tileset,
                tile: u16::from(digit - b'0'),
                x: i32::from(self.origin.x()) + index as i32 * digit_w,
                y: i32::from(self.origin.y()),
                color_index: (self.origin.counter() & 3) as u8 + 1,
            })
            .collect()
    }

    /// Popups do not react to the player.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Weapons do nothing here.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the text's rectangle.
    fn bounding_box(&self) -> Rect {
        let popup = &self.origin;
        let (x, y) = (i32::from(popup.x()), i32::from(popup.y()));
        Rect::new(
            x,
            y,
            i32::from(popup.width()).max(1),
            i32::from(popup.height()).max(1),
        )
    }

    /// Returns `true` once the lifetime is over.
    fn should_remove(&self) -> bool {
        self.origin.counter() <= 0
    }

    /// Snapshots the live popup.
    fn snapshot(&self) -> Option<JnObject> {
        (!self.should_remove()).then(|| self.origin.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::PointEntity;
    use openjill_core::{
        ActiveInput, BackgroundGrid, MessageDispatcher, ObjectEntity, RenderCommand, RuntimeState,
    };

    /// Unit under test: a popup for 12 points over its lifetime.
    ///
    /// Invariants asserted: it shows the digits 1 and 2 next to each other,
    /// drops first, ends above its start and is gone after 16 ticks.
    #[test]
    fn popup_shows_its_points_and_flies_up() {
        let mut popup = PointEntity::showing(12, 100, 200);
        let glyphs: Vec<_> = popup
            .draw_multi()
            .into_iter()
            .map(|command| match command {
                RenderCommand::BlitGlyph { tile, x, .. } => (tile, x),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(glyphs, [(1, 100), (2, 104)]);
        let grid = BackgroundGrid::new(Vec::new());
        let mut heights = Vec::new();
        while !popup.should_remove() {
            popup.update(
                &ActiveInput::new(),
                &RuntimeState::new(),
                &grid,
                &mut MessageDispatcher::new(),
            );
            heights.push(popup.bounding_box().y);
        }
        assert_eq!(heights.len(), 16);
        assert!(heights[0] > 200 && heights[15] < 200);
    }
}
