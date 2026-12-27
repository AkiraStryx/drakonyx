#![cfg_attr(not(test), windows_subsystem = "windows")]

mod address;
mod app;
mod autoplay;
mod bookmarks;
mod chromium;
mod crx;
mod detour;
mod dialog;
mod dust;
mod extensions;
mod forget;
mod glyphs;
mod handoff;
mod history;
mod icons;
mod nord;
mod security;
mod setup;
mod shields;
mod signin;
mod store;
mod disguise;
mod limits;
mod sounds;
mod tools;
mod vault;
mod ui;
mod update;
mod vpn;
mod web;
mod webext;

pub use app::{ctrl_down, shift_down, post, Cmd, Ev};

fn main() {
    if let Some(code) = update::run().or_else(setup::run) {
        std::process::exit(code);
    }
    if let Err(e) = app::run() {
        app::alert(&format!("Drakonyx could not start.\n\n{e}\n\nIt needs the Microsoft WebView2 Runtime, which is part of Windows 11."));
    }
}
