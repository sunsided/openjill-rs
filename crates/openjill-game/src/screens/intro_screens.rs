//! INTRO.JN1-backed static screen handlers.
//!
//! All handlers in this module share the same loaded `JnFile` (INTRO.JN1) and
//! differ only in the parts of the map they show.  Like in the Java reference
//! they fill the whole screen, without the status bar, and wait for a key.

use crate::screens::intro_background::render_intro_background;
use crate::screens::jn_object_layer::render_jn_object_layer;
use openjill_core::runtime::RuntimeState;
use openjill_core::{
    ActiveInput, ClipRect, RenderCommand, ScreenHandler, ScreenTransition, TickResult,
};
use openjill_data::dma::DmaFile;
use openjill_data::jn::JnFile;

/// The whole framebuffer.
const FULL_SCREEN: ClipRect = ClipRect {
    x: 0,
    y: 0,
    width: 320,
    height: 200,
};

/// Map offset of a page in pixels (OpenJill sign convention: a negative value
/// means "scroll right by `|offset|`").
type PageOffset = (i32, i32);

/// A screen of one or more pages from INTRO.JN1.
///
/// Used for the story, credits, ordering-info, and noisemaker screens.  Every
/// key press shows the next page; after the last one it returns to the start
/// menu.
pub struct IntroStaticScreen {
    /// Parsed `INTRO.JN1` data used for background and text rendering.
    intro: JnFile,
    /// Parsed `JILL.DMA` lookup used to resolve map codes to tileset tiles.
    dma: DmaFile,
    /// Offsets of all pages.
    pages: &'static [PageOffset],
    /// Index of the page on screen.
    page: usize,
    /// Whether a key was held in the last tick, so one press turns one page.
    key_was_down: bool,
}

impl IntroStaticScreen {
    /// Creates a screen that shows `pages` one after another.
    pub fn new(intro: JnFile, dma: DmaFile, pages: &'static [PageOffset]) -> Self {
        Self {
            intro,
            dma,
            pages,
            page: 0,
            key_was_down: false,
        }
    }
}

impl ScreenHandler for IntroStaticScreen {
    /// Renders the page; a key press turns it or leads back to the start menu.
    fn tick(&mut self, input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
        let key_down = !input.is_empty();
        if key_down && !self.key_was_down {
            self.page += 1;
        }
        self.key_was_down = key_down;

        // Cover the status bar.
        let mut commands = vec![RenderCommand::Clear { color: 0 }];
        if let Some(&(x, y)) = self.pages.get(self.page) {
            commands.extend(render_intro_background(
                &self.intro,
                &self.dma,
                x,
                y,
                FULL_SCREEN,
            ));
            commands.extend(render_jn_object_layer(&self.intro, x, y, FULL_SCREEN));
        }
        TickResult {
            commands,
            transition: (self.page >= self.pages.len()).then_some(ScreenTransition::StartMenu),
            sound_events: Vec::new(),
        }
    }
}

/// Creates the story screen (`StoryScreenJill1Handler`, cell 36, 2).
pub fn story_screen(intro: JnFile, dma: DmaFile) -> IntroStaticScreen {
    IntroStaticScreen::new(intro, dma, &[(-576, -32)])
}

/// Creates the credits screen (`CreditScreenJill1Handler`, cell 15, 0).
pub fn credits_screen(intro: JnFile, dma: DmaFile) -> IntroStaticScreen {
    IntroStaticScreen::new(intro, dma, &[(-240, 0)])
}

/// Creates the four ordering-info pages (`OrderingInfoScreenJill1Handler`, cells
/// (14, 15), (0, 35), (36, 15) and (20, 35)).
pub fn ordering_info_screen(intro: JnFile, dma: DmaFile) -> IntroStaticScreen {
    IntroStaticScreen::new(
        intro,
        dma,
        &[(-224, -240), (0, -560), (-576, -240), (-320, -560)],
    )
}

/// Creates the noisemaker screen (`NoisemakerScreenJill1Handler`, cell 62, 0).
///
/// Java leaves this screen only on Escape.  Its other keys would make noises,
/// which neither engine does, so any key leaves it here.
pub fn noisemaker_screen(intro: JnFile, dma: DmaFile) -> IntroStaticScreen {
    IntroStaticScreen::new(intro, dma, &[(-992, 0)])
}

#[cfg(test)]
mod tests {
    use super::{credits_screen, ordering_info_screen};
    use openjill_core::runtime::RuntimeState;
    use openjill_core::{ActiveInput, InputCommand, ScreenHandler, ScreenTransition};
    use openjill_data::dma::DmaFile;
    use openjill_data::jn::JnFile;

    /// Minimal `JnFile` byte count: 128×64 background (u16 each) + u16 object
    /// count (0) + 70-byte save-data block.
    const JN_MIN_BYTES: usize = 128 * 64 * 2 + 2 + 70;

    /// Unit under test: `IntroStaticScreen::tick`.
    ///
    /// Invariants asserted: a screen stays without a key; every press, however
    /// long, turns exactly one page; the last page leads to the start menu.
    #[test]
    fn every_key_press_turns_one_page() {
        let jn = || JnFile::from_bytes(vec![0u8; JN_MIN_BYTES]).expect("zero JN should parse");
        let dma = || DmaFile::from_bytes(vec![]).expect("empty DMA should parse");
        let key = ActiveInput::from([InputCommand::Jump]);
        for (mut screen, pages) in [
            (credits_screen(jn(), dma()), 1),
            (ordering_info_screen(jn(), dma()), 4),
        ] {
            let mut tick = |input: &ActiveInput| screen.tick(input, &mut RuntimeState::new());
            for page in 1..=pages {
                for _ in 0..200 {
                    assert_eq!(tick(&ActiveInput::new()).transition, None);
                }
                let expected = (page == pages).then_some(ScreenTransition::StartMenu);
                assert_eq!(tick(&key).transition, expected);
                assert_eq!(tick(&key).transition, expected);
            }
        }
    }
}
