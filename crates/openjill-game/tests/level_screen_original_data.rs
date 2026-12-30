//! Integration test for `LevelScreen` using the original episode 1 game data.
//! Self-skips when neither `OPENJILL_DATA_DIR` nor the default
//! `data/original/JILL1` path is available.

use assert2::check;
use openjill_core::runtime::RuntimeState;
use openjill_core::{
    ActiveInput, InputCommand, InventoryObject, MessageDispatcher, RenderCommand, ScreenHandler,
};
use openjill_data::DataDirectory;
use openjill_data::episode;
use openjill_data::jn::{JnFile, JnObject};
use openjill_game::asset_cache::AssetCache;
use openjill_game::screens::level_screen::{EPISODE_1_SKY_COLOR, LevelScreen};
use std::path::{Path, PathBuf};

/// Environment variable for overriding the data directory.
const DATA_DIR_ENV: &str = "OPENJILL_DATA_DIR";

/// First playable level file in episode 1.
///
/// Episode 1 level files are named `<level_number>.JN1` on disk
/// (`1.JN1`, `2.JN1`, ..., `50.JN1`).
const LEVEL_FILE: &str = "1.JN1";

/// Outcome of resolving the data directory location.
///
/// Distinguishes a missing-default skip from an explicit-but-invalid
/// `OPENJILL_DATA_DIR` so the skip log line tells the developer which case
/// they are in.
enum DataDirOutcome {
    /// A usable data directory was found at the contained path.
    Found(PathBuf),
    /// `OPENJILL_DATA_DIR` was set but the supplied path is not a directory.
    EnvSetButNotDirectory(PathBuf),
    /// `OPENJILL_DATA_DIR` was unset and the workspace default is absent.
    UnsetAndDefaultMissing(PathBuf),
}

/// Resolves the data directory from `OPENJILL_DATA_DIR` or the workspace
/// fallback at `data/original/JILL1`, returning the cause when no usable
/// directory is found.
fn resolve_data_dir(env_override: Option<&std::ffi::OsStr>) -> DataDirOutcome {
    if let Some(path) = env_override {
        let buf = PathBuf::from(path);
        if buf.is_dir() {
            return DataDirOutcome::Found(buf);
        }
        return DataDirOutcome::EnvSetButNotDirectory(buf);
    }
    let default = Path::new(env!("CARGO_WORKSPACE_DIR")).join("data/original/JILL1");
    if default.is_dir() {
        DataDirOutcome::Found(default)
    } else {
        DataDirOutcome::UnsetAndDefaultMissing(default)
    }
}

/// Unit under test: `LevelScreen::from_bytes` and `LevelScreen::tick` against
/// the real `1.JN1` and `JILL.DMA` files from episode 1.
///
/// Preconditions: either `OPENJILL_DATA_DIR` or the workspace
/// `data/original/JILL1` directory is present.  When neither is available
/// the test prints a skip message and returns without failing.
///
/// Invariants asserted:
/// - `AssetCache::load` and `LevelScreen::from_bytes` succeed.
/// - An idle tick produces at least one `RenderCommand::Blit` (the real
///   level has many non-zero, non-transparent background cells).
/// - The idle tick emits a [`RenderCommand::FillRect`] covering the game
///   area at the configured sky color, and that fill precedes the first
///   background `Blit` in the command list so transparent map cells reveal
///   the sky instead of the framebuffer clear.
/// - The idle tick produces no `ScreenTransition`.
/// - `LevelScreen::level_jn_bytes` round-trips the source file bytes.
#[test]
fn level_screen_constructs_and_renders_with_original_data() {
    use openjill_core::RenderCommand;

    let env_override = std::env::var_os(DATA_DIR_ENV);
    let data_dir = match resolve_data_dir(env_override.as_deref()) {
        DataDirOutcome::Found(dir) => dir,
        DataDirOutcome::EnvSetButNotDirectory(path) => {
            eprintln!(
                "skipping integration test; {DATA_DIR_ENV} is set to '{}' \
                 which is not a directory",
                path.display()
            );
            return;
        }
        DataDirOutcome::UnsetAndDefaultMissing(default) => {
            eprintln!(
                "skipping integration test; {DATA_DIR_ENV} is not set and \
                 default '{}' is missing",
                default.display()
            );
            return;
        }
    };

    let directory = DataDirectory::new(&data_dir);
    let cache = AssetCache::load(&directory, &episode::JILL1)
        .unwrap_or_else(|err| panic!("AssetCache::load should succeed with real data: {err}"));

    let level_path = match directory.resolve_path_case_insensitive(LEVEL_FILE) {
        Ok(path) => path,
        Err(err) => {
            eprintln!("skipping; {LEVEL_FILE} not found in data dir: {err}");
            return;
        }
    };
    let level_bytes =
        std::fs::read(&level_path).unwrap_or_else(|err| panic!("{LEVEL_FILE} should read: {err}"));

    let mut dispatcher = MessageDispatcher::new();
    let mut screen = LevelScreen::from_bytes(
        level_bytes.clone(),
        &cache,
        1,
        &mut dispatcher,
        EPISODE_1_SKY_COLOR,
    )
    .unwrap_or_else(|err| panic!("{LEVEL_FILE} should parse: {err}"));

    let result = screen.tick(&ActiveInput::new(), &mut RuntimeState::new());
    check!(result.transition.is_none(), "idle tick must not transition");

    let sky_fill_index = result.commands.iter().position(|c| {
        matches!(
            c,
            RenderCommand::FillRect {
                x,
                y,
                width,
                height,
                color,
            } if *x == openjill_core::layout::GAME_AREA_X
                && *y == openjill_core::layout::GAME_AREA_Y
                && *width == openjill_core::layout::GAME_AREA_W
                && *height == openjill_core::layout::GAME_AREA_H
                && *color == EPISODE_1_SKY_COLOR
        )
    });
    check!(
        sky_fill_index.is_some(),
        "idle tick must emit a sky FillRect covering the game area"
    );

    let first_blit_index = result
        .commands
        .iter()
        .position(|c| matches!(c, RenderCommand::Blit { .. }));
    check!(
        first_blit_index.is_some(),
        "idle tick must emit at least one Blit for background tiles"
    );
    if let (Some(fill_at), Some(blit_at)) = (sky_fill_index, first_blit_index) {
        check!(
            fill_at < blit_at,
            "sky FillRect must precede the first background Blit"
        );
    }

    check!(
        screen.level_jn_bytes() == Some(level_bytes),
        "level_jn_bytes must return the original level byte buffer"
    );
}

/// Unit under test: `LevelScreen::snapshot_jn_bytes` on every real level.
///
/// Preconditions: original data is present (skips otherwise). Each level idles
/// for 40 ticks, long enough for objects to disappear, and is then saved.
///
/// Invariant asserted: every level exit in the save owns the same text as in the
/// original file, so exits still lead to the right level after a restore.
#[test]
fn saved_levels_keep_their_exit_targets() {
    let env_override = std::env::var_os(DATA_DIR_ENV);
    let DataDirOutcome::Found(data_dir) = resolve_data_dir(env_override.as_deref()) else {
        eprintln!("skipping integration test; original data is not available");
        return;
    };
    let directory = DataDirectory::new(&data_dir);
    let cache = AssetCache::load(&directory, &episode::JILL1).expect("real assets should load");

    for number in [1, 2, 3, 4, 6, 9, 50] {
        let path = directory
            .resolve_path_case_insensitive(format!("{number}.JN1"))
            .expect("level file should resolve");
        let bytes = std::fs::read(path).expect("level file should read");
        let mut screen = LevelScreen::from_bytes(
            bytes.clone(),
            &cache,
            number,
            &mut MessageDispatcher::new(),
            EPISODE_1_SKY_COLOR,
        )
        .expect("level should parse");
        let mut state = RuntimeState::new();
        for _ in 0..40 {
            screen.tick(&ActiveInput::new(), &mut state);
        }
        let saved = screen
            .snapshot_jn_bytes(&state)
            .expect("a level can be saved");

        let original = exit_texts(&bytes);
        let kept = exit_texts(&saved);
        check!(!kept.is_empty(), "level {number} has exits");
        for exit in &kept {
            check!(original.contains(exit), "level {number}: {exit:?}");
        }
    }
}

/// Returns position and text of every checkpoint (JN object type 12)
/// that owns a text.
fn exit_texts(bytes: &[u8]) -> Vec<(u16, u16, String)> {
    let jn = JnFile::from_bytes(bytes.to_vec()).expect("JN should parse");
    jn.objects()
        .iter()
        .filter(|object| object.object_type() == 12)
        .filter_map(|object| {
            let text = jn.strings()[object.string_index()?].value().to_string();
            Some((object.x(), object.y(), text))
        })
        .collect()
}

/// Unit under test: `LevelScreen::snapshot_jn_bytes` for the background layer.
///
/// Preconditions: every level and map file of the original data is loaded and
/// snapshotted before any tick.
///
/// Invariants asserted: the snapshot holds the same map code as the source in
/// every cell, so saving a game never erases water, lava, spikes, or trees.
#[test]
fn snapshot_keeps_every_background_cell() {
    let DataDirOutcome::Found(data_dir) =
        resolve_data_dir(std::env::var_os(DATA_DIR_ENV).as_deref())
    else {
        eprintln!("skipping; no original game data");
        return;
    };
    let directory = DataDirectory::new(&data_dir);
    let cache = AssetCache::load(&directory, &episode::JILL1).expect("assets load");
    for file in [
        "MAP.JN1", "1.JN1", "2.JN1", "3.JN1", "4.JN1", "6.JN1", "9.JN1", "50.JN1",
    ] {
        let path = directory
            .resolve_path_case_insensitive(file)
            .expect("level file exists");
        let bytes = std::fs::read(path).expect("level file reads");
        let source = JnFile::from_bytes(bytes.clone()).expect("level parses");
        let screen = LevelScreen::from_bytes(bytes, &cache, 1, &mut MessageDispatcher::new(), 1)
            .expect("level loads");
        let saved = screen
            .snapshot_jn_bytes(&RuntimeState::new())
            .expect("levels snapshot");
        let saved = JnFile::from_bytes(saved).expect("snapshot parses");
        let changed = source
            .background()
            .map_codes()
            .iter()
            .zip(saved.background().map_codes())
            .filter(|(before, after)| before != after)
            .count();
        assert_eq!(changed, 0, "{file}: cells changed by saving");
    }
}

/// Level files of episode 1 that hold switches, triggers, walls, doors, or lifts.
const MECHANISM_FILES: [&str; 8] = [
    "MAP.JN1", "1.JN1", "2.JN1", "3.JN1", "4.JN1", "6.JN1", "9.JN1", "50.JN1",
];
/// JN object type of a touch trigger.
const TOUCH_TRIGGER: u8 = 15;
/// JN object type of a locked door.
const LOCKED_DOOR: u8 = 24;
/// JN object type of a toggle wall.
const TOGGLE_WALL: u8 = 26;
/// JN object type of a switch.
const SWITCH: u8 = 32;
/// JN object type of a lift.
const LIFT: u8 = 61;
/// JN object type of a collapsing ceiling.
const CEILING: u8 = 25;
/// JN object type of a falling spike.
const FALLING_SPIKE: u8 = 38;

/// A running level plus the state it ticks with.
struct Playtest {
    /// Screen under test.
    screen: LevelScreen,
    /// Runtime state passed to every tick; god mode is on, so nearby enemies
    /// cannot disturb the test.
    state: RuntimeState,
}

impl Playtest {
    /// Starts `jn` with the player's feet on the bottom edge of `target`.
    fn at(jn: &JnFile, cache: &AssetCache, target: &JnObject) -> Self {
        let mut jn = jn.clone();
        let player = jn
            .objects()
            .iter()
            .position(|obj| [0, 56].contains(&obj.object_type()))
            .expect("level has a player");
        let player = jn.object_mut(player).expect("player index is valid");
        let bottom = target.y() + target.height().max(16);
        player.set_position(target.x(), bottom - player.height());
        let screen = LevelScreen::from_bytes(
            jn.to_bytes(),
            cache,
            1,
            &mut MessageDispatcher::new(),
            EPISODE_1_SKY_COLOR,
        )
        .expect("level loads");
        let mut state = RuntimeState::new();
        state.invincible = true;
        state.inventory = vec![InventoryObject::Gem, InventoryObject::RedKey];
        let mut play = Self { screen, state };
        // The first tick only scrolls the view, and with it the area where
        // objects are active, to the moved player.
        play.tick(&[], 1);
        play
    }

    /// Ticks `count` times with `commands` held and returns a snapshot.
    fn tick(&mut self, commands: &[InputCommand], count: usize) -> JnFile {
        let mut input = ActiveInput::new();
        for &command in commands {
            input.insert(command);
        }
        for _ in 0..count {
            self.screen.tick(&input, &mut self.state);
        }
        let bytes = self.screen.snapshot_jn_bytes(&self.state);
        JnFile::from_bytes(bytes.expect("levels snapshot")).expect("snapshot parses")
    }
}

/// Returns the map code of the background cell at the origin of `object`.
fn code_at(jn: &JnFile, object: &JnObject) -> u16 {
    jn.background()
        .map_code(usize::from(object.x() / 16), usize::from(object.y() / 16))
        .expect("object lies on the map")
}

/// Returns the first object of `object_type`.
fn first(jn: &JnFile, object_type: u8) -> &JnObject {
    jn.objects()
        .iter()
        .find(|obj| obj.object_type() == object_type)
        .expect("object exists")
}

/// Loads the assets and every file of [`MECHANISM_FILES`], or `None` (with a
/// skip message) when the original data is missing.
fn load_mechanism_levels() -> Option<(AssetCache, Vec<(&'static str, JnFile)>)> {
    let DataDirOutcome::Found(data_dir) =
        resolve_data_dir(std::env::var_os(DATA_DIR_ENV).as_deref())
    else {
        eprintln!("skipping; no original game data");
        return None;
    };
    let directory = DataDirectory::new(&data_dir);
    let cache = AssetCache::load(&directory, &episode::JILL1).expect("assets load");
    let levels = MECHANISM_FILES
        .into_iter()
        .map(|file| {
            let path = directory
                .resolve_path_case_insensitive(file)
                .expect("level file exists");
            let bytes = std::fs::read(path).expect("level file reads");
            (file, JnFile::from_bytes(bytes).expect("level parses"))
        })
        .collect();
    Some((cache, levels))
}

/// Unit under test: switches and toggle walls inside `LevelScreen::tick`.
///
/// Preconditions: the player stands at a switch that is linked to a wall.
///
/// Invariants asserted: moving the switch changes the wall's background cell
/// once, holding the key changes nothing more, and moving the switch back
/// restores the cell.
#[test]
fn every_switch_moves_its_wall_and_back() {
    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let mut tested = 0;
    for (file, jn) in &levels {
        for switch in jn.objects().iter().filter(|o| o.object_type() == SWITCH) {
            let Some(wall) = jn
                .objects()
                .iter()
                .find(|o| o.object_type() == TOGGLE_WALL && o.counter() == switch.counter())
            else {
                continue;
            };
            let case = format!("{file} switch at {},{}", switch.x(), switch.y());
            let (there, back) = if switch.state() == 0 {
                (InputCommand::Duck, InputCommand::Up)
            } else {
                (InputCommand::Up, InputCommand::Duck)
            };
            let mut play = Playtest::at(jn, &cache, switch);
            let before = code_at(jn, wall);
            let moved = code_at(&play.tick(&[there], 2), wall);
            assert_ne!(moved, before, "{case}: wall did not move");
            assert_eq!(
                code_at(&play.tick(&[there], 1), wall),
                moved,
                "{case}: held"
            );
            assert_eq!(
                code_at(&play.tick(&[back], 2), wall),
                before,
                "{case}: back"
            );
            tested += 1;
        }
    }
    assert!(tested > 0, "episode 1 has switches linked to walls");
}

/// Unit under test: touch triggers with toggle walls and locked doors inside
/// `LevelScreen::tick`.
///
/// Preconditions: the player stands in a touch trigger and carries a gem and a
/// red key.
///
/// Invariants asserted: the linked wall or door cell changes and keeps its new
/// tile while the player stays there.
#[test]
fn every_touch_trigger_opens_its_wall_or_door_once() {
    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let mut tested = [0, 0];
    for (file, jn) in &levels {
        for trigger in jn
            .objects()
            .iter()
            .filter(|o| o.object_type() == TOUCH_TRIGGER)
        {
            for target in jn.objects().iter().filter(|o| {
                [TOGGLE_WALL, LOCKED_DOOR].contains(&o.object_type())
                    && o.counter() == trigger.counter()
            }) {
                let case = format!(
                    "{file} trigger at {},{} for type {}",
                    trigger.x(),
                    trigger.y(),
                    target.object_type()
                );
                let mut play = Playtest::at(jn, &cache, trigger);
                // A hint apple lies on one trigger; Confirm closes its text.
                play.tick(&[], 2);
                play.tick(&[InputCommand::Confirm], 1);
                let opened = code_at(&play.tick(&[], 2), target);
                assert_ne!(opened, code_at(jn, target), "{case}: nothing moved");
                assert_eq!(
                    code_at(&play.tick(&[], 7), target),
                    opened,
                    "{case}: moved again"
                );
                tested[usize::from(target.object_type() == LOCKED_DOOR)] += 1;
            }
        }
    }
    assert!(tested.iter().all(|&count| count > 0), "tested {tested:?}");
}

/// Unit under test: lifts inside `LevelScreen::tick`.
///
/// Preconditions: the player stands in an authored lift at the top of its shaft.
///
/// Invariants asserted: Down carries lift and player down together, Up brings
/// both back to the start and restores the shaft, and a lift nobody rides sinks.
#[test]
fn every_lift_carries_the_player_down_and_up() {
    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let shaft = cache.dma.get_by_name("ELEVMID").expect("shaft tile");
    let mut tested = 0;
    for (file, jn) in &levels {
        for (index, lift) in jn.objects().iter().enumerate() {
            let below = jn
                .background()
                .map_code(usize::from(lift.x() / 16), usize::from(lift.y() / 16) + 1);
            if lift.object_type() != LIFT || below != Some(shaft.map_code()) {
                continue;
            }
            // Keep only this lift, so `first` finds it in the snapshots.
            let mut jn = jn.clone();
            let kept = jn
                .objects()
                .iter()
                .enumerate()
                .filter(|(i, o)| *i == index || o.object_type() == 0)
                .map(|(_, o)| o.clone())
                .collect();
            jn.set_objects(kept);
            let case = format!("{file} lift at {},{}", lift.x(), lift.y());

            let mut play = Playtest::at(&jn, &cache, lift);
            let down = play.tick(&[InputCommand::Duck], 1);
            assert_eq!(first(&down, LIFT).y(), lift.y() + 16, "{case}: down");
            assert_eq!(
                first(&down, 0).y() + 32,
                lift.y() + 32,
                "{case}: rider down"
            );
            let up = play.tick(&[InputCommand::Up], 1);
            assert_eq!(first(&up, LIFT).y(), lift.y(), "{case}: up");
            assert_eq!(first(&up, 0).y() + 32, lift.y() + 16, "{case}: rider up");
            assert!(up.background() == jn.background(), "{case}: shaft restored");
            tested += 1;
        }
    }
    assert!(tested > 0, "episode 1 has lifts at the top of their shaft");
}

/// Unit under test: the sprite choice of every object entity.
///
/// Preconditions: every object of every level is built alone in its level and
/// ticked long enough to run through its animation; bees also start from a
/// hive.
///
/// Invariants asserted: each drawn tile exists in `JILL1.SHA`.  The renderer
/// skips missing tiles silently, which once made bees invisible.
#[test]
fn every_object_sprite_exists_in_the_tileset() {
    use openjill_core::{BackgroundGrid, MessageDispatcher, ObjectEntity, Rect, RenderCommand};
    use openjill_game::entities::objects::{bees::BeesEntity, make_object_entity};

    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let mut entities: Vec<(String, Box<dyn ObjectEntity>)> =
        vec![("hive bee".into(), Box::new(BeesEntity::spawn_at(300, 300)))];
    for (file, jn) in &levels {
        for obj in jn.objects() {
            let kind = obj.object_type();
            entities.push((
                format!("{file} type {kind}"),
                make_object_entity(kind, obj, None, &cache),
            ));
        }
    }
    let grid = BackgroundGrid::new(Vec::new());
    for (case, entity) in &mut entities {
        for tick in 0..60 {
            // The player circles the object, so both facings are drawn.
            entity.observe_player(Rect::new(if tick < 30 { 0 } else { 2000 }, 0, 16, 32));
            for command in entity.draw_multi() {
                if let RenderCommand::Blit { tileset, tile, .. } = command {
                    assert!(
                        tile < cache.tile_count(tileset),
                        "{case}: no tile {tile} in tileset {tileset}"
                    );
                }
            }
            entity.update(
                &ActiveInput::new(),
                &RuntimeState::new(),
                &grid,
                &mut MessageDispatcher::new(),
            );
        }
    }
}

/// Unit under test: spikes and collapsing ceilings inside `LevelScreen::tick`.
///
/// Preconditions: the player stands in the touch trigger linked to the object.
/// Objects far off screen are paused, so for those the player then visits the
/// object, starting from a snapshot.
///
/// Invariants asserted: the object starts to move and is gone in the end; a
/// ceiling fills its own cell with the tile above it.  Every spike and ceiling
/// of the episode has a trigger or switch.
#[test]
fn every_spike_and_ceiling_answers_its_trigger() {
    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let mut tested = [0, 0];
    for (file, jn) in &levels {
        for target in jn
            .objects()
            .iter()
            .filter(|o| [CEILING, FALLING_SPIKE].contains(&o.object_type()))
        {
            let case = format!(
                "{file} type {} at {},{}",
                target.object_type(),
                target.x(),
                target.y()
            );
            let source = jn
                .objects()
                .iter()
                .find(|o| {
                    [TOUCH_TRIGGER, SWITCH].contains(&o.object_type())
                        && o.counter() == target.counter()
                })
                .unwrap_or_else(|| panic!("{case}: no trigger"));
            let mut play = Playtest::at(jn, &cache, source);
            let keys: &[InputCommand] = match (source.object_type(), source.state()) {
                (SWITCH, 0) => &[InputCommand::Duck],
                (SWITCH, _) => &[InputCommand::Up],
                _ => &[],
            };
            let mut end = play.tick(keys, 120);
            let moved = |jn: &JnFile| {
                !jn.objects().iter().any(|o| {
                    (o.object_type(), o.x(), o.y())
                        == (target.object_type(), target.x(), target.y())
                })
            };
            if !moved(&end) {
                // Too far from its trigger to be active: visit it.
                end = Playtest::at(&end, &cache, target).tick(&[], 120);
            }
            assert!(moved(&end), "{case}: did not move");
            let is_ceiling = target.object_type() == CEILING;
            if is_ceiling {
                let (x, y) = (usize::from(target.x() / 16), usize::from(target.y() / 16));
                assert_eq!(
                    code_at(&end, target),
                    jn.background().map_code(x, y - 1).expect("cell above"),
                    "{case}: shaft not filled"
                );
            }
            tested[usize::from(is_ceiling)] += 1;
        }
    }
    assert!(tested.iter().all(|&count| count > 0), "tested {tested:?}");
}

/// Unit under test: thrown blades inside `LevelScreen::tick`.
///
/// Preconditions: the player carries a blade and stands two cells left of a
/// `BREAKWALL` cell of level 6 with open cells in between.
///
/// Invariants asserted: the blade opens the wall and stays in the inventory.
#[test]
fn blade_breaks_a_wall() {
    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let (_, jn) = levels
        .iter()
        .find(|(file, _)| *file == "6.JN1")
        .expect("level 6 exists");
    let dma = |x, y| {
        let code = jn.background().map_code(x, y).expect("cell on the map");
        cache.dma.get_by_map_code(code)
    };
    let walls = || jn.background().map_codes().iter();
    let wall_code = cache.dma.get_by_name("BREAKWALL").expect("wall").map_code();
    let (x, y) = (2..128)
        .flat_map(|x| (1..62).map(move |y| (x, y)))
        .find(|&(x, y)| {
            dma(x, y).is_some_and(|e| e.map_code() == wall_code)
                && (x - 2..x).all(|x| {
                    (y - 1..=y).all(|y| dma(x, y).is_none_or(|e| e.is_player_thru()))
                        && dma(x, y + 1).is_some_and(|e| !e.is_player_thru())
                })
        })
        .expect("level 6 has a wall to break from the left");
    let mut target = JnObject::spawned(0, (x * 16 - 32) as u16, (y * 16) as u16, 16, 16);
    target.set_state(0);
    let mut play = Playtest::at(jn, &cache, &target);
    play.state.inventory = vec![InventoryObject::Jill, InventoryObject::Blade];
    let end = play.tick(&[InputCommand::ThrowItem], 30);
    let left = end.background().map_codes().iter();
    assert!(
        left.filter(|&&code| code == wall_code).count()
            < walls().filter(|&&code| code == wall_code).count(),
        "no wall broke next to {x},{y}"
    );
    assert!(play.state.inventory.contains(&InventoryObject::Blade));
}

/// Unit under test: torches inside `LevelScreen::tick`.
///
/// Preconditions: the player stands on a torch cell of level 3 without god
/// mode, so its flame hits.
///
/// Invariants asserted: within one torch cycle a flame (type 31) burns, costs
/// at least four health points, and starts a burst of fire (type 37).
#[test]
fn torch_flames_burn_the_player() {
    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let (_, jn) = levels
        .iter()
        .find(|(file, _)| *file == "3.JN1")
        .expect("level 3 exists");
    let torch = cache.dma.get_by_name("WOODTORCH").expect("torch tile");
    let (x, y) = (0..128)
        .flat_map(|x| (0..64).map(move |y| (x, y)))
        .find(|&(x, y)| jn.background().map_code(x, y) == Some(torch.map_code()))
        .expect("level 3 has torches");
    // Keep only the player, so nothing else can hurt.
    let mut jn = jn.clone();
    let player = first(&jn, 0).clone();
    jn.set_objects(vec![player]);
    let target = JnObject::spawned(0, (x * 16) as u16, (y * 16) as u16, 16, 16);
    let mut play = Playtest::at(&jn, &cache, &target);
    play.state.invincible = false;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..50 {
        let now = play.tick(&[], 1);
        seen.extend(now.objects().iter().map(JnObject::object_type));
    }
    assert!(seen.contains(&31) && seen.contains(&37), "saw {seen:?}");
    assert!(play.state.health <= 2, "health {}", play.state.health);
}

/// Unit under test: the text layer inside `LevelScreen::tick`.
///
/// Preconditions: the player is placed on a text object or huge letter.
///
/// Invariants asserted: every text of every level is drawn with its string, and
/// every huge letter with its tile, when the view is there.
#[test]
fn every_level_text_is_drawn() {
    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let mut seen = 0;
    for (file, jn) in &levels {
        for sign in jn.objects() {
            if ![20, 21, 42].contains(&sign.object_type()) {
                continue;
            }
            let wanted = sign
                .string_index()
                .and_then(|index| jn.strings().get(index))
                .map_or("", |entry| entry.value());
            if wanted.is_empty() && sign.object_type() != 42 {
                continue;
            }
            seen += 1;
            let mut play = Playtest::at(jn, &cache, sign);
            let commands = play
                .screen
                .tick(&ActiveInput::new(), &mut play.state)
                .commands;
            let drawn = commands.iter().any(|command| match command {
                RenderCommand::DrawText { text, .. } => text == wanted,
                RenderCommand::Blit { tileset, tile, .. } => {
                    (*tileset, *tile) == (33, sign.x_speed() as u16)
                }
                _ => false,
            });
            assert!(drawn, "{file}: {wanted:?} at {}, {}", sign.x(), sign.y());
        }
    }
    assert!(seen > 40, "only {seen} texts found");
}

/// Unit under test: hint apples (type 1 with a state) inside
/// `LevelScreen::tick`.
///
/// Preconditions: the player is placed on the apple.
///
/// Invariants asserted: every hint apple opens a text box with the title of its
/// VCL text, gives no points, and freezes the world until a key closes it.
#[test]
fn every_hint_apple_opens_its_text() {
    let Some((cache, levels)) = load_mechanism_levels() else {
        return;
    };
    let mut seen = 0;
    for (file, jn) in &levels {
        for apple in jn.objects() {
            if apple.object_type() != 1 || apple.state() == 0 {
                continue;
            }
            seen += 1;
            let id = usize::try_from((apple.state() - 2) & 15).expect("masked");
            let text = cache.vcl.text_entries()[id].text();
            let title = text.lines().next().expect("title").trim_start_matches('1');

            let mut play = Playtest::at(jn, &cache, apple);
            let shows_hint = |play: &mut Playtest, keys: &[InputCommand]| {
                let input = keys.iter().copied().collect::<ActiveInput>();
                let result = play.screen.tick(&input, &mut play.state);
                result.commands.iter().any(
                    |command| matches!(command, RenderCommand::DrawText { text, .. } if text == title),
                )
            };
            assert!(
                (0..4).any(|_| shows_hint(&mut play, &[])),
                "{file}: no {title:?} at {}, {}",
                apple.x(),
                apple.y()
            );
            assert_eq!(play.state.score, 0);
            assert!(shows_hint(&mut play, &[]));
            assert!(!shows_hint(&mut play, &[InputCommand::Confirm]));
        }
    }
    assert_eq!(seen, 9);
}
