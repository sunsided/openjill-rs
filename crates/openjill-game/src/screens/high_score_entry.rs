//! High-score name-entry screen shown on quitting with a qualifying score.
//!
//! Installed by the orchestrator on quitting when the final score would
//! make the high-score table. The player types a name (via the keyboard
//! text-input channel on [`RuntimeState::text_input`]); confirming emits a
//! [`ScreenTransition::RecordHighScore`] which the orchestrator records before
//! returning to the start menu.

use openjill_core::layout::{CONTROL_AREA_H, CONTROL_AREA_W, CONTROL_AREA_X, CONTROL_AREA_Y};
use openjill_core::{
    ActiveInput, ClipRect, FontSize, InputCommand, RenderCommand, RuntimeState, ScreenHandler,
    ScreenTransition, TickResult,
};
use openjill_data::cfg::CfgHighScore;

use crate::screens::level_screen::SMALL_FONT_CHAR_W;

/// Maximum high-score name length in bytes (the CFG name field is 10 bytes).
const NAME_MAX: usize = 10;

/// Default name recorded when the player confirms an empty entry.
const DEFAULT_NAME: &str = "JILL";

/// Palette index behind the table.
const TABLE_COLOR: u8 = 8;
/// Palette index behind the table while a name is typed.
const ENTRY_COLOR: u8 = 4;
/// EGA color of the title and the typed name.
const TITLE_COLOR: u8 = 4;
/// EGA color of the names in the table.
const NAME_COLOR: u8 = 2;
/// EGA color of the scores in the table.
const SCORE_COLOR: u8 = 6;
/// EGA color of the name being typed.
const TYPED_COLOR: u8 = 7;
/// Palette index of the line below the title.
const LINE_COLOR: u8 = 13;
/// Distance between two rows: small font plus a gap of two pixels.
const ROW_PITCH: i32 = 9;
/// Column behind the last digit of a score.
const SCORE_END_X: i32 = 62;

/// Draws the high-score table in the control area.
///
/// With `entry` (score, name typed so far) the panel turns red and shows the
/// name at the row the score earns.
///
/// REVERSE-ENGINEERED: layout and colors from `high_score_menu.json`.
pub(crate) fn high_score_panel(
    scores: &[CfgHighScore],
    entry: Option<(i32, &str)>,
) -> Vec<RenderCommand> {
    let clip = Some(ClipRect {
        x: CONTROL_AREA_X,
        y: CONTROL_AREA_Y,
        width: CONTROL_AREA_W,
        height: CONTROL_AREA_H,
    });
    let text = |text: String, x: i32, y: i32, color_index: u8| RenderCommand::DrawText {
        text,
        x: CONTROL_AREA_X + x,
        y: CONTROL_AREA_Y + y,
        color_index,
        font: FontSize::Small,
        clip,
    };
    let mut commands = vec![
        RenderCommand::FillRect {
            x: CONTROL_AREA_X,
            y: CONTROL_AREA_Y,
            width: CONTROL_AREA_W,
            height: CONTROL_AREA_H,
            color: if entry.is_some() {
                ENTRY_COLOR
            } else {
                TABLE_COLOR
            },
        },
        text(String::from("HI SCORES"), 5, 2, TITLE_COLOR),
        RenderCommand::FillRect {
            x: CONTROL_AREA_X,
            y: CONTROL_AREA_Y + 10,
            width: CONTROL_AREA_W,
            height: 1,
            color: LINE_COLOR,
        },
    ];
    let own_row = entry.map(|(score, name)| {
        let row = scores
            .iter()
            .position(|other| other.score() < score)
            .unwrap_or(scores.len());
        (row, name)
    });
    let row_y = |row: usize| 15 + row as i32 * ROW_PITCH;
    for (index, other) in scores.iter().enumerate() {
        let y = row_y(index + usize::from(own_row.is_some_and(|(row, _)| index >= row)));
        let score = other.score().to_string();
        commands.push(text(other.name().to_string(), 2, y, NAME_COLOR));
        let x = SCORE_END_X - score.len() as i32 * SMALL_FONT_CHAR_W;
        commands.push(text(score, x, y, SCORE_COLOR));
    }
    if let Some((row, name)) = own_row {
        commands.push(text(format!("{name}_"), 3, row_y(row), TYPED_COLOR));
    }
    commands
}

/// Prompts the player to type their name for a qualifying end-of-run score.
pub struct HighScoreEntryScreen {
    /// Final score being recorded.
    score: i32,
    /// Table the score enters.
    scores: Vec<CfgHighScore>,
    /// Last frame of the run, drawn behind the table.
    backdrop: Vec<RenderCommand>,
    /// Name typed so far.
    name: String,
    /// Whether a confirm / backspace / cancel key was held last tick, so one
    /// key press performs exactly one action.
    nav_was_active: bool,
}

impl HighScoreEntryScreen {
    /// Creates the entry screen for a `score` that enters the table `scores`,
    /// drawn over the `backdrop`.
    pub fn new(score: i32, scores: Vec<CfgHighScore>, backdrop: Vec<RenderCommand>) -> Self {
        Self {
            score,
            scores,
            backdrop,
            name: String::new(),
            // Treat keys as active so any key still held from the death frame
            // must be released before it confirms an empty name.
            nav_was_active: true,
        }
    }

    /// Draws the table with the typed name over the last frame of the run.
    fn render(&self) -> Vec<RenderCommand> {
        let mut commands = self.backdrop.clone();
        commands.extend(high_score_panel(
            &self.scores,
            Some((self.score, &self.name)),
        ));
        commands
    }
}

impl ScreenHandler for HighScoreEntryScreen {
    fn tick(&mut self, input: &ActiveInput, state: &mut RuntimeState) -> TickResult {
        super::push_typed(&mut self.name, &state.text_input, NAME_MAX);

        // Only Enter: Space and Shift map to Jump but are needed for typing.
        let confirm = input.contains(&InputCommand::Confirm);
        let backspace = input.contains(&InputCommand::PrevInventory);
        let cancel = input.contains(&InputCommand::Pause);
        let active = confirm || backspace || cancel;

        let mut transition = None;
        if active && !self.nav_was_active {
            if confirm || cancel {
                // Confirm or Escape both finish; an empty name falls back to a
                // default so the score is always recorded once it qualified.
                let name = if self.name.trim().is_empty() {
                    DEFAULT_NAME.to_string()
                } else {
                    self.name.clone()
                };
                transition = Some(ScreenTransition::RecordHighScore {
                    name,
                    score: self.score,
                });
            } else if backspace {
                self.name.pop();
            }
        }
        self.nav_was_active = active;

        TickResult {
            commands: self.render(),
            transition,
            sound_events: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::HighScoreEntryScreen;
    use openjill_core::{ActiveInput, InputCommand, RuntimeState, ScreenHandler, ScreenTransition};

    /// Unit under test: typing a name then confirming emits
    /// [`ScreenTransition::RecordHighScore`] with the typed name and score.
    #[test]
    fn typed_name_then_confirm_records_high_score() {
        let mut screen = HighScoreEntryScreen::new(4242, Vec::new(), Vec::new());
        let mut state = RuntimeState::new();

        // Release any held key (reset debounce), then type "ACE".
        screen.tick(&ActiveInput::new(), &mut state);
        state.text_input = vec!['A', 'C', 'E'];
        screen.tick(&ActiveInput::new(), &mut state);
        state.text_input.clear();

        let mut confirm = ActiveInput::new();
        confirm.insert(InputCommand::Confirm);
        let result = screen.tick(&confirm, &mut state);
        match result.transition {
            Some(ScreenTransition::RecordHighScore { name, score }) => {
                assert_eq!(name, "ACE");
                assert_eq!(score, 4242);
            }
            other => panic!("expected RecordHighScore, got {other:?}"),
        }
    }

    /// Unit under test: Shift and Space (both mapped to Jump) while typing.
    ///
    /// Invariant asserted: neither one ends the entry.
    #[test]
    fn shift_and_space_do_not_confirm() {
        let mut screen = HighScoreEntryScreen::new(10, Vec::new(), Vec::new());
        let mut state = RuntimeState::new();
        screen.tick(&ActiveInput::new(), &mut state); // reset debounce

        state.text_input = vec!['A', ' '];
        let result = screen.tick(&ActiveInput::from([InputCommand::Jump]), &mut state);
        assert_eq!(result.transition, None);
        assert_eq!(screen.name, "A ");
    }

    /// Unit under test: an entry of only non-ASCII characters (which the CFG
    /// strips on persist) is treated as empty and records the default name.
    #[test]
    fn non_ascii_only_entry_records_default_name() {
        let mut screen = HighScoreEntryScreen::new(50, Vec::new(), Vec::new());
        let mut state = RuntimeState::new();

        screen.tick(&ActiveInput::new(), &mut state); // reset debounce
        state.text_input = vec!['é', '€']; // non-ASCII: filtered out
        screen.tick(&ActiveInput::new(), &mut state);
        state.text_input.clear();

        let mut confirm = ActiveInput::new();
        confirm.insert(InputCommand::Confirm);
        match screen.tick(&confirm, &mut state).transition {
            Some(ScreenTransition::RecordHighScore { name, .. }) => assert_eq!(name, "JILL"),
            other => panic!("expected default-name RecordHighScore, got {other:?}"),
        }
    }

    /// Unit under test: confirming with no typed name records the default name.
    #[test]
    fn empty_name_confirm_records_default_name() {
        let mut screen = HighScoreEntryScreen::new(100, Vec::new(), Vec::new());
        let mut state = RuntimeState::new();

        screen.tick(&ActiveInput::new(), &mut state); // reset debounce
        let mut confirm = ActiveInput::new();
        confirm.insert(InputCommand::Confirm);
        let result = screen.tick(&confirm, &mut state);
        match result.transition {
            Some(ScreenTransition::RecordHighScore { name, score }) => {
                assert_eq!(name, "JILL");
                assert_eq!(score, 100);
            }
            other => panic!("expected RecordHighScore, got {other:?}"),
        }
    }

    /// Unit under test: `high_score_panel`.
    ///
    /// Preconditions: a table with the scores 1000 and 20, and a new score of
    /// 300.
    ///
    /// Invariants asserted: scores end in the same column, and the typed name
    /// takes the row between the two entries.
    #[test]
    fn typed_name_opens_a_row_in_the_table() {
        let mut cfg = openjill_data::cfg::CfgFile::empty("JN1");
        cfg.add_high_score("ACE", 1000);
        cfg.add_high_score("LOW", 20);
        let texts = |entry| -> Vec<(String, i32, i32)> {
            super::high_score_panel(cfg.high_scores(), entry)
                .into_iter()
                .filter_map(|command| match command {
                    openjill_core::RenderCommand::DrawText { text, x, y, .. } => {
                        Some((text, x - 8, y - 16))
                    }
                    _ => None,
                })
                .collect()
        };
        let table = texts(None);
        assert!(table.contains(&("1000".into(), 38, 15)));
        assert!(table.contains(&("20".into(), 50, 24)));
        let entry = texts(Some((300, "JI")));
        assert!(entry.contains(&("ACE".into(), 2, 15)));
        assert!(entry.contains(&("JI_".into(), 3, 24)));
        assert!(entry.contains(&("LOW".into(), 2, 33)));
    }
}
