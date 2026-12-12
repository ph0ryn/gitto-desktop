//! gitto desktop: a read-only Git browser built on Rune.
//!
//! The crate is split so the browsing rules can be tested without a window:
//! [`registry`] owns registrations, [`session`] the tabs, navigation and read
//! state, [`load`] the background reads, [`persist`] the saved positions,
//! [`ipc`] the launcher endpoint, [`settings`] appearance and pane widths, and
//! [`app`] the window state that ties them together. [`ui`] only draws.

pub mod app;
pub mod ipc;
pub mod load;
pub mod persist;
pub mod registry;
pub mod session;
pub mod settings;
pub mod ui;
