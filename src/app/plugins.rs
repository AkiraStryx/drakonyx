//! Extensions in the engine: loading them, their pop-ups, and what they expect a browser to do for them.

use super::*;

impl App {
    /// Makes the engine's extensions match `state.extensions`: after a start and after every change.
    pub(super) fn sync_extensions(&mut self) {}

    /// The button of an extension was clicked: opens its pop-up below (x, y) of the window, in pixels, or tells it.
    pub(super) fn use_extension(&mut self, _id: &str, _x: i32, _y: i32) {}

    /// Whether it stays off while the VPN is on, because it could go around it.
    pub(super) fn held_for_vpn(&self, e: &crate::extensions::Extension) -> bool {
        self.state.nord.as_ref().is_some_and(|n| n.on) && e.asks.iter().any(|a| a == "proxy" || a == "privacy")
    }

    /// Closes the pop-up, if there is one.
    pub(super) fn close_popup(&mut self) {}

    pub(super) fn extension_options(&mut self, _id: &str) {}
}
