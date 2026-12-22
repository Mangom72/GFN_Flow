//! GFN Flow core: everything that does not depend on the operating system.
//!
//! The data formats match the Python app exactly (library.json, settings.json, history.json,
//! profiles.ini), so both versions read and write the same files.

pub mod calibration;
pub mod cloud;
pub mod detection;
pub mod discord;
pub mod error;
pub mod history;
pub mod i18n;
pub mod keys;
pub mod library;
pub mod pattern;
pub mod profiles;
pub mod recorder;
pub mod remap;
pub mod runner;
pub mod schedule;
pub mod settings;
pub mod steps;
pub mod vision;
pub mod workflows;

pub use error::{Error, Result};
/// The image types visual workflows use, for the platform crates and the app.
pub use image;
