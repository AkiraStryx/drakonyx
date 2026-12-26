//! Extensions in the engine: loading them, their pop-ups, and what they expect a browser to do for them.

use super::*;

impl App {
    /// Makes the engine's extensions match `state.extensions`: after a start and after every change.
    pub(super) fn sync_extensions(&mut self) {}

    /// The button of an extension was clicked: opens its pop-up below (x, y) of the window, in pixels, or tells it.
    pub(super) fn use_extension(&mut self, _id: &str, _x: i32, _y: i32) {}

    /// Closes the pop-up, if there is one.
    pub(super) fn close_popup(&mut self) {}

    pub(super) fn extension_options(&mut self, _id: &str) {}
}
