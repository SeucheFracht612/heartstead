//! The client without its window, so that all of it can run in tests.

pub mod camera;
pub mod check;
mod client;
mod edge;
pub mod game;
pub mod inspector;
pub mod keys;
pub mod options;
pub mod overlay;
pub mod reload;
pub mod report;
pub mod sandbox;
pub mod scene;
pub mod terrain;
#[cfg(test)]
mod testing;
pub mod times;
pub mod tools;
mod ui;

pub use client::{Button, Client, Hold, Input};
