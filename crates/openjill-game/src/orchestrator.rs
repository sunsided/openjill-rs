//! Game orchestrator: owns the active screen handler and drives the tick and
//! transition loop.

use openjill_core::{
    ActiveInput, InventoryObject, MAP_LEVEL, MessageDispatcher, RenderCommand, RuntimeState,
    ScreenHandler, ScreenTransition, SoundEvent,
};
use openjill_data::cfg::{CfgFile, CfgHighScore, CfgSaveSlot};
use openjill_data::episode::Episode;
use openjill_data::jn::{JnFile, JnReadError, JnSaveData};
use openjill_data::{DataDirectory, DataDirectoryError};
use thiserror::Error;

use crate::asset_cache::{AssetCache, AssetError};
use crate::saves::{RuntimeDir, SaveStore, SaveStoreError};
use crate::screens::editor_screen::EditorScreen;
use crate::screens::high_score_entry::HighScoreEntryScreen;
use crate::screens::intro_screens::{
    credits_screen, noisemaker_screen, ordering_info_screen, story_screen,
};
use crate::screens::level_screen::{
    EPISODE_1_SKY_COLOR, LevelScreen, begin_player, place_player_at_checkpoint,
};
use crate::screens::start_menu::StartMenuScreen;

/// Constructs a fresh [`StartMenuScreen`] from the given asset cache and the
/// runtime config.
///
/// `cfg` is the live runtime config (from the [`SaveStore`]) so the start
/// menu's high-score panel and load-game overlay reflect recorded scores and
/// saved games rather than the original shipped episode CFG (e.g. `JILL1.CFG`).
fn make_start_menu(cache: &AssetCache, cfg: &CfgFile, episode: &Episode) -> StartMenuScreen {
    StartMenuScreen::new(
        cache.intro_jn.clone(),
        episode.intro_jn(),
        cache.dma.clone(),
        cache.vcl.clone(),
        cfg.clone(),
        &cache.sha,
    )
}

/// Returns `true` when a transition installs a menu / passive screen that
/// should ignore keys held over from the previous screen until they are
/// released.
///
/// These screens act on a single key press (the start menu confirms a
/// selection; the story / credits / ordering / noisemaker screens dismiss on
/// any key), so a key still held from the screen that triggered the transition
/// would otherwise fire an unintended action on the first tick.  Gameplay
/// destinations ([`ScreenTransition::Level`] / [`ScreenTransition::Map`] /
/// [`ScreenTransition::RestartLevel`]) are excluded so a movement key held
/// through a level-change door keeps the player moving, matching the original.
fn transition_resets_input(transition: &ScreenTransition) -> bool {
    matches!(
        transition,
        ScreenTransition::StartMenu
            | ScreenTransition::Story
            | ScreenTransition::Credits
            | ScreenTransition::OrderingInfo
            | ScreenTransition::Noisemaker
            // The editor is entered via the Ctrl+E chord, so the held Ctrl/E
            // must not bleed into the editor's first tick as a paint/move.
            | ScreenTransition::Editor
            // RecordHighScore resets to the start menu via reset_to_start_menu,
            // so a held confirm key would bleed into it the same way.
            | ScreenTransition::RecordHighScore { .. }
    )
}

/// Owns the current screen handler and drives the game tick and transition loop.
///
/// Constructed once at application start from a [`DataDirectory`]. The winit
/// event loop calls [`GameOrchestrator::tick`] at approximately 18 Hz (every
/// 55 ms) and passes the returned render commands to the presenter.
pub struct GameOrchestrator {
    /// Pre-loaded game assets shared across all screens.
    cache: AssetCache,
    /// Persistent game state carried across screen transitions.
    state: RuntimeState,
    /// Currently active screen handler.
    handler: Box<dyn ScreenHandler>,
    /// Data directory used to open JN files on screen transitions.
    ///
    /// Used when `apply_transition` loads a JN file for a new `LevelScreen`.
    data_dir: DataDirectory,
    /// Active episode descriptor used to address per-episode JN filenames
    /// during screen transitions.
    episode: &'static Episode,
    /// Serialized world-map JN bytes preserved for save and restore operations.
    ///
    /// Populated from the outgoing handler's [`ScreenHandler::map_jn_bytes`]
    /// before each transition, mirroring `putCurrentLevelInFileMemory` from the
    /// Java reference implementation.
    map_jn_bytes: Option<Vec<u8>>,
    /// JN bytes of the current level as the player entered (or restored) it.
    ///
    /// Used to satisfy `ScreenTransition::RestartLevel`.
    level_jn_bytes: Option<Vec<u8>>,
    /// Level number associated with [`level_jn_bytes`], when one is cached.
    ///
    /// [`level_jn_bytes`]: GameOrchestrator::level_jn_bytes
    level_jn_number: Option<i32>,
    /// Shared message dispatcher used by level screens to receive
    /// `CheckpointChangeLevel`, `CheckpointChangeLevelPrevious`, and
    /// `DieRestartLevel` messages from gameplay subsystems.
    ///
    /// Every new [`LevelScreen`] gets a fresh dispatcher, so stale handlers
    /// from a previous level do not survive the transition.
    dispatcher: MessageDispatcher,
    /// Render commands from the most recent game tick.
    ///
    /// Cached here for the event loop to re-present on vsync ticks that do not
    /// fire a game tick. Actual command execution via `execute_and_present` is
    /// wired in child issue 3.
    last_commands: Vec<RenderCommand>,
    /// Snapshot of [`RuntimeState`] taken the moment a new level is entered.
    ///
    /// Used by `RestartLevel` to restore health, inventory, and score to their
    /// level-entry values, like `loadRestartLevel` in the Java reference.
    level_entry_state: Option<RuntimeState>,
    /// Set to `true` when the active handler requests [`ScreenTransition::Quit`].
    quitting: bool,
    /// Sound cues emitted by the active handler on the most recent tick, drained
    /// by the host via [`GameOrchestrator::take_sound_events`] and forwarded to
    /// the audio backend. The gameplay/orchestrator layer never links `rodio`;
    /// this `Vec<SoundEvent>` is the rodio-free boundary.
    sound_events: Vec<SoundEvent>,
    /// Set after a transition installs a menu / passive screen so keys still
    /// held from the previous screen are ignored until released.  Prevents a
    /// confirm key (e.g. the in-level "really quit?" YES press) from bleeding
    /// into the freshly built start menu and immediately re-triggering its
    /// default action (auto-selecting PLAY -> world map).  Mirrors the Java
    /// reference, which calls `keyboard.clear()` before switching screens from
    /// a menu (`AbstractMenuJillLevel.validateMenu`).
    suppress_input_until_release: bool,
    /// Writable runtime storage for save games, high scores, and the working
    /// config copy.  Seeded from the original (read-only) `JILL1.CFG` on first
    /// launch; the save/restore and high-score menu layer drives this.
    saves: SaveStore,
}

impl GameOrchestrator {
    /// Constructs the orchestrator, loads assets, and boots [`StartMenuScreen`]
    /// for `episode`.
    ///
    /// Returns [`OrchestratorError`] if any required asset file is missing or
    /// fails to parse.
    pub fn new(
        data_dir: DataDirectory,
        episode: &'static Episode,
    ) -> Result<Self, OrchestratorError> {
        let cache = AssetCache::load(&data_dir, episode)?;
        // Open the writable runtime store before moving `data_dir` into `Self`;
        // this seeds the per-user config copy from the original on first launch.
        let saves = SaveStore::open(&data_dir, episode)?;
        let handler: Box<dyn ScreenHandler> =
            Box::new(make_start_menu(&cache, saves.cfg(), episode));
        Ok(Self {
            cache,
            state: RuntimeState::new(),
            handler,
            data_dir,
            episode,
            map_jn_bytes: None,
            level_jn_bytes: None,
            level_jn_number: None,
            dispatcher: MessageDispatcher::new(),
            last_commands: Vec::new(),
            level_entry_state: None,
            quitting: false,
            sound_events: Vec::new(),
            suppress_input_until_release: false,
            saves,
        })
    }

    /// Returns a mutable reference to the orchestrator's shared message
    /// dispatcher.
    ///
    /// Gameplay subsystems publish level-transition messages
    /// (`CheckpointChangeLevel`, `CheckpointChangeLevelPrevious`,
    /// `DieRestartLevel`) here; an active [`LevelScreen`] is registered as a
    /// subscriber.  Tests use this accessor to dispatch synthetic messages.
    pub fn dispatcher_mut(&mut self) -> &mut MessageDispatcher {
        &mut self.dispatcher
    }

    /// Applies `transition` immediately, bypassing the message-dispatcher
    /// pipeline.
    ///
    /// Intended for developer tooling (e.g. the debug `F9` key) that needs to
    /// drop the orchestrator into a specific screen without standing up a full
    /// gameplay loop first.
    pub fn force_transition(&mut self, transition: ScreenTransition) {
        self.apply_transition(transition);
    }

    /// Advances the active screen handler by one fixed game tick.
    ///
    /// Applies any [`ScreenTransition`] returned by the handler, then prepends the static
    /// status bar commands before the handler's commands. The returned command list begins with
    /// the status bar so renderers always draw it first without each screen needing to emit it.
    pub fn tick(&mut self, input: &ActiveInput) -> Vec<RenderCommand> {
        // After switching to a menu / passive screen, ignore keys held over
        // from the previous screen until they are released, then resume normal
        // input.  A held key is not a fresh press, so it must not drive the new
        // screen's per-key rising-edge logic (which would, for example, treat a
        // held confirm key as an immediate menu selection).
        let empty_input = ActiveInput::new();
        if self.suppress_input_until_release && input.is_empty() {
            self.suppress_input_until_release = false;
        }
        let effective_input = if self.suppress_input_until_release {
            &empty_input
        } else {
            input
        };

        let result = self.handler.tick(effective_input, &mut self.state);
        // Capture the sounds this handler emitted before any transition swap, so
        // the host can forward them to the audio backend after the tick.
        self.sound_events = result.sound_events;
        if let Some(transition) = result.transition {
            // Only arm the guard when keys are actually held: a screen that
            // auto-advances on a timer (e.g. the intro -> start menu) transitions
            // with empty input, and arming then would swallow the user's first
            // fresh key press on the new screen.
            let guard_input = !input.is_empty() && transition_resets_input(&transition);
            self.apply_transition(transition);
            if guard_input {
                self.suppress_input_until_release = true;
            }
        }
        // The typed-text channel is single-tick: clear it once the handler has
        // had its chance to consume it for text entry.
        self.state.text_input.clear();
        let mut commands = crate::status_bar::status_bar_commands();
        commands.extend(result.commands);
        self.last_commands = commands.clone();
        commands
    }

    /// Removes and returns the sound cues emitted on the most recent [`tick`],
    /// leaving the buffer empty.
    ///
    /// The host (the winit `GameApp`) calls this after each tick and forwards
    /// the cues to the audio backend, keeping the gameplay layer `rodio`-free.
    ///
    /// [`tick`]: GameOrchestrator::tick
    pub fn take_sound_events(&mut self) -> Vec<SoundEvent> {
        std::mem::take(&mut self.sound_events)
    }

    /// Returns whether in-game sound is enabled (the NOISE toggle).
    ///
    /// The host mutes the audio backend when this is `false`.
    pub fn noise_enabled(&self) -> bool {
        self.state.noise_enabled
    }

    /// Sets the printable characters typed since the previous tick, for text
    /// entry (save / high-score names).
    ///
    /// The host calls this before [`tick`], which clears the buffer after the
    /// active screen has consumed it.
    ///
    /// [`tick`]: GameOrchestrator::tick
    pub fn set_text_input(&mut self, text: &[char]) {
        self.state.text_input.clear();
        self.state.text_input.extend_from_slice(text);
    }

    /// Returns `true` when the active handler has requested
    /// [`ScreenTransition::Quit`].
    pub fn is_quitting(&self) -> bool {
        self.quitting
    }

    /// Returns a reference to the pre-loaded asset cache.
    pub fn cache(&self) -> &AssetCache {
        &self.cache
    }

    /// Returns the render commands produced by the most recent game tick.
    pub fn last_commands(&self) -> &[RenderCommand] {
        &self.last_commands
    }

    /// Returns the current high-score table from the runtime config.
    pub fn high_scores(&self) -> &[CfgHighScore] {
        self.saves.high_scores()
    }

    /// Returns the current save slots from the runtime config.
    pub fn save_slots(&self) -> &[CfgSaveSlot] {
        self.saves.save_slots()
    }

    /// Records a new high score (sorted, capped) and persists the config.
    pub fn record_high_score(&mut self, name: &str, score: i32) -> Result<(), SaveStoreError> {
        self.saves.record_high_score(name, score)
    }

    /// Snapshots the current game into `slot` under `name`.
    ///
    /// Captures a **live** JN snapshot of the active screen
    /// ([`ScreenHandler::snapshot_jn_bytes`]) - the current background, object
    /// entities, and runtime save-data - and pairs it with the orchestrator's
    /// cached map bytes when saving inside a level. On the map the live
    /// snapshot fills both halves. Returns [`SaveError::NothingToSave`] when no
    /// game is running (e.g. from the start menu).
    pub fn save_to_slot(&mut self, slot: usize, name: &str) -> Result<(), SaveError> {
        // A save requires an active game screen producing a live snapshot;
        // the start menu / intro screens return `None`.
        let Some(live) = self.handler.snapshot_jn_bytes(&self.state) else {
            return Err(SaveError::NothingToSave);
        };
        // In a level the live snapshot fills the level half and the cached
        // bytes fill the map half. On the map it fills both: there may be no
        // level yet, and restore reads the level half to learn where the player
        // was, which only the live map snapshot records as `MAP_LEVEL`.
        let (map, level): (Option<&[u8]>, Option<&[u8]>) = if self.handler.is_world_map() {
            (Some(live.as_slice()), Some(live.as_slice()))
        } else {
            (self.map_jn_bytes.as_deref(), Some(live.as_slice()))
        };
        let (Some(map), Some(level)) = (map, level) else {
            return Err(SaveError::NothingToSave);
        };
        self.saves.save_game(slot, name, map, level)?;
        Ok(())
    }

    /// Restores a saved game from `slot`, replacing the active screen and
    /// seeding [`RuntimeState`] from the saved snapshot's save-data block.
    ///
    /// Reads back the `(map, level)` JN snapshots, caches the map bytes for the
    /// next `Map` transition, and reconstructs the saved screen: the world map
    /// when the saved level number is [`MAP_LEVEL`], otherwise the level.
    /// Health, score, and inventory are restored from the reconstructed
    /// screen's save-data block.
    ///
    /// The restore is **transactional**: every fallible step (parsing the
    /// snapshots, constructing the replacement screen into a fresh dispatcher)
    /// runs into locals before any field of `self` is mutated, so a corrupt or
    /// incomplete save leaves the current game fully intact.
    pub fn restore_from_slot(&mut self, slot: usize) -> Result<(), SaveError> {
        let (map_bytes, level_bytes) = self.saves.load_game(slot)?;
        let level_jn = JnFile::from_bytes(level_bytes.clone()).map_err(SaveError::Parse)?;
        let level_number = i32::from(level_jn.save_data().level() as i16);

        // Level 0 marks map saves written by older versions, which stored the
        // authored level file in the level half.
        if level_number == MAP_LEVEL || level_number == 0 {
            // Saved on the world map: its (live) save-data block carries the
            // runtime state.
            let map_jn = JnFile::from_bytes(map_bytes.clone()).map_err(SaveError::Parse)?;
            self.install_level(map_bytes.clone(), MAP_LEVEL)
                .map_err(SaveError::Parse)?;
            self.state = self.runtime_state_from(map_jn.save_data());
        } else {
            self.install_level(level_bytes, level_number)
                .map_err(SaveError::Parse)?;
            self.state = self.runtime_state_from(level_jn.save_data());
        }
        self.map_jn_bytes = Some(map_bytes);
        self.level_entry_state = Some(self.state.clone());
        Ok(())
    }

    /// Reads a level or map file from the data directory.
    fn read_level_file(&self, file: &str) -> Result<Vec<u8>, LevelLoadError> {
        let path = self
            .data_dir
            .resolve_path_case_insensitive(file)
            .map_err(LevelLoadError::Resolve)?;
        std::fs::read(path).map_err(LevelLoadError::Read)
    }

    /// Makes a [`LevelScreen`] built from `bytes` the active screen, with a
    /// fresh dispatcher, and keeps `bytes` for a restart.  Changes nothing on
    /// `self` when `bytes` do not parse.
    fn install_level(&mut self, bytes: Vec<u8>, number: i32) -> Result<(), JnReadError> {
        let mut dispatcher = MessageDispatcher::new();
        let screen = LevelScreen::from_bytes(
            bytes.clone(),
            &self.cache,
            number,
            &mut dispatcher,
            EPISODE_1_SKY_COLOR,
        )?;
        self.dispatcher = dispatcher;
        self.handler = Box::new(screen);
        self.level_jn_bytes = Some(bytes);
        self.level_jn_number = Some(number);
        Ok(())
    }

    /// Opens the world map: the bytes from the last visit, or the authored map
    /// file on the first one.
    fn enter_map(&mut self) -> Result<(), LevelLoadError> {
        let visited = self.map_jn_bytes.clone();
        let is_snapshot = visited.is_some();
        let bytes = match visited {
            Some(bytes) => bytes,
            None => self.read_level_file(&self.episode.map_jn())?,
        };
        let mut jn = JnFile::from_bytes(bytes).map_err(LevelLoadError::Parse)?;
        if !is_snapshot {
            begin_player(&mut jn);
        }
        self.install_level(jn.to_bytes(), MAP_LEVEL)
            .map_err(LevelLoadError::Parse)?;
        // Authored files carry leftover bytes where snapshots keep the items
        // beyond slot 16.
        if is_snapshot {
            self.begin_level(&jn.save_data().full_inventory());
        } else {
            self.begin_level(jn.save_data().inventory());
        }
        Ok(())
    }

    /// Resets health and inventory for a newly entered level or map and keeps
    /// the result for restarts.
    ///
    /// Like Java `loadNewLevelFromMap` and `loadMapFromLevel`, the player
    /// starts with the `items` stored in the file; only gems and score carry
    /// over.  Gems in `items` are skipped: Java adds them to the carried ones
    /// and so duplicates gems on every return to the map.
    fn begin_level(&mut self, items: &[u16]) {
        let is_gem = |item: &InventoryObject| *item == InventoryObject::Gem;
        self.state.inventory.retain(is_gem);
        let items = items
            .iter()
            .filter_map(|&index| InventoryObject::from_index(index))
            .filter(|item| !is_gem(item));
        self.state.inventory.splice(0..0, items);
        self.state.health = RuntimeState::new().health;
        self.level_entry_state = Some(self.state.clone());
    }

    /// Enters level `number` from its authored `file`, at the checkpoint that
    /// starts it.
    fn enter_level(&mut self, file: &str, number: i32) -> Result<(), LevelLoadError> {
        let mut jn =
            JnFile::from_bytes(self.read_level_file(file)?).map_err(LevelLoadError::Parse)?;
        place_player_at_checkpoint(&mut jn, number);
        self.install_level(jn.to_bytes(), number)
            .map_err(LevelLoadError::Parse)?;
        self.begin_level(jn.save_data().inventory());
        Ok(())
    }

    /// Restarts the current level or map after a death.
    ///
    /// Returns `false` when there is no level to restart.
    fn restart_level(&mut self) -> bool {
        let (Some(bytes), Some(number)) = (self.level_jn_bytes.clone(), self.level_jn_number)
        else {
            return false;
        };
        if self.install_level(bytes, number).is_err() {
            return false;
        }
        if let Some(entry) = &self.level_entry_state {
            self.state.health = entry.health;
            self.state.inventory = entry.inventory.clone();
            self.state.score = entry.score;
        }
        true
    }

    /// Builds a fresh [`RuntimeState`] from a saved JN save-data block.
    fn runtime_state_from(&self, save_data: &JnSaveData) -> RuntimeState {
        let mut state = self.state.clone();
        state.level = i32::from(save_data.level() as i16);
        state.health = i32::from(save_data.health());
        state.score = save_data.score() as i32;
        state.inventory = save_data
            .full_inventory()
            .into_iter()
            .filter_map(InventoryObject::from_index)
            .collect();
        state
    }

    /// Applies a screen transition returned by the active handler.
    ///
    /// When the outgoing handler owns map JN bytes, captures them into
    /// [`map_jn_bytes`] before swapping (mirroring `putCurrentLevelInFileMemory`
    /// from the Java reference). Handlers that do not own a JN file return
    /// `None`, and the stored bytes are left intact so map state survives
    /// trips through the intro/credits screens. The [`ScreenTransition::StartMenu`]
    /// arm is the exception: returning to the title menu ends the run, so it
    /// resets the runtime state and clears the cached bytes, after asking for a
    /// name when the score makes the high-score table.
    ///
    /// [`map_jn_bytes`]: GameOrchestrator::map_jn_bytes
    fn apply_transition(&mut self, transition: ScreenTransition) {
        // Capture the outgoing screen's JN bytes before swapping. For the world
        // map, capture a *live* snapshot (current player position + the already
        // -used level entrances dropped, since a fired checkpoint snapshots to
        // `None`) so progress survives the trip into and back out of a level.
        // Re-using the authored MAP.JN1 bytes would respawn Jill at the start
        // every time, stranding her at the first level.
        let captured_map = if self.handler.is_world_map() {
            self.handler.snapshot_jn_bytes(&self.state)
        } else {
            self.handler.map_jn_bytes()
        };
        if let Some(bytes) = captured_map {
            self.map_jn_bytes = Some(bytes);
        }

        match transition {
            ScreenTransition::StartMenu => {
                // Quitting is the only way a run ends. A qualifying score asks
                // for a name first; `RecordHighScore` then does the reset.
                if self.score_qualifies(self.state.score) {
                    self.dispatcher.clear();
                    self.handler = Box::new(HighScoreEntryScreen::new(
                        self.state.score,
                        self.saves.high_scores().to_vec(),
                        self.last_commands.clone(),
                    ));
                } else {
                    self.reset_to_start_menu();
                }
            }
            ScreenTransition::Story => {
                self.dispatcher.clear();
                self.handler = Box::new(story_screen(
                    self.cache.intro_jn.clone(),
                    self.cache.dma.clone(),
                ));
            }
            ScreenTransition::Credits => {
                self.dispatcher.clear();
                self.handler = Box::new(credits_screen(
                    self.cache.intro_jn.clone(),
                    self.cache.dma.clone(),
                ));
            }
            ScreenTransition::OrderingInfo => {
                self.dispatcher.clear();
                self.handler = Box::new(ordering_info_screen(
                    self.cache.intro_jn.clone(),
                    self.cache.dma.clone(),
                ));
            }
            ScreenTransition::Noisemaker => {
                self.dispatcher.clear();
                self.handler = Box::new(noisemaker_screen(
                    self.cache.intro_jn.clone(),
                    self.cache.dma.clone(),
                ));
            }
            ScreenTransition::Editor => {
                self.dispatcher.clear();
                let levels = RuntimeDir::with_root(self.saves.dir_path().join("levels"));
                self.handler = Box::new(EditorScreen::new(
                    JnFile::blank(),
                    self.cache.dma.clone(),
                    levels,
                ));
            }
            ScreenTransition::Quit => {
                self.quitting = true;
            }
            ScreenTransition::PerformSave { slot, name } => {
                // Snapshot the still-active screen into the slot; the handler is
                // intentionally not swapped so play resumes on the next tick.
                if let Err(err) = self.save_to_slot(slot, &name) {
                    eprintln!("openjill-game: save to slot {slot} failed: {err}");
                    self.handler.show_status("SAVE FAILED");
                }
            }
            ScreenTransition::PerformLoad { slot } => {
                // `restore_from_slot` reconstructs the saved screen on success;
                // on failure the current screen is left untouched.
                if let Err(err) = self.restore_from_slot(slot) {
                    eprintln!("openjill-game: restore from slot {slot} failed: {err}");
                    self.handler.show_status("RESTORE FAILED");
                }
            }
            ScreenTransition::RecordHighScore { name, score } => {
                // From the high-score name-entry screen: record the run's score
                // then start a fresh game at the menu.
                let recorded = self.record_high_score(&name, score);
                self.reset_to_start_menu();
                if let Err(err) = recorded {
                    eprintln!("openjill-game: failed to record high score: {err}");
                    self.handler.show_status("HIGH SCORE NOT SAVED");
                }
            }
            // A level that cannot be opened keeps the running game on screen, so
            // the player can still save it.
            ScreenTransition::Map => {
                if let Err(err) = self.enter_map() {
                    eprintln!("openjill-game: failed to load the map: {err}");
                    self.handler.show_status("MAP NOT FOUND");
                }
            }
            ScreenTransition::Level { file, number } => {
                if let Err(err) = self.enter_level(&file, number) {
                    eprintln!("openjill-game: failed to load level {file}: {err}");
                    self.handler.show_status("LEVEL NOT FOUND");
                }
            }
            ScreenTransition::RestartLevel => {
                // Lives are unlimited, as in Java and the game's own help text.
                if !self.restart_level() {
                    eprintln!("openjill-game: no level to restart; back to the start menu");
                    self.reset_to_start_menu();
                }
            }
        }

        // Refresh the (possibly new) handler's save-slot labels: a transition
        // may have built a new screen, and a `PerformSave` changed the names.
        self.push_save_slot_names();
    }

    /// Returns `true` when `score` would make the high-score table (it is
    /// positive and beats at least one existing entry, including empty slots).
    fn score_qualifies(&self, score: i32) -> bool {
        score > 0
            && self
                .saves
                .high_scores()
                .iter()
                .any(|entry| score > entry.score())
    }

    /// Resets the runtime state and cached level/map bytes for a fresh game and
    /// returns to the start menu (built from the runtime config).
    fn reset_to_start_menu(&mut self) {
        self.state = RuntimeState::new();
        self.map_jn_bytes = None;
        self.level_jn_bytes = None;
        self.level_jn_number = None;
        self.level_entry_state = None;
        self.dispatcher.clear();
        self.handler = Box::new(make_start_menu(&self.cache, self.saves.cfg(), self.episode));
    }

    /// Pushes the current CFG save-slot names into the active handler so an
    /// in-screen save / load menu can label its slots.
    fn push_save_slot_names(&mut self) {
        let names: Vec<String> = self
            .saves
            .save_slots()
            .iter()
            .map(|slot| slot.name().to_string())
            .collect();
        self.handler.set_save_slot_names(names);
    }
}

/// Error returned when constructing [`GameOrchestrator`] fails.
#[derive(Debug, Error)]
pub enum OrchestratorError {
    /// Asset loading from the data directory failed.
    #[error("failed to load game assets: {0}")]
    AssetLoad(#[from] AssetError),
    /// Opening the writable runtime store (config seed) failed.
    #[error("failed to open save store: {0}")]
    SaveStore(#[from] SaveStoreError),
}

/// Error returned when saving the current game to a slot fails.
#[derive(Debug, Error)]
pub enum SaveError {
    /// A save-store operation (slot bounds, I/O, config) failed.
    #[error(transparent)]
    Store(#[from] SaveStoreError),
    /// No level has been entered yet, so there is nothing to snapshot.
    #[error("no game in progress to save")]
    NothingToSave,
    /// A saved JN snapshot could not be parsed during a restore.
    #[error("failed to parse saved level: {0}")]
    Parse(#[source] JnReadError),
}

/// Error returned when loading a map or level JN file during a screen transition fails.
#[derive(Debug, Error)]
enum LevelLoadError {
    /// Case-insensitive lookup of the level file failed.
    #[error("failed to resolve level file: {0}")]
    Resolve(#[source] DataDirectoryError),
    /// Reading the resolved level bytes from disk failed.
    #[error("failed to read level file: {0}")]
    Read(#[source] std::io::Error),
    /// Parsing the level bytes into a `JnFile` failed.
    #[error("failed to parse level file: {0}")]
    Parse(#[source] JnReadError),
}

#[cfg(test)]
mod tests {
    use super::{GameOrchestrator, SaveError};
    use crate::asset_cache::AssetCache;
    use crate::saves::SaveStore;
    use crate::screens::high_score_entry::HighScoreEntryScreen;
    use openjill_core::runtime::RuntimeState;
    use openjill_core::{
        ActiveInput, InputCommand, InventoryObject, RenderCommand, ScreenHandler, ScreenTransition,
        SoundEvent, TickResult,
    };
    use openjill_data::DataDirectory;
    use openjill_data::dma::DmaFile;
    use openjill_data::episode;
    use openjill_data::jn::JnFile;
    use openjill_data::sha::ShaFile;
    use openjill_data::vcl::VclFile;

    /// Byte count for a minimal valid SHA header (128 u32 offsets + 128 u16 sizes).
    ///
    /// All zeros: every entry has offset=0 and size=0, so `is_valid()` returns
    /// false for all entries and no tilesets are parsed.
    const SHA_HEADER_BYTES: usize = 128 * 4 + 128 * 2;

    /// Byte count for a minimal valid VCL file.
    ///
    /// 400-byte sound-entry skip + 40 u32 text offsets + 40 u16 text lengths,
    /// all zeros: no text entries are parsed.
    const VCL_MIN_BYTES: usize = 400 + 40 * 4 + 40 * 2;

    /// Byte count for a minimal valid `JnFile` with all-zero background and save data.
    ///
    /// 128×64 background cells (u16 each) + 0-object count (u16) + save data block.
    const JN_MIN_BYTES: usize = 128 * 64 * 2 + 2 + 70;

    /// Creates a minimal valid [`AssetCache`] from synthetic zero-byte buffers.
    ///
    /// Used by orchestrator tests to avoid loading real game files.
    fn synthetic_cache() -> AssetCache {
        let dma = DmaFile::from_bytes(vec![]).expect("empty DMA should parse");
        let sha =
            ShaFile::from_bytes(vec![0u8; SHA_HEADER_BYTES]).expect("zero SHA header should parse");
        let vcl = VclFile::from_bytes(vec![0u8; VCL_MIN_BYTES]).expect("zero VCL should parse");
        let intro_jn = JnFile::from_bytes(vec![0u8; JN_MIN_BYTES]).expect("zero JN should parse");
        AssetCache {
            dma,
            sha,
            vcl,
            intro_jn,
        }
    }

    /// Creates a [`GameOrchestrator`] from a synthetic cache and a custom handler.
    ///
    /// Bypasses `DataDirectory` asset loading so the orchestrator tick/transition
    /// logic can be tested without real game files.
    fn orchestrator_with_handler(handler: Box<dyn ScreenHandler>) -> GameOrchestrator {
        let saves = test_save_store();
        GameOrchestrator {
            cache: synthetic_cache(),
            state: RuntimeState::new(),
            handler,
            // Level files are looked up in the per-test directory.
            data_dir: DataDirectory::new(saves.dir_path()),
            episode: &episode::JILL1,
            map_jn_bytes: None,
            level_jn_bytes: None,
            level_jn_number: None,
            dispatcher: openjill_core::MessageDispatcher::new(),
            last_commands: Vec::new(),
            level_entry_state: None,
            quitting: false,
            sound_events: Vec::new(),
            suppress_input_until_release: false,
            saves,
        }
    }

    /// Builds a [`SaveStore`] rooted at a unique temp directory with no original
    /// config (defaults), so orchestrator tests exercise save/high-score paths
    /// without touching the per-user data directory.
    fn test_save_store() -> SaveStore {
        use crate::saves::RuntimeDir;
        use std::sync::Once;
        use std::time::{SystemTime, UNIX_EPOCH};

        // All per-test runtime dirs live under one base that is wiped once at
        // the start of each test-process run, so temp state never accumulates
        // across runs while parallel tests still get isolated unique subdirs.
        static CLEAN_BASE: Once = Once::new();
        let base = std::env::temp_dir().join("openjill-orch-tests");
        CLEAN_BASE.call_once(|| {
            let _ = std::fs::remove_dir_all(&base);
        });
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = base.join(format!("{}-{nanos}", std::process::id()));
        SaveStore::open_with_runtime(
            RuntimeDir::with_root(root),
            &DataDirectory::new(std::env::temp_dir()),
            &episode::JILL1,
        )
        .expect("open save store with defaults")
    }

    /// Synthetic screen handler that returns a fixed [`ScreenTransition`] on the
    /// first tick and `None` on all subsequent ticks.
    struct OneShotTransitionHandler {
        /// Transition returned on the first tick; consumed via `take`.
        transition: Option<ScreenTransition>,
        /// Render command included in every tick result to distinguish this
        /// handler's output from the swapped-in handler's output.
        marker_command: RenderCommand,
    }

    impl OneShotTransitionHandler {
        /// Creates a handler that fires `transition` on first tick.
        fn new(transition: ScreenTransition) -> Self {
            Self {
                transition: Some(transition),
                marker_command: RenderCommand::Clear { color: 42 },
            }
        }
    }

    impl ScreenHandler for OneShotTransitionHandler {
        /// Returns a marker render command and fires the transition once.
        fn tick(&mut self, _input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
            TickResult {
                commands: vec![self.marker_command.clone()],
                transition: self.transition.take(),
                sound_events: Vec::new(),
            }
        }
    }

    /// Synthetic handler that records, per tick, whether the input it received
    /// was empty.  Used to verify the post-transition input-suppression guard.
    struct InputRecordingHandler {
        /// One `is_empty()` flag appended per tick.
        seen_empty: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
    }

    impl ScreenHandler for InputRecordingHandler {
        fn tick(&mut self, input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
            self.seen_empty.lock().unwrap().push(input.is_empty());
            TickResult::empty()
        }
    }

    /// Synthetic handler that emits a fixed [`SoundEvent`] every tick.
    struct SoundEmittingHandler {
        /// Sound emitted in each tick's `TickResult`.
        event: SoundEvent,
    }

    impl ScreenHandler for SoundEmittingHandler {
        fn tick(&mut self, _input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
            TickResult {
                commands: Vec::new(),
                transition: None,
                sound_events: vec![self.event],
            }
        }
    }

    /// Unit under test: the orchestrator surfaces the active handler's sound
    /// events via `take_sound_events`, which drains the buffer.
    #[test]
    fn tick_surfaces_handler_sound_events_via_take() {
        let handler = Box::new(SoundEmittingHandler {
            event: SoundEvent::PlayerJump,
        });
        let mut orchestrator = orchestrator_with_handler(handler);

        orchestrator.tick(&ActiveInput::new());

        assert_eq!(
            orchestrator.take_sound_events(),
            vec![SoundEvent::PlayerJump],
            "tick must surface the handler's emitted sound events"
        );
        assert!(
            orchestrator.take_sound_events().is_empty(),
            "take_sound_events must drain the buffer"
        );
    }

    /// Unit under test: after the suppression guard is armed, the orchestrator
    /// passes empty input to the handler while a key stays held, and resumes
    /// passing real input only once the key is released. This is what stops a
    /// confirm key held across a menu transition from immediately driving the
    /// new screen.
    #[test]
    fn held_input_is_suppressed_until_release_after_a_menu_transition() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let handler = Box::new(InputRecordingHandler {
            seen_empty: seen.clone(),
        });
        let mut orchestrator = orchestrator_with_handler(handler);
        // Simulate the guard a menu transition would have armed.
        orchestrator.suppress_input_until_release = true;

        let mut held = ActiveInput::new();
        held.insert(InputCommand::ThrowItem);

        // Key still held: the handler must see empty input, guard stays armed.
        orchestrator.tick(&held);
        assert!(
            orchestrator.suppress_input_until_release,
            "guard stays armed while a key is held"
        );

        // Key released: the guard disarms this tick.
        orchestrator.tick(&ActiveInput::new());
        assert!(
            !orchestrator.suppress_input_until_release,
            "guard disarms once all keys are released"
        );

        // Fresh press after release flows through to the handler.
        orchestrator.tick(&held);

        assert_eq!(
            seen.lock().unwrap().as_slice(),
            &[true, true, false],
            "handler sees empty while suppressed and on the release tick, then the real (non-empty) input"
        );
    }

    /// Unit under test: a transition to the start menu arms the input
    /// suppression guard, so a confirm key held from the previous screen
    /// cannot bleed into the new menu.
    #[test]
    fn menu_transition_arms_input_suppression_guard() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);
        assert!(!orchestrator.suppress_input_until_release);

        // A key held when the menu transition fires is what must be guarded.
        let mut held = ActiveInput::new();
        held.insert(InputCommand::ThrowItem);
        orchestrator.tick(&held);

        assert!(
            orchestrator.suppress_input_until_release,
            "transitioning to the start menu with a key held must arm the suppression guard"
        );
    }

    /// Unit under test: a menu transition produced with no keys held does NOT
    /// arm the guard, so a screen that auto-advances on its timer (e.g. the
    /// intro) does not swallow the user's first fresh key press afterward.
    #[test]
    fn menu_transition_with_no_keys_held_does_not_arm_guard() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        orchestrator.tick(&ActiveInput::new());

        assert!(
            !orchestrator.suppress_input_until_release,
            "a transition with empty input has nothing to suppress"
        );
    }

    /// Unit under test: a transition to a gameplay screen does NOT arm the
    /// guard, so a movement key held through a level-change door keeps the
    /// player moving (matching the original).
    #[test]
    fn gameplay_transition_does_not_arm_input_suppression_guard() {
        let handler = Box::new(OneShotTransitionHandler::new(
            ScreenTransition::RestartLevel,
        ));
        let mut orchestrator = orchestrator_with_handler(handler);

        // A movement key is held across the transition; it must still carry.
        let mut held = ActiveInput::new();
        held.insert(InputCommand::MoveRight);
        orchestrator.tick(&held);

        assert!(
            !orchestrator.suppress_input_until_release,
            "a gameplay (RestartLevel) transition must not suppress held movement keys"
        );
    }

    /// Unit under test: `GameOrchestrator::tick` and `apply_transition`.
    ///
    /// Preconditions: a synthetic `OneShotTransitionHandler` that returns
    /// `ScreenTransition::StartMenu` on its first tick is installed in the
    /// orchestrator.
    ///
    /// Invariants asserted: the first tick includes the handler's marker render
    /// command alongside the prepended status bar commands; the second tick contains
    /// only the status bar commands (no marker), confirming that `apply_transition`
    /// replaced the handler with `StartMenuScreen`.
    #[test]
    fn tick_swaps_handler_on_screen_transition() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        let input: ActiveInput = Default::default();

        let first = orchestrator.tick(&input);
        assert!(
            first.contains(&RenderCommand::Clear { color: 42 }),
            "marker command must appear in first tick alongside status bar commands"
        );
        assert!(!orchestrator.is_quitting());

        let second = orchestrator.tick(&input);
        assert!(
            !second.contains(&RenderCommand::Clear { color: 42 }),
            "marker command must not appear after handler swap to StartMenuScreen"
        );
        assert!(
            !second.is_empty(),
            "second tick must include status bar commands even after handler swap"
        );
    }

    /// Unit under test: `GameOrchestrator::tick` with `ScreenTransition::Quit`.
    ///
    /// Preconditions: a synthetic `OneShotTransitionHandler` that returns
    /// `ScreenTransition::Quit` on its first tick is installed.
    ///
    /// Invariants asserted: after the tick processes the quit transition,
    /// `is_quitting()` returns `true`.
    #[test]
    fn tick_sets_quitting_on_quit_transition() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Quit));
        let mut orchestrator = orchestrator_with_handler(handler);

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);
        assert!(orchestrator.is_quitting());
    }

    /// Unit under test: `apply_transition` on `ScreenTransition::Map` uses
    /// preserved bytes from [`GameOrchestrator::map_jn_bytes`] instead of
    /// reaching to disk, mirroring `putCurrentLevelInFileMemory` semantics.
    ///
    /// Preconditions: the orchestrator is seeded with synthetic zero MAP.JN1
    /// bytes in `self.map_jn_bytes`; its `data_dir` points at a temp directory
    /// that does **not** contain `MAP.JN1`.  A `OneShotTransitionHandler`
    /// returns `ScreenTransition::Map` on its first tick.
    ///
    /// Invariants asserted: after the tick, the new handler is the world map
    /// (its `map_jn_bytes` returns the same bytes the orchestrator was seeded
    /// with).  Reaching to disk would fail because the temp dir has no
    /// `MAP.JN1`, so the only way this assertion passes is via the in-memory
    /// path.
    #[test]
    fn map_transition_reuses_preserved_bytes_without_disk_read() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Map));
        let mut orchestrator = orchestrator_with_handler(handler);
        let synthetic_map = vec![0u8; JN_MIN_BYTES];
        orchestrator.map_jn_bytes = Some(synthetic_map.clone());

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        assert_eq!(
            orchestrator.handler.map_jn_bytes(),
            Some(synthetic_map),
            "the world map must be constructed from preserved bytes, not the (empty) disk dir"
        );
    }

    /// Unit under test: `apply_transition` does not overwrite preserved
    /// [`GameOrchestrator::map_jn_bytes`] with `None` when the outgoing
    /// handler does not own a JN file.
    ///
    /// Preconditions: the orchestrator is seeded with synthetic map bytes and
    /// runs a `OneShotTransitionHandler` (returns `None` from `map_jn_bytes`)
    /// that transitions to `Story` (a JN-less screen that, unlike `StartMenu`,
    /// does not reset the run).
    ///
    /// Invariants asserted: `self.map_jn_bytes` is still `Some(synthetic)`
    /// after the transition.
    #[test]
    fn transition_does_not_drop_preserved_bytes_for_jn_less_handlers() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Story));
        let mut orchestrator = orchestrator_with_handler(handler);
        let synthetic_map = vec![0u8; JN_MIN_BYTES];
        orchestrator.map_jn_bytes = Some(synthetic_map.clone());

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        assert_eq!(orchestrator.map_jn_bytes, Some(synthetic_map));
    }

    /// Unit under test: a transition to the start menu abandons the run -
    /// resetting the runtime state (inventory, score) and clearing the cached
    /// level/map bytes - so the next game starts fresh.
    ///
    /// Regression: leaving a level to the main menu kept the inventory, letting
    /// the player re-collect the same pickups on the next run.
    #[test]
    fn start_menu_transition_resets_runtime_state_and_caches() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);
        // A game in progress without a score, so no high-score entry comes up.
        // Stale inventory and cached bytes must go.
        orchestrator.state.inventory.push(InventoryObject::Gem);
        orchestrator.map_jn_bytes = Some(vec![0u8; JN_MIN_BYTES]);
        write_level_file(&orchestrator, "1.JN1");

        orchestrator.tick(&ActiveInput::default());

        assert_eq!(
            orchestrator.state.inventory,
            RuntimeState::new().inventory,
            "inventory must reset to the fresh-game default"
        );
        assert!(
            orchestrator.map_jn_bytes.is_none()
                && orchestrator.level_jn_bytes.is_none()
                && orchestrator.level_jn_number.is_none()
                && orchestrator.level_entry_state.is_none(),
            "all cached level/map state must clear so the next game starts fresh"
        );
    }

    /// Test helper: writes an empty level `file` into the orchestrator's data
    /// directory so a `ScreenTransition::Level` can open it.
    fn write_level_file(orchestrator: &GameOrchestrator, file: &str) {
        std::fs::write(
            orchestrator.saves.dir_path().join(file),
            vec![0u8; JN_MIN_BYTES],
        )
        .expect("level file writes");
    }

    /// Drives the orchestrator past the level message-box countdown so any
    /// pending transition fires.
    fn drive_message_box_countdown(orchestrator: &mut GameOrchestrator) {
        let input: ActiveInput = Default::default();
        for _ in 0..openjill_core::layout::LEVEL_MESSAGE_TICKS {
            orchestrator.tick(&input);
        }
    }

    /// Unit under test: `ScreenTransition::Level` and `ScreenTransition::Map`
    /// when the file is missing.
    ///
    /// Preconditions: a level is running and the state carries a score; the data
    /// directory has neither the next level nor the map.
    ///
    /// Invariants asserted: the running level and the state stay, and the
    /// message bar names the problem.
    #[test]
    fn missing_level_or_map_keeps_the_running_game() {
        for (transition, notice) in [
            (
                ScreenTransition::Level {
                    file: String::from("77.JN1"),
                    number: 77,
                },
                "LEVEL NOT FOUND",
            ),
            (ScreenTransition::Map, "MAP NOT FOUND"),
        ] {
            let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
                file: String::from("1.JN1"),
                number: 1,
            }));
            let mut orchestrator = orchestrator_with_handler(handler);
            write_level_file(&orchestrator, "1.JN1");
            orchestrator.tick(&ActiveInput::default());
            orchestrator.state.score = 50;

            orchestrator.force_transition(transition);
            let commands = orchestrator.tick(&ActiveInput::default());

            assert_eq!(orchestrator.level_jn_number, Some(1));
            assert!(orchestrator.handler.level_jn_bytes().is_some());
            assert_eq!(orchestrator.state.score, 50);
            assert!(commands.iter().any(|command| matches!(
                command,
                RenderCommand::DrawText { text, .. } if text == notice
            )));
        }
    }

    /// Unit under test: [`GameOrchestrator::save_to_slot`] +
    /// [`GameOrchestrator::restore_from_slot`].
    ///
    /// Preconditions: the orchestrator enters a level (so the active handler is
    /// a real `LevelScreen`); the runtime state then carries a health, score,
    /// and inventory.
    ///
    /// Invariants asserted: after saving, clobbering the state, and restoring,
    /// the runtime state (health/score/inventory/level) is recovered from the
    /// saved level snapshot and the active level is reconstructed.
    #[test]
    fn save_then_restore_round_trips_runtime_state() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        write_level_file(&orchestrator, "1.JN1");
        // A cached map snapshot stands in for the SAVEM half.
        orchestrator.map_jn_bytes = Some(vec![0u8; JN_MIN_BYTES]);

        // Enter the level so the active handler is a `LevelScreen`.
        orchestrator.tick(&ActiveInput::default());

        orchestrator.state.health = 4;
        orchestrator.state.score = 1234;
        orchestrator.state.inventory = vec![InventoryObject::Jill, InventoryObject::Gem];
        orchestrator.save_to_slot(0, "HERO").expect("save succeeds");

        // Clobber the live state, then restore it from the slot.
        orchestrator.state.health = 99;
        orchestrator.state.score = 0;
        orchestrator.state.inventory.clear();
        orchestrator.restore_from_slot(0).expect("restore succeeds");

        assert_eq!(orchestrator.state.health, 4);
        assert_eq!(orchestrator.state.score, 1234);
        assert_eq!(
            orchestrator.state.inventory,
            vec![InventoryObject::Jill, InventoryObject::Gem]
        );
        assert_eq!(orchestrator.state.level, 1);
        assert_eq!(orchestrator.level_jn_number, Some(1));
    }

    /// Unit under test: saving and restoring on the world map before any level
    /// was entered.
    ///
    /// Preconditions: the active handler is the world map; no level bytes are
    /// cached; the state carries a score and more than 16 items.
    ///
    /// Invariants asserted: the save succeeds, and restoring it returns to the
    /// map with the score and every item intact.
    #[test]
    fn map_save_restores_to_the_map_with_progress() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Map));
        let mut orchestrator = orchestrator_with_handler(handler);
        orchestrator.map_jn_bytes = Some(vec![0u8; JN_MIN_BYTES]);
        orchestrator.tick(&ActiveInput::default());
        assert!(orchestrator.handler.is_world_map());

        let items = vec![InventoryObject::Gem; 20];
        orchestrator.state.score = 5000;
        orchestrator.state.inventory = items.clone();
        orchestrator.save_to_slot(0, "MAP").expect("save succeeds");

        orchestrator.state = RuntimeState::new();
        orchestrator.restore_from_slot(0).expect("restore succeeds");

        assert!(orchestrator.handler.is_world_map());
        assert_eq!(orchestrator.state.score, 5000);
        assert_eq!(orchestrator.state.inventory, items);
    }

    /// Unit under test: a failed save tells the player.
    ///
    /// Preconditions: a level is active but no map bytes exist, so the save
    /// cannot be built.
    ///
    /// Invariant asserted: the next frame draws the failure notice.
    #[test]
    fn failed_save_is_shown_in_the_message_bar() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        write_level_file(&orchestrator, "1.JN1");
        orchestrator.tick(&ActiveInput::default());

        orchestrator.force_transition(ScreenTransition::PerformSave {
            slot: 0,
            name: String::from("X"),
        });
        let commands = orchestrator.tick(&ActiveInput::default());

        assert!(commands.iter().any(|command| matches!(
            command,
            RenderCommand::DrawText { text, .. } if text == "SAVE FAILED"
        )));
    }

    /// Unit under test: [`GameOrchestrator::restore_from_slot`] is transactional.
    ///
    /// Preconditions: a slot holds a save whose level bytes do not parse as a
    /// JN file; the orchestrator carries some runtime state.
    ///
    /// Invariant asserted: the restore returns [`SaveError::Parse`] and leaves
    /// the runtime state untouched (no partial mutation of `self`).
    #[test]
    fn restore_from_corrupt_slot_leaves_game_intact() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);
        orchestrator.state.health = 7;
        orchestrator.state.score = 555;
        orchestrator
            .saves
            .save_game(1, "BAD", b"not a jn map", b"not a jn level")
            .expect("writing a (garbage) save succeeds");

        let result = orchestrator.restore_from_slot(1);

        assert!(matches!(result, Err(SaveError::Parse(_))));
        assert_eq!(orchestrator.state.health, 7, "state must be untouched");
        assert_eq!(orchestrator.state.score, 555, "state must be untouched");
    }

    /// Unit under test: `MessageDispatcher::send(CheckpointChangeLevel, …)`
    /// triggers a [`LevelScreen`] swap inside the orchestrator after exactly
    /// `LEVEL_MESSAGE_TICKS` further ticks.
    ///
    /// Preconditions: orchestrator runs a `LevelScreen` for `"JN1L01.JN1"`
    /// (level 1); a second synthetic level file `"JN1L02.JN1"` exists.
    ///
    /// Invariants asserted: the active handler reports level number 2 after
    /// the countdown.
    #[test]
    fn dispatcher_change_level_transitions_after_message_ticks() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("JN1L01.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        write_level_file(&orchestrator, "JN1L01.JN1");

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        write_level_file(&orchestrator, "JN1L02.JN1");
        orchestrator.dispatcher_mut().send(
            openjill_core::MessageType::CheckpointChangeLevel,
            openjill_core::MessagePayload::ChangeLevel(openjill_core::ChangeLevelPayload {
                level_file: String::from("JN1L02.JN1"),
                level_number: 2,
            }),
        );

        drive_message_box_countdown(&mut orchestrator);

        assert_eq!(orchestrator.level_jn_number, Some(2));
    }

    /// Unit under test: `MessageDispatcher::send(CheckpointChangeLevelPrevious, …)`
    /// swaps the active `LevelScreen` back to the world map after the level
    /// message-box countdown.
    ///
    /// Preconditions: orchestrator runs a `LevelScreen` for `"JN1L01.JN1"`;
    /// the world-map byte cache is seeded with synthetic MAP.JN1 bytes.
    ///
    /// Invariants asserted: after the countdown, the active handler's
    /// `map_jn_bytes` reports the seeded MAP.JN1 bytes, confirming a swap to
    /// world map.
    #[test]
    fn dispatcher_previous_returns_to_map_screen() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("JN1L01.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        write_level_file(&orchestrator, "JN1L01.JN1");
        let synthetic_map = vec![0u8; JN_MIN_BYTES];
        orchestrator.map_jn_bytes = Some(synthetic_map.clone());

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        orchestrator.dispatcher_mut().send(
            openjill_core::MessageType::CheckpointChangeLevelPrevious,
            openjill_core::MessagePayload::None,
        );

        drive_message_box_countdown(&mut orchestrator);

        assert_eq!(orchestrator.handler.map_jn_bytes(), Some(synthetic_map));
    }

    /// Unit under test: `MessageDispatcher::send(DieRestartLevel, …)` builds
    /// a fresh `LevelScreen` from the in-memory level bytes with the score from
    /// the level entry, leaving the cached `level_jn_number` unchanged.
    ///
    /// Preconditions: orchestrator runs a `LevelScreen` for `"JN1L01.JN1"`;
    /// the level byte cache holds the bytes used to construct it.
    ///
    /// Invariants asserted: after the countdown, the points collected in the
    /// level are gone, the cached level number is unchanged (still `1`), and the active handler's `level_jn_bytes`
    /// matches the cached bytes, confirming a restart-from-memory path.
    #[test]
    fn dispatcher_die_restart_reloads_level_from_memory() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("JN1L01.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        write_level_file(&orchestrator, "JN1L01.JN1");
        orchestrator.state.score = 100;

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);
        let cached_bytes = orchestrator.level_jn_bytes.clone();
        assert!(cached_bytes.is_some());
        orchestrator.state.score = 900;

        orchestrator.dispatcher_mut().send(
            openjill_core::MessageType::DieRestartLevel,
            openjill_core::MessagePayload::None,
        );

        drive_message_box_countdown(&mut orchestrator);

        assert_eq!(orchestrator.level_jn_number, Some(1));
        assert_eq!(orchestrator.state.score, 100);
        assert_eq!(orchestrator.handler.level_jn_bytes(), cached_bytes);
    }

    /// Unit under test: deaths and quitting in `apply_transition`.
    ///
    /// Preconditions: the orchestrator has entered a level and carries a score
    /// that makes the high-score table.
    ///
    /// Invariants asserted: any number of deaths restarts the level; quitting
    /// asks for a name, records the score, and starts a fresh game.
    #[test]
    fn deaths_are_unlimited_and_quitting_records_the_score() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        write_level_file(&orchestrator, "1.JN1");
        orchestrator.state.score = 500;
        orchestrator.tick(&ActiveInput::default());

        for _ in 0..10 {
            orchestrator.force_transition(ScreenTransition::RestartLevel);
            assert!(orchestrator.handler.level_jn_bytes().is_some());
        }
        orchestrator.force_transition(ScreenTransition::StartMenu);

        // The run is not recorded or reset yet - the entry screen is up.
        assert_eq!(
            orchestrator.state.score, 500,
            "score held during name entry"
        );

        // Confirm the (default) name: release to reset the debounce, then press
        // Enter to record the high score and return to a fresh game.
        orchestrator.tick(&ActiveInput::default());
        let mut confirm = ActiveInput::new();
        confirm.insert(InputCommand::Confirm);
        orchestrator.tick(&confirm);

        assert_eq!(
            orchestrator.high_scores()[0].score(),
            500,
            "final score must be recorded in the high-score table"
        );
        assert_eq!(orchestrator.state.score, 0, "runtime state must reset");
        assert!(
            orchestrator.level_jn_number.is_none(),
            "level caches must clear when the run ends"
        );
    }

    /// Unit under test: `enter_level`, `enter_map` and `restart_level`.
    ///
    /// Preconditions: the player reaches level 1 and later the map with items,
    /// gems, and low health; the level file stores Jill and a knife.
    ///
    /// Invariants asserted: a level starts with its stored items plus the
    /// carried gems and full health; the map gives back its own items with the
    /// current gems, not both gem sets; a death on the map restarts the map
    /// and not the level played before.
    #[test]
    fn levels_start_with_their_own_items_and_the_carried_gems() {
        use InventoryObject::{Blade, Gem, Jill, Knife, RedKey};
        let level = |items: &[u16]| {
            let mut jn = JnFile::blank();
            jn.set_save_data(1, 6, items, 0);
            jn.to_bytes()
        };
        let mut orchestrator = orchestrator_with_handler(Box::new(OneShotTransitionHandler::new(
            ScreenTransition::Map,
        )));
        let dir = orchestrator.saves.dir_path().to_path_buf();
        std::fs::write(dir.join("MAP.JN1"), level(&[0])).expect("map writes");
        std::fs::write(dir.join("1.JN1"), level(&[0, 2])).expect("level writes");
        orchestrator.tick(&ActiveInput::default());
        assert_eq!(orchestrator.state.inventory, [Jill]);

        orchestrator.state.inventory = vec![Jill, Blade, Gem];
        orchestrator.state.health = 2;
        orchestrator.force_transition(ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        });
        assert_eq!(orchestrator.state.inventory, [Jill, Knife, Gem]);
        assert_eq!(orchestrator.state.health, 6);

        orchestrator.state.inventory = vec![Jill, RedKey, Gem, Gem];
        orchestrator.state.health = 1;
        orchestrator.force_transition(ScreenTransition::Map);
        assert_eq!(orchestrator.state.inventory, [Jill, Blade, Gem, Gem]);
        assert_eq!(orchestrator.state.health, 6);

        orchestrator.force_transition(ScreenTransition::RestartLevel);
        assert!(orchestrator.handler.is_world_map());
    }

    /// Unit under test: [`GameOrchestrator::save_to_slot`] reports
    /// [`SaveError::NothingToSave`] before any level has been entered.
    ///
    /// Preconditions: a fresh orchestrator on the start menu, with no cached
    /// map or level JN bytes.
    #[test]
    fn save_to_slot_without_a_level_reports_nothing_to_save() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        assert!(matches!(
            orchestrator.save_to_slot(0, "ME"),
            Err(SaveError::NothingToSave)
        ));
    }

    /// Unit under test: [`GameOrchestrator::save_to_slot`] requires an active
    /// game screen producing a live snapshot.
    ///
    /// Preconditions: the active handler is the start menu (no live snapshot),
    /// even though cached map and level bytes are present from prior play.
    ///
    /// Invariant asserted: the save is refused with
    /// [`SaveError::NothingToSave`] rather than persisting stale cached bytes -
    /// the player can only save from inside a level or the world map.
    #[test]
    fn save_to_slot_requires_an_active_game_screen() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);
        orchestrator.map_jn_bytes = Some(vec![1u8; 8]);
        orchestrator.level_jn_bytes = Some(vec![2u8; 8]);

        assert!(matches!(
            orchestrator.save_to_slot(2, "HERO"),
            Err(SaveError::NothingToSave)
        ));
    }

    /// Unit under test: [`GameOrchestrator::record_high_score`] writes through
    /// to the runtime config and surfaces via [`GameOrchestrator::high_scores`].
    #[test]
    fn record_high_score_updates_table() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        orchestrator
            .record_high_score("ACE", 4242)
            .expect("record succeeds");

        assert_eq!(orchestrator.high_scores()[0].name(), "ACE");
        assert_eq!(orchestrator.high_scores()[0].score(), 4242);
    }

    /// Unit under test: `noise_enabled` reflects the runtime NOISE toggle, which
    /// the host uses to mute the audio backend.
    #[test]
    fn noise_enabled_reflects_runtime_state() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        assert!(orchestrator.noise_enabled(), "noise defaults on");
        orchestrator.state.noise_enabled = false;
        assert!(!orchestrator.noise_enabled());
    }

    /// Resolves the episode-1 data directory from `OPENJILL_DATA_DIR` or the
    /// workspace default, returning `None` (so the test self-skips) when absent.
    fn real_data_dir() -> Option<std::path::PathBuf> {
        if let Some(path) = std::env::var_os("OPENJILL_DATA_DIR") {
            return Some(std::path::PathBuf::from(path));
        }
        let default = std::path::Path::new(env!("CARGO_WORKSPACE_DIR")).join("data/original/JILL1");
        default.is_dir().then_some(default)
    }

    /// Parses cached map bytes and returns the type-0 (player) object position.
    fn map_player_pos(bytes: Option<&[u8]>) -> Option<(u16, u16)> {
        let jn = JnFile::from_bytes(bytes?.to_vec()).ok()?;
        jn.objects()
            .iter()
            .find(|object| object.object_type() == 0)
            .map(|object| (object.x(), object.y()))
    }

    /// Unit under test: the world map's player position persists across a level
    /// round-trip (regression for "completing a level respawns Jill at the map
    /// start, stranding her at the first level").
    ///
    /// Preconditions: real episode-1 data (`OPENJILL_DATA_DIR` or the default);
    /// self-skips otherwise.
    ///
    /// Invariant: after walking on the map and round-tripping through a level,
    /// the snapshot the orchestrator caches for the map reflects the moved
    /// position - not the authored `MAP.JN1` start it would reset to if the
    /// original bytes were re-used.
    #[test]
    fn world_map_player_position_persists_across_a_level_round_trip() {
        let Some(dir) = real_data_dir() else {
            eprintln!("skipping map-persistence test; data directory missing");
            return;
        };
        let mut orch = GameOrchestrator::new(DataDirectory::new(dir), &episode::JILL1)
            .expect("orchestrator must boot from real episode-1 data");
        let walk_right = {
            let mut input = ActiveInput::new();
            input.insert(InputCommand::MoveRight);
            input
        };
        let to_level = || ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        };

        // Enter the map, then capture the initial player position via the
        // snapshot taken when leaving for a level.
        orch.force_transition(ScreenTransition::Map);
        orch.tick(&ActiveInput::new());
        orch.force_transition(to_level());
        let start = map_player_pos(orch.map_jn_bytes.as_deref())
            .expect("the cached map snapshot must carry a player object");

        // Return to the map, walk for many ticks, then capture again.
        orch.force_transition(ScreenTransition::Map);
        for _ in 0..40 {
            orch.tick(&walk_right);
        }
        orch.force_transition(to_level());
        let moved = map_player_pos(orch.map_jn_bytes.as_deref())
            .expect("the cached map snapshot must carry a player object");

        assert_ne!(
            moved, start,
            "map player position must persist + reflect movement across a level round-trip"
        );
    }

    /// Unit under test: completing a level via its `!` map-return checkpoint
    /// (a `CheckpointChangeLevel` targeting `MAP_LEVEL`) returns to the map at
    /// the saved position, not the authored start.
    ///
    /// Regression for "finishing a level respawns Jill at the map start": the
    /// map-return checkpoint produces a `ChangeLevel(MAP_LEVEL)` request, which
    /// used to route through the orchestrator's `Level` arm and reload
    /// `MAP.JN1` fresh. It must instead rebuild the map from the cached
    /// snapshot. Gated on real episode-1 data; self-skips otherwise.
    #[test]
    fn level_exit_to_map_preserves_player_position() {
        use openjill_core::{ChangeLevelPayload, MessagePayload, MessageType};
        let Some(dir) = real_data_dir() else {
            eprintln!("skipping level-exit-to-map test; data directory missing");
            return;
        };
        let mut orch = GameOrchestrator::new(DataDirectory::new(dir), &episode::JILL1)
            .expect("orchestrator must boot from real episode-1 data");
        let walk_right = {
            let mut input = ActiveInput::new();
            input.insert(InputCommand::MoveRight);
            input
        };

        // Walk on the map, then enter level 1 (captures the live map snapshot).
        // Jill first rises out of the ground, which takes about 40 ticks.
        orch.force_transition(ScreenTransition::Map);
        orch.tick(&ActiveInput::new());
        for _ in 0..70 {
            orch.tick(&walk_right);
        }
        orch.force_transition(ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        });
        let captured = map_player_pos(orch.map_jn_bytes.as_deref())
            .expect("the cached map snapshot must carry a player object");
        assert_ne!(captured, (96, 40), "player must have moved before entering");

        // Complete the level via the `!` map-return checkpoint, then tick
        // through the message delay so the orchestrator rebuilds the map.
        orch.dispatcher_mut().send(
            MessageType::CheckpointChangeLevel,
            MessagePayload::ChangeLevel(ChangeLevelPayload {
                level_file: String::from("MAP.JN1"),
                level_number: openjill_core::MAP_LEVEL,
            }),
        );
        for _ in 0..120 {
            orch.tick(&ActiveInput::new());
        }

        let on_map = map_player_pos(orch.handler.snapshot_jn_bytes(&orch.state).as_deref())
            .expect("the rebuilt map must carry a player object");
        assert_eq!(
            on_map, captured,
            "returning from a level must restore the saved map position, not reset to the start"
        );
    }

    /// Unit under test: `ScreenTransition::Level` for every level entrance on
    /// the world map.
    ///
    /// Preconditions: real episode-1 data; self-skips otherwise.
    ///
    /// Invariants asserted: the entrance's file opens, and the player stands at
    /// the checkpoint that starts the entrance's level number.
    #[test]
    fn every_map_entrance_opens_its_level_at_the_start() {
        let Some(dir) = real_data_dir() else {
            eprintln!("skipping map-entrance test; data directory missing");
            return;
        };
        let mut orch = orchestrator_with_handler(Box::new(HighScoreEntryScreen::new(
            1,
            Vec::new(),
            Vec::new(),
        )));
        orch.data_dir = DataDirectory::new(dir);
        orch.cache =
            AssetCache::load(&orch.data_dir, &episode::JILL1).expect("original assets load");
        let map = JnFile::from_bytes(orch.read_level_file("MAP.JN1").expect("map reads"))
            .expect("map parses");
        let mut entrances = 0;
        for entrance in map.objects().iter().filter(|obj| obj.object_type() == 12) {
            let text = entrance
                .string_index()
                .and_then(|index| map.strings().get(index))
                .map_or("", |entry| entry.value());
            if text.is_empty() || text.starts_with(['*', '#', '!']) {
                continue;
            }
            let number = entrance.counter();
            orch.enter_level(text, i32::from(number))
                .unwrap_or_else(|err| panic!("level {number} ({text}): {err}"));
            let level = JnFile::from_bytes(orch.level_jn_bytes.clone().expect("level is cached"))
                .expect("level parses");
            let start = level
                .objects()
                .iter()
                .find(|obj| obj.object_type() == 12 && obj.counter() == number)
                .unwrap_or_else(|| panic!("level {number} ({text}) has a start"));
            let player = level.objects().iter().find(|obj| obj.object_type() == 0);
            let player = player.expect("level has a player");
            assert_eq!(
                (player.x(), player.y() + player.height()),
                (start.x(), start.y() + start.height()),
                "level {number} ({text})"
            );
            entrances += 1;
        }
        assert_eq!(entrances, 13);
    }
}
