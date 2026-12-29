//! The client without its window, so that all of it can run in tests.

mod blast;
pub mod camera;
mod client;
pub mod game;
pub mod keys;
pub mod options;
pub mod overlay;
pub mod report;
pub mod scene;
pub mod terrain;
pub mod times;
mod ui;

pub use client::{Client, Hold, Input};
