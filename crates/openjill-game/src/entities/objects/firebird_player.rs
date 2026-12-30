//! Firebird form of the player (JN object type 56).
//!
//! Mirrors `FirebirdPlayerManager` from the last working Java version.  The
//! firebird flies: it sinks slowly, Jump flaps upward, and Fire shoots and
//! flaps.  A firebird bonus turns Jill into it, a Jill bonus turns it back, and
//! a deadly hit turns it back into a dying Jill (see
//! `LevelScreen::change_player`).
//!
//! REVERSE-ENGINEERED: all constants come from `FirebirdPlayerManager` in the
//! Java `object_conf.json`.

use openjill_core::{
    ActiveInput, BackgroundGrid, DeathKind, InputCommand, MessageDispatcher, MessagePayload,
    MessageType, ObjectEntity, Rect, RenderCommand, RuntimeState, SoundEvent,
};
use openjill_data::jn::JnObject;

use super::enemy_shared::{fly_y, slide_x, slide_y};
use super::firebird_weapon;
use super::player::FIRE_COOLDOWN_TICKS;
use crate::asset_cache::AssetCache;

/// JN object type of the firebird player.
pub const FIREBIRD_PLAYER_TYPE: u8 = 56;
/// Width and height of the firebird.
pub const FIREBIRD_SIZE: u16 = 16;
/// SHA tileset with the firebird frames.
const TILESET_INDEX: u8 = 11;
/// Tiles per side (`baseTileNumber`): the right side comes first.
const TILES_PER_SIDE: u16 = 4;
/// Wing beat: forward through the tiles and back.
const FRAMES: [u16; 6] = [0, 1, 2, 3, 2, 1];
/// Fastest sinking speed (`maxYSpeed`).
const MAX_Y_SPEED: i32 = 8;
/// Speed of the first step after a turn (`minXSpeed`).
const MIN_X_SPEED: i32 = 4;
/// Speed while a direction is held (`maxXSpeed`).
const MAX_X_SPEED: i32 = 8;
/// Vertical speed after a flap (`jumpInitSpeed`).
const FLAP_SPEED: i32 = -6;

/// Firebird player entity.
pub struct FirebirdPlayerEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Vertical speed in pixels per tick (positive = down).
    y_speed: i32,
    /// Last horizontal speed; its sign is the direction the bird faces.
    heading: i32,
    /// Index into [`FRAMES`].
    frame: usize,
    /// Ticks until the next shot.
    fire_cooldown: i32,
    /// Playtest god mode, synced from the runtime state.
    invincible: bool,
    /// Deadly hit that waits for the level screen to bring Jill back.
    death: Option<DeathKind>,
    /// The JN record this entity was built from.
    origin: JnObject,
}

impl FirebirdPlayerEntity {
    /// Builds the firebird from a JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self::from_record(item)
    }

    /// Builds the firebird from a JN record.
    pub fn from_record(item: &JnObject) -> Self {
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            y_speed: i32::from(item.y_speed()),
            heading: i32::from(item.sub_state() as i16),
            frame: usize::try_from(item.counter()).unwrap_or(0) % FRAMES.len(),
            fire_cooldown: 0,
            invincible: false,
            death: None,
            origin: item.clone(),
        }
    }

    /// Flies left or right; a turn starts at half speed.
    fn fly_sideways(&mut self, input: &ActiveInput, backgrounds: &BackgroundGrid) {
        let direction = if input.contains(&InputCommand::MoveRight) {
            1
        } else if input.contains(&InputCommand::MoveLeft) {
            -1
        } else {
            return;
        };
        let speed = if self.heading.signum() == direction {
            MAX_X_SPEED
        } else {
            MIN_X_SPEED
        };
        self.heading = speed * direction;
        let size = i32::from(FIREBIRD_SIZE);
        slide_x(backgrounds, &mut self.x, self.y, size, size, self.heading);
    }
}

impl ObjectEntity for FirebirdPlayerEntity {
    /// Sinks or rises, flies sideways, and shoots.
    fn update(
        &mut self,
        input: &ActiveInput,
        state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        self.invincible = state.invincible;
        self.fire_cooldown = (self.fire_cooldown - 1).max(0);
        self.frame = (self.frame + 1) % FRAMES.len();

        let size = i32::from(FIREBIRD_SIZE);
        let slide = if self.y_speed < 0 { slide_y } else { fly_y };
        slide(backgrounds, self.x, &mut self.y, size, size, self.y_speed);
        self.y_speed = (self.y_speed + 1).min(MAX_Y_SPEED);
        self.fly_sideways(input, backgrounds);

        let fire = input.contains(&InputCommand::ThrowItem);
        if fire || input.contains(&InputCommand::Jump) {
            self.y_speed = FLAP_SPEED;
        }
        if fire && self.fire_cooldown == 0 {
            self.fire_cooldown = FIRE_COOLDOWN_TICKS;
            let direction = if self.heading < 0 { -1 } else { 1 };
            dispatcher.send(
                MessageType::CreateObject,
                firebird_weapon::shot_from(self.x, self.y, direction),
            );
            dispatcher.send(
                MessageType::PlaySound,
                MessagePayload::Sound(SoundEvent::PlayerFire),
            );
        }
    }

    /// Draws the current wing frame for the side the bird faces.
    fn draw(&self) -> Option<RenderCommand> {
        let side = if self.heading < 0 { TILES_PER_SIDE } else { 0 };
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: side + FRAMES[self.frame],
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// The touching objects do the work, as for Jill.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Notes a deadly hit; the level screen fetches it with
    /// [`Self::take_player_kill`].
    fn on_kill(&mut self, _damage: i32, death_kind: DeathKind) {
        if !self.invincible {
            self.death = Some(death_kind);
        }
    }

    /// Returns the sprite rectangle.
    fn bounding_box(&self) -> Rect {
        let size = i32::from(FIREBIRD_SIZE);
        Rect::new(self.x, self.y, size, size)
    }

    /// Always active, like Jill.
    fn always_active(&self) -> bool {
        true
    }

    /// This entity is the controllable player.
    fn is_player(&self) -> bool {
        true
    }

    /// This is the firebird form.
    fn is_firebird(&self) -> bool {
        true
    }

    /// Moves with a lift or a shove.
    fn apply_platform_move(&mut self, dx: i32, dy: i32) {
        self.x += dx;
        self.y += dy;
        self.y_speed = 0;
    }

    /// Returns `true` between a deadly hit and the change back to Jill.
    fn is_dead(&self) -> bool {
        self.death.is_some()
    }

    /// Hands the deadly hit over to Jill.
    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.death.take()
    }

    /// Snapshots position, speed, direction and frame.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(obj.x_speed(), self.y_speed as i16);
        obj.set_sub_state(self.heading as u16);
        obj.set_counter(self.frame as i16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::backgrounds::StdBackgroundEntity;
    use openjill_core::BackgroundEntity;

    /// Unit under test: [`FirebirdPlayerEntity::update`] in open air.
    ///
    /// Invariants asserted: the bird sinks faster every tick up to its limit,
    /// Jump lifts it, and a turn starts at half speed.
    #[test]
    fn firebird_sinks_flaps_and_turns() {
        let air = || Box::new(StdBackgroundEntity::transparent()) as Box<dyn BackgroundEntity>;
        let grid = BackgroundGrid::new((0..64).map(|_| (0..32).map(|_| air()).collect()).collect());
        let item = JnObject::spawned(FIREBIRD_PLAYER_TYPE, 160, 160, 16, 16);
        let mut bird = FirebirdPlayerEntity::from_record(&item);
        let mut tick = |keys: &[InputCommand]| {
            let mut input = ActiveInput::new();
            for &key in keys {
                input.insert(key);
            }
            let before = bird.bounding_box();
            let state = RuntimeState::new();
            bird.update(&input, &state, &grid, &mut MessageDispatcher::new());
            let after = bird.bounding_box();
            (after.x - before.x, after.y - before.y)
        };
        assert_eq!([tick(&[]).1, tick(&[]).1, tick(&[]).1], [0, 1, 2]);
        for _ in 0..10 {
            tick(&[]);
        }
        assert_eq!(tick(&[InputCommand::Jump]).1, MAX_Y_SPEED);
        assert_eq!(tick(&[InputCommand::MoveRight]), (4, FLAP_SPEED));
        assert_eq!(tick(&[InputCommand::MoveRight]).0, 8);
        assert_eq!(tick(&[InputCommand::MoveLeft]).0, -4);
        assert_eq!(tick(&[InputCommand::MoveLeft]).0, -8);
    }
}
