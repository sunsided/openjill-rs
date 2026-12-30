#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openjill_audio::AudioBackend;
use openjill_core::{InputCommand, Palette};
use openjill_data::DataDirectory;
use openjill_data::episode::Episode;
use openjill_render::{Presenter, PresenterError, SurfaceError};
use thiserror::Error;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

pub mod asset_cache;
pub mod entities;
pub mod orchestrator;
pub mod saves;
pub mod screens;
pub mod status_bar;

use orchestrator::{GameOrchestrator, OrchestratorError};

/// Default keyboard mapping from physical keys to logical input commands.
///
/// Matches the original DOS Jill of the Jungle bindings and the
/// `keysControlText` entries in `control_area.json`: SHIFT jumps, ALT
/// throws the held inventory item. ENTER confirms menus and typed names. SPACE is kept as a secondary jump key
/// for Java-port parity (`SimpleGameKeyHandler` maps `VK_SHIFT` to jump),
/// and CTRL is kept as a secondary throw-item key for menu confirmation
/// in [`crate::screens::start_menu::StartMenuScreen`].
static INPUT_COMMAND_KEY_MAP: &[(KeyCode, InputCommand)] = &[
    (KeyCode::ArrowLeft, InputCommand::MoveLeft),
    (KeyCode::ArrowRight, InputCommand::MoveRight),
    (KeyCode::ArrowUp, InputCommand::Up),
    (KeyCode::Enter, InputCommand::Confirm),
    (KeyCode::NumpadEnter, InputCommand::Confirm),
    (KeyCode::Space, InputCommand::Jump),
    (KeyCode::ShiftLeft, InputCommand::Jump),
    (KeyCode::ShiftRight, InputCommand::Jump),
    (KeyCode::AltLeft, InputCommand::ThrowItem),
    (KeyCode::AltRight, InputCommand::ThrowItem),
    (KeyCode::ArrowDown, InputCommand::Duck),
    (KeyCode::ControlLeft, InputCommand::ThrowItem),
    (KeyCode::ControlRight, InputCommand::ThrowItem),
    (KeyCode::Tab, InputCommand::NextInventory),
    (KeyCode::Backspace, InputCommand::PrevInventory),
    (KeyCode::Escape, InputCommand::Pause),
    (KeyCode::KeyQ, InputCommand::Quit),
    (KeyCode::KeyN, InputCommand::ToggleNoise),
    (KeyCode::KeyT, InputCommand::ToggleTurtle),
    (KeyCode::KeyS, InputCommand::Save),
    (KeyCode::KeyR, InputCommand::Restore),
    (KeyCode::KeyG, InputCommand::ToggleGodMode),
    (KeyCode::KeyP, InputCommand::TogglePause),
    (KeyCode::F1, InputCommand::Help),
];

/// Runs the game event loop for the configured data directory and episode.
pub fn run(data_dir: PathBuf, episode: &'static Episode) -> Result<(), GameError> {
    // Load the game first so missing data is reported before a window opens.
    let mut app = GameApp::new(data_dir, episode)?;
    let event_loop = EventLoop::new()?;
    event_loop.run_app(&mut app)?;
    app.error.take().map_or(Ok(()), Err)
}

/// Game tick interval in milliseconds, matching the Java `open_jill.properties`
/// value of 55 ms.
const TICK_INTERVAL: Duration = Duration::from_millis(55);

/// Event-loop application state that owns the game window and presenter.
pub struct GameApp {
    /// Data directory selected by the CLI.
    data_dir: PathBuf,
    /// Active episode descriptor resolved by the CLI.
    episode: &'static Episode,
    /// Active native window when initialization succeeds.
    window: Option<Arc<Window>>,
    /// Rendering presenter initialized from the native window.
    presenter: Option<Presenter>,
    /// Active palette used to expand indexed frame data during presentation.
    palette: Palette,
    /// Deferred startup/runtime error propagated after event-loop shutdown.
    error: Option<GameError>,
    /// Physical keys currently held down; source of truth for active commands.
    ///
    /// Tracking physical keys (rather than commands directly) keeps multi-key
    /// bindings correct when one of several keys mapped to the same command is
    /// released while another remains held.
    pressed_keys: BTreeSet<KeyCode>,
    /// Keys pressed since the last tick, so a tap shorter than one tick still
    /// reaches the game.  Cleared after each tick.
    tapped_keys: BTreeSet<KeyCode>,
    /// Printable characters typed since the last tick, captured from keyboard
    /// text events and forwarded to the orchestrator for text entry (save /
    /// high-score names).  Cleared after each tick.
    typed_text: Vec<char>,
    /// Game orchestrator that owns the active screen handler.
    orchestrator: GameOrchestrator,
    /// Audio backend that plays the original VCL sounds for the orchestrator's
    /// emitted [`openjill_core::SoundEvent`]s; a no-op internally when no audio
    /// device is present.
    audio: AudioBackend,
    /// Time the next game tick is due.
    next_tick: Instant,
}

impl GameApp {
    /// Creates a new game app shell before the event loop enters `resumed`.
    ///
    /// Fails when a required asset file is missing or damaged, or when the
    /// save directory cannot be used.
    pub fn new(data_dir: PathBuf, episode: &'static Episode) -> Result<Self, GameError> {
        let orchestrator = GameOrchestrator::new(DataDirectory::new(data_dir.clone()), episode)?;
        // Opens the default output device (a silent no-op if none is available).
        let audio = AudioBackend::new(&orchestrator.cache().vcl);
        Ok(Self {
            data_dir,
            episode,
            window: None,
            presenter: None,
            palette: Palette::jill_vga(),
            error: None,
            pressed_keys: BTreeSet::new(),
            tapped_keys: BTreeSet::new(),
            typed_text: Vec::new(),
            orchestrator,
            audio,
            next_tick: Instant::now(),
        })
    }

    /// Returns when the tick after one that was due at `due` and ran at `now`
    /// is due.
    ///
    /// Counting from `due` keeps the average rate exact although ticks run a
    /// little late.  After a pause longer than one tick (window dragged, system
    /// suspended) the clock restarts from `now` instead of racing to catch up.
    fn tick_after(due: Instant, now: Instant) -> Instant {
        let next = due + TICK_INTERVAL;
        if next > now {
            next
        } else {
            now + TICK_INTERVAL
        }
    }

    /// Runs one game tick with the keys held or tapped since the last one.
    fn tick(&mut self) {
        let keys = &self.pressed_keys | &self.tapped_keys;
        self.tapped_keys.clear();
        self.orchestrator.set_text_input(&self.typed_text);
        self.typed_text.clear();
        self.orchestrator.tick(&Self::active_commands(&keys));
        // Apply the NOISE toggle, then play this tick's sound cues.
        self.audio.set_muted(!self.orchestrator.noise_enabled());
        for event in self.orchestrator.take_sound_events() {
            self.audio.play(event);
        }
    }

    /// Presents the most recent tick's frame.
    fn draw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(presenter) = self.presenter.as_mut() else {
            return;
        };
        match presenter.execute_and_present(
            self.orchestrator.last_commands(),
            &self.orchestrator.cache().sha,
            &self.palette,
        ) {
            Ok(()) => {}
            // The next tick draws again.
            Err(PresenterError::SurfaceError(SurfaceError::Lost | SurfaceError::Outdated)) => {
                presenter.reconfigure();
            }
            Err(PresenterError::SurfaceError(SurfaceError::Timeout | SurfaceError::Occluded)) => {}
            Err(error) => {
                self.error = Some(GameError::Presenter(error));
                event_loop.exit();
            }
        }
    }

    /// Translates one physical key code into its mapped logical command.
    ///
    /// Returns `None` when no default binding exists for the key.
    fn map_key_to_input_command(key_code: KeyCode) -> Option<InputCommand> {
        INPUT_COMMAND_KEY_MAP
            .iter()
            .find_map(|(mapped_key, command)| (*mapped_key == key_code).then_some(*command))
    }

    /// Returns `true` for keys that are tracked in the pressed-keys set despite
    /// having no standalone command binding, because they form a modifier chord.
    ///
    /// `P` and `E`, the second keys of the `Ctrl+P` intro-play and `Ctrl+E`
    /// level-editor title-screen cheats ([`active_commands`](Self::active_commands)
    /// emits [`InputCommand::PlayIntro`] / [`InputCommand::EnterEditor`] only when
    /// `Ctrl` is also held).
    const fn is_chord_key(key_code: KeyCode) -> bool {
        matches!(key_code, KeyCode::KeyP | KeyCode::KeyE)
    }

    /// Applies one key press or release to the pressed-keys set.
    ///
    /// Unmapped keys are silently ignored and leave the set unchanged, except for
    /// chord-component keys ([`is_chord_key`](Self::is_chord_key)), which are
    /// tracked so modifier chords can be detected.
    fn update_pressed_keys(
        pressed_keys: &mut BTreeSet<KeyCode>,
        key_code: KeyCode,
        state: ElementState,
    ) {
        if Self::map_key_to_input_command(key_code).is_none() && !Self::is_chord_key(key_code) {
            return;
        }
        match state {
            ElementState::Pressed => {
                pressed_keys.insert(key_code);
            }
            ElementState::Released => {
                pressed_keys.remove(&key_code);
            }
        }
    }

    /// Derives the set of logical commands currently active from held keys.
    ///
    /// Multiple held keys mapped to the same command collapse to a single entry,
    /// and a command remains active as long as at least one bound key is held.
    /// Modifier chords are resolved here: `Ctrl+P` adds
    /// [`InputCommand::PlayIntro`] (the start-menu intro-play cheat).
    fn active_commands(pressed_keys: &BTreeSet<KeyCode>) -> BTreeSet<InputCommand> {
        let mut commands: BTreeSet<InputCommand> = pressed_keys
            .iter()
            .filter_map(|key| Self::map_key_to_input_command(*key))
            .collect();

        let ctrl_held = pressed_keys.contains(&KeyCode::ControlLeft)
            || pressed_keys.contains(&KeyCode::ControlRight);
        if ctrl_held && pressed_keys.contains(&KeyCode::KeyP) {
            commands.insert(InputCommand::PlayIntro);
        }
        if ctrl_held && pressed_keys.contains(&KeyCode::KeyE) {
            commands.insert(InputCommand::EnterEditor);
        }

        commands
    }

    /// Dispatches debug-only level-transition hotkeys (debug builds only).
    ///
    /// Wired so a developer can exercise the level-transition pipeline
    /// without gameplay (epic 6) having attached real checkpoint objects to
    /// the world map yet. Single-fire on key down: edge-triggered by the
    /// caller via `event.state == Pressed && !event.repeat`.
    ///
    /// | Key | Action |
    /// |-----|--------|
    /// | `F9` | Force-transition into level 1 of the active episode |
    /// | `F10` | Send `CheckpointChangeLevelPrevious` (return to map) |
    /// | `F11` | Send `DieRestartLevel` |
    ///
    /// Level files are named `<level_number>.<jn_ext>` on disk where
    /// `jn_ext` is the active episode's JN extension (for example
    /// `1.JN1`, `2.JN1`, ..., `50.JN1` in episode 1). Function keys are used
    /// because letters are also typed into names and drive the level editor.
    #[cfg(debug_assertions)]
    fn handle_debug_hotkey(&mut self, key_code: KeyCode) {
        let orch = &mut self.orchestrator;
        match key_code {
            KeyCode::F9 => {
                let level_file = self.episode.level_jn(1);
                orch.force_transition(openjill_core::ScreenTransition::Level {
                    file: level_file.clone(),
                    number: 1,
                });
                eprintln!("openjill-game: debug: force-transition -> LevelScreen {level_file}");
            }
            KeyCode::F10 => {
                orch.dispatcher_mut().send(
                    openjill_core::MessageType::CheckpointChangeLevelPrevious,
                    openjill_core::MessagePayload::None,
                );
                eprintln!("openjill-game: debug: dispatched CheckpointChangeLevelPrevious");
            }
            KeyCode::F11 => {
                orch.dispatcher_mut().send(
                    openjill_core::MessageType::DieRestartLevel,
                    openjill_core::MessagePayload::None,
                );
                eprintln!("openjill-game: debug: dispatched DieRestartLevel");
            }
            _ => {}
        }
    }
}

impl ApplicationHandler for GameApp {
    /// Initializes the native window and renderer when the app resumes.
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let data_label = self
            .data_dir
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("data");
        let title = format!("OpenJill - {data_label}");
        let attributes = WindowAttributes::default().with_title(title);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                self.error = Some(GameError::WindowCreation(error));
                event_loop.exit();
                return;
            }
        };
        let mut presenter = match pollster::block_on(Presenter::new(window.clone())) {
            Ok(presenter) => presenter,
            Err(error) => {
                self.error = Some(GameError::Presenter(error));
                event_loop.exit();
                return;
            }
        };
        let size = window.inner_size();
        presenter.resize(size.width, size.height);
        self.window = Some(window);
        self.presenter = Some(presenter);
    }

    /// Handles window events required for the initial render/input integration.
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self
            .window
            .as_ref()
            .map(|window| window.id())
            .is_some_and(|active_id| active_id != window_id)
        {
            return;
        }

        match event {
            WindowEvent::Resized(size) => {
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.resize(size.width, size.height);
                }
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => self.draw(event_loop),
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                // Accumulate printable typed characters for text entry; winit
                // surfaces them in `event.text` (e.g. "a", "A", " ").  Repeats
                // are included so holding a key keeps typing.
                if event.state == ElementState::Pressed
                    && let Some(text) = event.text.as_ref()
                {
                    self.typed_text
                        .extend(text.chars().filter(|ch| !ch.is_control()));
                }
                if let PhysicalKey::Code(key_code) = event.physical_key {
                    Self::update_pressed_keys(&mut self.pressed_keys, key_code, event.state);
                    if event.state == ElementState::Pressed {
                        self.tapped_keys.insert(key_code);
                    }
                    #[cfg(debug_assertions)]
                    if event.state == ElementState::Pressed && !event.repeat {
                        self.handle_debug_hotkey(key_code);
                    }
                }
            }
            WindowEvent::Focused(false) => {
                // Release events are not delivered when focus is lost (e.g. alt-tab),
                // so clear held keys to avoid sticky inputs after focus returns.
                self.pressed_keys.clear();
                self.tapped_keys.clear();
            }
            _ => {}
        }
    }

    /// Runs a game tick when one is due (every 55 ms, about 18 Hz), requests a
    /// redraw for it, then sleeps until the next tick or window event.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_tick {
            self.next_tick = Self::tick_after(self.next_tick, now);
            self.tick();
            if self.orchestrator.is_quitting() {
                event_loop.exit();
                return;
            }
            if let Some(window) = self.window.as_ref() {
                window.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_tick));
    }
}

/// Errors returned while running the game event loop.
#[derive(Debug, Error)]
pub enum GameError {
    /// The game data or the save directory could not be loaded.
    #[error("failed to start the game: {0}")]
    Startup(#[from] OrchestratorError),
    /// Winit event-loop setup failed.
    #[error("failed to create or run window event loop: {0}")]
    EventLoop(#[from] winit::error::EventLoopError),
    /// Native window creation failed during `resumed`.
    #[error("failed to create native game window: {0}")]
    WindowCreation(#[source] winit::error::OsError),
    /// Renderer setup or frame presentation failed.
    #[error(transparent)]
    Presenter(#[from] PresenterError),
}

#[cfg(test)]
mod tests {
    use super::{GameApp, TICK_INTERVAL};
    use openjill_core::InputCommand;
    use std::collections::BTreeSet;
    use std::time::{Duration, Instant};
    use winit::event::ElementState;
    use winit::keyboard::KeyCode;

    /// Unit under test: `GameApp::map_key_to_input_command`.
    ///
    /// Preconditions: representative keys from the default control mapping are provided,
    /// including keys that intentionally share the same command (jump and throw item).
    ///
    /// Invariants asserted: each mapped key resolves to the expected `InputCommand`, and
    /// shared bindings map to the same command consistently.
    #[test]
    fn map_key_to_input_command_resolves_default_bindings() {
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ArrowLeft),
            Some(InputCommand::MoveLeft)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ArrowRight),
            Some(InputCommand::MoveRight)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ArrowUp),
            Some(InputCommand::Up)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Space),
            Some(InputCommand::Jump)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ShiftLeft),
            Some(InputCommand::Jump)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::AltLeft),
            Some(InputCommand::ThrowItem)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ArrowDown),
            Some(InputCommand::Duck)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ControlLeft),
            Some(InputCommand::ThrowItem)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Tab),
            Some(InputCommand::NextInventory)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Backspace),
            Some(InputCommand::PrevInventory)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Escape),
            Some(InputCommand::Pause)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::KeyQ),
            Some(InputCommand::Quit)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Enter),
            Some(InputCommand::Confirm)
        );
    }

    /// Unit under test: `GameApp::tick_after`.
    ///
    /// Preconditions: the loop wakes on a 60 Hz grid, so ticks run up to one
    /// frame late; then it stalls for a second.
    ///
    /// Invariants asserted: 100 ticks take 100 intervals rather than drifting
    /// to every fourth frame, and the stall is not made up with a burst.
    #[test]
    fn ticks_keep_the_average_rate_and_skip_long_pauses() {
        let frame = Duration::from_micros(16_667);
        let start = Instant::now();
        let (mut now, mut due, mut ticks) = (start, start, 0);
        while now < start + 100 * TICK_INTERVAL {
            if now >= due {
                due = GameApp::tick_after(due, now);
                ticks += 1;
            }
            now += frame;
        }
        assert!((99..=101).contains(&ticks), "{ticks} ticks");

        let late = due + Duration::from_secs(1);
        assert_eq!(GameApp::tick_after(due, late), late + TICK_INTERVAL);
    }

    /// Unit under test: `GameApp::map_key_to_input_command`.
    ///
    /// Preconditions: an unmapped key code is provided.
    ///
    /// Invariants asserted: unmapped keys are ignored and return `None`.
    #[test]
    fn map_key_to_input_command_ignores_unmapped_keys() {
        assert_eq!(GameApp::map_key_to_input_command(KeyCode::KeyZ), None);
    }

    /// Unit under test: `GameApp::update_pressed_keys` and `GameApp::active_commands`.
    ///
    /// Preconditions: an empty pressed-keys set receives mapped and unmapped key events,
    /// with both pressed and released states.
    ///
    /// Invariants asserted: mapped presses are tracked, mapped releases are removed,
    /// the derived active-command set reflects held keys, and unmapped keys leave both
    /// the pressed-key set and the derived command set unchanged.
    #[test]
    fn update_pressed_keys_tracks_press_release_and_ignores_unmapped_keys() {
        let mut pressed = BTreeSet::new();
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ArrowLeft, ElementState::Pressed);
        GameApp::update_pressed_keys(&mut pressed, KeyCode::Space, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::MoveLeft, InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::ArrowLeft, ElementState::Released);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::KeyZ, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );
    }

    /// Unit under test: `GameApp::active_commands` resolves the `Ctrl+P` chord.
    ///
    /// Preconditions: the chord-component key `P` (tracked despite no standalone
    /// binding) is held with and without a `Ctrl` key.
    ///
    /// Invariants asserted: `P` alone produces no command; with `Ctrl` held the
    /// set gains [`InputCommand::PlayIntro`] (alongside the `ThrowItem` that
    /// `Ctrl` itself maps to), and `P` is tracked / released in the set.
    #[test]
    fn active_commands_resolves_ctrl_p_intro_chord() {
        let mut pressed = BTreeSet::new();

        // P alone pauses; no chord.
        GameApp::update_pressed_keys(&mut pressed, KeyCode::KeyP, ElementState::Pressed);
        assert!(pressed.contains(&KeyCode::KeyP));
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::TogglePause])
        );

        // Ctrl+P: PlayIntro appears alongside Ctrl's ThrowItem.
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ControlLeft, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([
                InputCommand::ThrowItem,
                InputCommand::PlayIntro,
                InputCommand::TogglePause
            ])
        );

        // Releasing P drops the chord (Ctrl's ThrowItem remains).
        GameApp::update_pressed_keys(&mut pressed, KeyCode::KeyP, ElementState::Released);
        assert!(!pressed.contains(&KeyCode::KeyP));
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::ThrowItem])
        );
    }

    /// Unit under test: `GameApp::active_commands` resolves the `Ctrl+E` chord.
    ///
    /// Preconditions: the chord-component key `E` is held with and without
    /// `Ctrl`.
    ///
    /// Invariants asserted: `E` alone produces no command; with `Ctrl` held the
    /// set gains [`InputCommand::EnterEditor`] alongside Ctrl's `ThrowItem`.
    #[test]
    fn active_commands_resolves_ctrl_e_editor_chord() {
        let mut pressed = BTreeSet::new();

        GameApp::update_pressed_keys(&mut pressed, KeyCode::KeyE, ElementState::Pressed);
        assert!(pressed.contains(&KeyCode::KeyE));
        assert_eq!(GameApp::active_commands(&pressed), BTreeSet::new());

        GameApp::update_pressed_keys(&mut pressed, KeyCode::ControlRight, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::ThrowItem, InputCommand::EnterEditor])
        );
    }

    /// Unit under test: `GameApp::active_commands`.
    ///
    /// Preconditions: multiple physical keys mapped to the same logical command are held,
    /// then released one at a time.
    ///
    /// Invariants asserted: a command stays active while any of its bound keys is held,
    /// and clears only after the last bound key is released.
    #[test]
    fn active_commands_persist_until_last_bound_key_released() {
        let mut pressed = BTreeSet::new();
        GameApp::update_pressed_keys(&mut pressed, KeyCode::Space, ElementState::Pressed);
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ShiftLeft, ElementState::Pressed);
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ShiftRight, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::Space, ElementState::Released);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::ShiftLeft, ElementState::Released);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::ShiftRight, ElementState::Released);
        assert!(GameApp::active_commands(&pressed).is_empty());
    }

    /// Unit under test: focus-loss handling clears the pressed-keys set.
    ///
    /// Preconditions: keys are held when focus is lost; release events for them never arrive.
    ///
    /// Invariants asserted: clearing `pressed_keys` (as the focus-loss handler does)
    /// drops all derived active commands so inputs do not stick across alt-tab.
    #[test]
    fn clearing_pressed_keys_drops_all_active_commands() {
        let mut pressed = BTreeSet::new();
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ArrowLeft, ElementState::Pressed);
        GameApp::update_pressed_keys(&mut pressed, KeyCode::Space, ElementState::Pressed);
        assert!(!GameApp::active_commands(&pressed).is_empty());

        pressed.clear();
        assert!(GameApp::active_commands(&pressed).is_empty());
    }
}
