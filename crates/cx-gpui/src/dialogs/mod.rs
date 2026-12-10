//! Modal dialogs. `confirm` and `prompt` live in ui::modal; each other
//! dialog is a module with a `show` entry point.

pub mod cloud;
pub mod conflict;
pub mod connect;
pub mod controls;
pub mod destination;
pub mod diff;
pub mod hostkey;
pub mod multi_rename;
pub mod offer;
pub mod pair;
pub mod send_to;
pub mod settings;
pub mod share;
pub mod sign_in;
pub mod tags;

pub use crate::ui::modal::{confirm, prompt};


