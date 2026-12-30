//! Screen handler implementations for each game screen.

pub mod editor_screen;
pub mod high_score_entry;
pub mod intro_background;
pub mod intro_screens;
pub mod jn_object_layer;
pub mod level_screen;
pub mod start_menu;
pub mod text_box;

/// Appends the printable ASCII characters of `typed` to `name`, up to `max`
/// characters.
///
/// The DOS file formats store names as ASCII; anything else would be lost when
/// the name is written.
fn push_typed(name: &mut String, typed: &[char], max: usize) {
    let room = max.saturating_sub(name.len());
    let printable = |ch: &&char| ch.is_ascii_graphic() || **ch == ' ';
    name.extend(typed.iter().filter(printable).take(room));
}
