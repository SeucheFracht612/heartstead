//! Helpers for tests.

use crate::grid::{ChunkChange, Edit, Grid};

/// Makes some edits and keeps them.
pub fn batch<R>(grid: &mut Grid, edits: impl FnOnce(&mut Edit<'_>) -> R) -> (R, Vec<ChunkChange>) {
    let mut edit = grid.edit();
    let result = edits(&mut edit);
    (result, edit.commit())
}
