//! Underwater rock (JN object type 40) and Epic logo (JN object type 49).
//!
//! Mirrors `UnderWaterRockManager` and `EpicManager` from the Java reference:
//! the rock lets bubbles rise, the logo spins, gives points while touched and
//! bursts in the end.

use openjill_core::layout::BLOCK_SIZE_I;
use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use openjill_data::jn::JnObject;

use super::{bubbles::BUBBLES_TYPE, enemy_shared::EnemyRng, point, scatter_particle};

/// JN object type of the Epic logo.
const EPIC_TYPE: u8 = 49;

/// Tileset and tile of the rock.
///
/// REVERSE-ENGINEERED: `UnderWaterRockManager.{tileSet,tile}` in
/// `object_conf.json`.
const ROCK_SPRITE: (u8, u16) = (14, 34);

/// A bubble starts in one of this many ticks on average.
///
/// REVERSE-ENGINEERED: `UnderWaterRockManager.bubbleTrigger`.
const BUBBLE_CHANCE: i32 = 10;

/// Tileset of the logo; its tiles are the frames.
///
/// REVERSE-ENGINEERED: `EpicManager.{tileSet,tile,numberTileSet}`.
const EPIC_TILESET: u8 = 40;

/// Number of logo frames.
const EPIC_FRAMES: u16 = 8;

/// Points per touched tick.
///
/// REVERSE-ENGINEERED: `EpicManager.point`.
const EPIC_POINTS: i32 = 2;

/// Touched ticks until the logo bursts.
///
/// REVERSE-ENGINEERED: `EpicManager.pointMatch`.
const EPIC_TOUCHES: i16 = 11;

/// Rock or logo that stays in place.
pub struct SceneryEntity {
    /// The JN object record; `state` counts the touches of a logo.
    origin: JnObject,
    /// Ticks since the level started, for the logo's animation.
    clock: u16,
    /// Decides when a bubble starts.
    rng: EnemyRng,
}

impl SceneryEntity {
    /// Builds a rock or a logo from a JN object record.
    pub fn from_record(item: &JnObject) -> Self {
        Self {
            origin: item.clone(),
            clock: 0,
            rng: EnemyRng::new(u32::from(item.x()) << 16 | u32::from(item.y())),
        }
    }

    /// Returns `true` for the Epic logo.
    fn is_epic(&self) -> bool {
        self.origin.object_type() == EPIC_TYPE
    }
}

impl ObjectEntity for SceneryEntity {
    /// Spins the logo and starts the rock's bubbles.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        self.clock = self.clock.wrapping_add(1);
        if !self.is_epic() && self.rng.range(0, BUBBLE_CHANCE) == 0 {
            let rock = self.bounding_box();
            dispatcher.send(
                MessageType::CreateObject,
                MessagePayload::SpawnAt {
                    object_type: BUBBLES_TYPE,
                    x: rock.x + rock.w / 2,
                    y: rock.y,
                    xd: 0,
                    yd: 0,
                },
            );
        }
    }

    /// Draws the rock or the current logo frame, each shown for two ticks.
    fn draw(&self) -> Option<RenderCommand> {
        let (tileset, tile) = if self.is_epic() {
            (EPIC_TILESET, self.clock / 2 % EPIC_FRAMES)
        } else {
            ROCK_SPRITE
        };
        Some(RenderCommand::Blit {
            tileset,
            tile,
            x: i32::from(self.origin.x()),
            y: i32::from(self.origin.y()),
            opaque: false,
            clip: None,
        })
    }

    /// Gives points for the logo until it bursts.
    fn on_touch(&mut self, _state: &RuntimeState, dispatcher: &mut MessageDispatcher) {
        if !self.is_epic() || self.should_remove() {
            return;
        }
        let logo = self.bounding_box();
        point::award(EPIC_POINTS, logo.x, logo.y, dispatcher);
        self.origin.set_state(self.origin.state() + 1);
        if self.should_remove() {
            scatter_particle::spawn_burst_at(logo.x, logo.y, dispatcher);
        }
    }

    /// Weapons do nothing here.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the authored rectangle.
    fn bounding_box(&self) -> Rect {
        Rect::new(
            i32::from(self.origin.x()),
            i32::from(self.origin.y()),
            i32::from(self.origin.width()).max(BLOCK_SIZE_I),
            i32::from(self.origin.height()).max(BLOCK_SIZE_I),
        )
    }

    /// Returns `true` once the logo has burst.
    fn should_remove(&self) -> bool {
        self.is_epic() && self.origin.state() >= EPIC_TOUCHES
    }

    /// Snapshots the object with its touch count.
    fn snapshot(&self) -> Option<JnObject> {
        (!self.should_remove()).then(|| self.origin.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::SceneryEntity;
    use openjill_core::{MessageDispatcher, ObjectEntity, RuntimeState};
    use openjill_data::jn::JnObject;

    /// Unit under test: touching the Epic logo.
    ///
    /// Preconditions: a fresh logo touched on every tick.
    ///
    /// Invariants asserted: it stays for ten touches and is gone after the
    /// eleventh, also from save games.
    #[test]
    fn epic_logo_bursts_after_eleven_touches() {
        let mut logo = SceneryEntity::from_record(&JnObject::spawned(49, 16, 16, 32, 16));
        for touch in 1..=11 {
            logo.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
            assert_eq!(logo.should_remove(), touch == 11);
            assert_eq!(logo.snapshot().is_none(), touch == 11);
        }
    }
}
