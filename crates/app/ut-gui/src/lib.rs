//! `ut-gui`: Zohara Terminal's own window, an `eframe`/`egui` front end
//! over the same `ut_tui::App` the text front end uses. Panes, tabs, the
//! shell and the check before risky commands live there; here are the
//! drawing, the keyboard and mouse, and the pages at the side.
//!
//! - [`window`]: the window itself and what happens in it each frame
//! - [`paint`]: cells to shapes and text
//! - [`pages`]: history, workflows, other computers, packages, settings…
//! - [`frame`]: Zohara's round window buttons, moving and resizing
//! - [`look`], [`widgets`], [`lang`]: colours and fonts, the pieces pages
//!   are made of, and the words in three languages
//!
//! The window can be driven and photographed on a machine without a
//! screen: see `scripts/screenshots.sh`.

pub mod desktop;
pub mod export;
pub mod frame;
pub mod lang;
pub mod look;
pub mod pages;
pub mod paint;
pub mod settings;
pub mod widgets;
pub mod window;

/// The package's version (`1.2.0-<build time>`), set by the package build; Cargo's own number in a build made by hand.
pub const VERSION: &str = match option_env!("ZOHARA_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
