//! The client without its window, so that all of it can run in tests.

pub mod camera;
mod client;
pub mod keys;
pub mod options;
pub mod overlay;
pub mod report;
pub mod scene;
pub mod times;
mod ui;

pub use client::{Client, Hold, Input};
