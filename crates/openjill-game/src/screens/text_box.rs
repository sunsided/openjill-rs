//! Scrolling text box for the texts in the VCL file.
//!
//! Mirrors `InformationBox` from the Java reference.  Hint apples open it in a
//! level, and the start menu shows the instructions in it.  Up and Down scroll;
//! Enter, Escape, or the jump and throw keys close it.
//!
//! REVERSE-ENGINEERED: all constants come from the Java `information_box.json`.

use openjill_core::{ActiveInput, ClipRect, FontSize, InputCommand, RenderCommand};

/// Position and size of the box in framebuffer pixels.
const BOX: ClipRect = ClipRect {
    x: 92,
    y: 32,
    width: 190,
    height: 130,
};
/// Text area inside the box: x, y, width and height.
const TEXT_AREA: (i32, i32, u32, u32) = (8, 16, 174, 106);
/// Background color of the text area.
const TEXT_AREA_COLOR: u8 = 1;
/// SHA tileset with the frame tiles.
const FRAME_TILESET: u8 = 3;
/// X of the right frame edge inside the box.
const RIGHT: i32 = 182;
/// Y of the lower frame edge inside the box.
const BOTTOM: i32 = 122;
/// X of the horizontal frame tiles between the corners.
const BAR_X: [i32; 12] = [8, 24, 40, 56, 72, 88, 104, 120, 136, 152, 168, 176];
/// Offset of the title inside the box; the title font is wider than the text.
const TITLE_OFFSET: (i32, i32) = (-8, 4);
/// Width and height of a small letter.
const LETTER: i32 = 6;
/// Width of a title letter.
const TITLE_LETTER: i32 = 8;
/// Letters per line.
const LINE_LENGTH: usize = 29;
/// Lines visible at once.
const VISIBLE_LINES: usize = 17;
/// Color of a line without a color digit.
const DEFAULT_COLOR: u8 = 7;
/// DOS end-of-file mark that ends most texts.
const END_OF_TEXT: char = '\u{1a}';
/// Commands that close the box.
const CLOSE_KEYS: [InputCommand; 4] = [
    InputCommand::Confirm,
    InputCommand::Pause,
    InputCommand::Jump,
    InputCommand::ThrowItem,
];

/// One line of text and its color.
type Line = (u8, String);

/// An open text box.
pub struct TextBox {
    /// Title, drawn in the big font.
    title: Line,
    /// Lines below the title.
    lines: Vec<Line>,
    /// Index of the first visible line.
    top: usize,
    /// Keys held in the last tick; `None` before the first one, so a key that
    /// was already down when the box opened does not close it.
    held: Option<ActiveInput>,
}

impl TextBox {
    /// Opens a box for a VCL text.
    ///
    /// The first line is the title.  A digit at the start of a line is its
    /// color.
    pub fn new(text: &str) -> Self {
        let text = text.trim_end_matches(|c: char| c.is_whitespace() || c == END_OF_TEXT);
        let mut lines = text.lines().map(parse_line);
        Self {
            title: lines.next().unwrap_or_default(),
            lines: lines.collect(),
            top: 0,
            held: None,
        }
    }

    /// Scrolls the text.  Returns `true` when the player closes the box.
    pub fn update(&mut self, input: &ActiveInput) -> bool {
        if input.contains(&InputCommand::Up) {
            self.top = self.top.saturating_sub(1);
        } else if input.contains(&InputCommand::Duck) {
            self.top = (self.top + 1).min(self.lines.len().saturating_sub(VISIBLE_LINES));
        }
        let held = self.held.replace(input.clone());
        held.is_some_and(|held| {
            CLOSE_KEYS
                .iter()
                .any(|key| input.contains(key) && !held.contains(key))
        })
    }

    /// Draws the box.
    pub fn render(&self) -> Vec<RenderCommand> {
        let (x, y, width, height) = TEXT_AREA;
        let mut commands = vec![RenderCommand::FillRect {
            x: BOX.x + x,
            y: BOX.y + y,
            width,
            height,
            color: TEXT_AREA_COLOR,
        }];
        let mut frame = |tile, x, y| {
            commands.push(RenderCommand::Blit {
                tileset: FRAME_TILESET,
                tile,
                x: BOX.x + x,
                y: BOX.y + y,
                opaque: false,
                clip: Some(BOX),
            });
        };
        for y in (16..=112).step_by(16) {
            frame(0, RIGHT, y);
            frame(0, 0, y);
        }
        for (y, left, bar, right) in [(0, 2, 4, 3), (BOTTOM, 5, 6, 7)] {
            frame(left, 0, y);
            for x in BAR_X {
                frame(bar, x, y);
            }
            frame(right, RIGHT, y);
        }

        // A short text sits in the middle.
        let blank = VISIBLE_LINES.saturating_sub(self.lines.len()) / 2;
        let visible = self.lines.iter().skip(self.top).take(VISIBLE_LINES);
        commands.extend(visible.enumerate().map(|(row, line)| {
            let y = y + (blank + row) as i32 * LETTER;
            draw_line(line, x, y, FontSize::Small, LETTER)
        }));
        let (x, y) = TITLE_OFFSET;
        commands.push(draw_line(&self.title, x, y, FontSize::Big, TITLE_LETTER));
        commands
    }
}

/// Splits the color digit from a line.
fn parse_line(line: &str) -> Line {
    match line.chars().next().and_then(|first| first.to_digit(10)) {
        Some(color) => (color as u8, line[1..].to_string()),
        None => (DEFAULT_COLOR, line.to_string()),
    }
}

/// Draws a line centered to [`LINE_LENGTH`] letters, starting at `(x, y)` inside
/// the box.
fn draw_line(line: &Line, x: i32, y: i32, font: FontSize, letter: i32) -> RenderCommand {
    let indent = LINE_LENGTH.saturating_sub(line.1.chars().count()) / 2;
    RenderCommand::DrawText {
        text: line.1.clone(),
        x: BOX.x + x + indent as i32 * letter,
        y: BOX.y + y,
        color_index: line.0,
        font,
        clip: Some(BOX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns `(color, text)` of every drawn text; the title comes last.
    fn texts(text_box: &TextBox) -> Vec<(u8, String)> {
        text_box
            .render()
            .into_iter()
            .filter_map(|command| match command {
                RenderCommand::DrawText {
                    text, color_index, ..
                } => Some((color_index, text)),
                _ => None,
            })
            .collect()
    }

    /// Unit under test: [`TextBox::new`] and [`TextBox::update`].
    ///
    /// Preconditions: a text of a title and 20 lines, three more than fit.
    ///
    /// Invariants asserted: color digits are not printed; Down scrolls to the
    /// last line and no further; Up scrolls back.
    #[test]
    fn long_text_scrolls_to_its_last_line() {
        let body: String = (0..20).map(|i| format!("3L{i}\r\n")).collect();
        let mut text_box = TextBox::new(&format!("1Title\r\n{body}\u{1a}"));
        let drawn = texts(&text_box);
        assert_eq!(drawn.len(), VISIBLE_LINES + 1);
        assert_eq!(drawn[0], (3, "L0".into()));
        assert_eq!(drawn[VISIBLE_LINES], (1, "Title".into()));

        let down = ActiveInput::from([InputCommand::Duck]);
        for _ in 0..50 {
            assert!(!text_box.update(&down));
        }
        assert_eq!(texts(&text_box)[VISIBLE_LINES - 1], (3, "L19".into()));
        text_box.update(&ActiveInput::from([InputCommand::Up]));
        assert_eq!(texts(&text_box)[0], (3, "L2".into()));
    }

    /// Unit under test: closing in [`TextBox::update`].
    ///
    /// Invariant asserted: a key held since before the box opened does not
    /// close it, a new press does.
    #[test]
    fn only_a_new_key_press_closes_the_box() {
        let mut text_box = TextBox::new("Hint");
        let jump = ActiveInput::from([InputCommand::Jump]);
        assert!(!text_box.update(&jump));
        assert!(!text_box.update(&jump));
        assert!(!text_box.update(&ActiveInput::new()));
        assert!(text_box.update(&jump));
    }
}
