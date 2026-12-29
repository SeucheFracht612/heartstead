//! The client's own player and their own changes, before the server has confirmed them.
//!
//! The server repeats every step and every command in the same order. So whatever the client
//! expects here is what will happen, unless somebody else interferes.

use std::{collections::VecDeque, mem};

use hs_core::pos::{InSpace, MicroPos, VoxelPos};
use hs_net::message::{Step, ToServer};
use hs_sim::movement::{Input, Mover, Target};
use hs_world::{
    grid::{ChunkChange, Edit, EditError, Grid},
    material::MaterialId,
};

/// How many voxels and microvoxels all guesses that are not confirmed yet can change together.
const MAX_GUESSED: usize = 4096;

/// Something that a command is expected to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Voxel(InSpace<VoxelPos>, MaterialId),
    Micro(InSpace<VoxelPos>, MicroPos, MaterialId),
}

pub struct Prediction {
    /// The last step that the server has confirmed.
    confirmed: u64,
    /// The player after that step.
    known: Mover,
    /// The player after the last step.
    player: Mover,
    last_step: u64,
    /// What the server has not confirmed yet, in the order in which it happened.
    open: VecDeque<Open>,
    /// Where the guesses among them may have changed something.
    guessed: Vec<InSpace<VoxelPos>>,
}

enum Open {
    Step {
        number: u64,
        input: Input,
        /// The last command before this step.
        command: u64,
    },
    Guess {
        command: u64,
        target: Option<Target>,
        changes: Vec<Change>,
    },
}

impl Prediction {
    pub fn new(player: Mover, step: u64) -> Self {
        Self {
            confirmed: step,
            known: player,
            player,
            last_step: step,
            open: VecDeque::new(),
            guessed: vec![],
        }
    }

    /// The player as the server knows them.
    pub fn known(&self) -> &Mover {
        &self.known
    }

    pub fn player(&self) -> &Mover {
        &self.player
    }

    pub fn confirmed(&self) -> u64 {
        self.confirmed
    }

    pub fn last_step(&self) -> u64 {
        self.last_step
    }

    /// How many steps the server has not confirmed yet.
    pub fn unconfirmed(&self) -> usize {
        (self.last_step - self.confirmed) as usize
    }

    /// `grid` is what the player sees, and `command` is the last command before this step.
    pub fn step(&mut self, grid: &Grid, input: Input, command: u64) {
        self.player.step(grid, input);
        self.last_step += 1;
        self.open.push_back(Open::Step {
            number: self.last_step,
            input,
            command,
        });
    }

    /// All steps that the server has not confirmed yet.
    pub fn message(&self) -> ToServer {
        let mut open = (self.open.iter())
            .filter_map(|open| match open {
                Open::Step { input, command, .. } => Some((*input, *command)),
                Open::Guess { .. } => None,
            })
            .peekable();
        let command = open.peek().map_or(0, |(_, command)| *command);
        let mut last = command;
        let steps = open.map(|(input, command)| Step {
            input,
            commands: (command - mem::replace(&mut last, command)) as u32,
        });
        ToServer::Steps {
            first: self.confirmed + 1,
            command,
            steps: steps.collect(),
        }
    }

    /// Remembers what a command is expected to change, and returns whether there is anything new.
    /// If it is too much, it is left out. It shows up with the next call of [`Self::replay`].
    pub fn guess(&mut self, command: u64, target: Option<Target>, changes: &[Change]) -> bool {
        let open = self.open.iter().map(|open| match open {
            Open::Guess { changes, .. } => changes.len(),
            Open::Step { .. } => 0,
        });
        let is_new = !changes.is_empty() && open.sum::<usize>() + changes.len() <= MAX_GUESSED;
        if is_new {
            self.open.push_back(Open::Guess {
                command,
                target,
                changes: changes.to_vec(),
            });
        }
        is_new
    }

    /// This is what the player was like after a step, and all commands up to this one are
    /// answered. Has no effect before the next call of [`Self::replay`].
    pub fn confirm(&mut self, player: Mover, step: u64, answered: Option<u64>) {
        self.known = player;
        self.confirmed = step;
        // The server may have gone on without the client.
        self.last_step = self.last_step.max(step);
        self.open.retain(|open| match open {
            Open::Step { number, .. } => *number > step,
            Open::Guess { command, .. } => answered.is_none_or(|answered| *command > answered),
        });
    }

    /// Repeats everything that is not confirmed yet. Afterwards, `shown` is the same as
    /// `confirmed` with all guesses, and `confirmed` is as it was before.
    ///
    /// Until now, they may only differ where there was a guess, or in `changed`. Returns what is
    /// different in `shown`.
    pub fn replay(
        &mut self,
        confirmed: &mut Grid,
        shown: &mut Grid,
        mut changed: Vec<InSpace<VoxelPos>>,
    ) -> Vec<ChunkChange> {
        changed.append(&mut self.guessed);
        self.player = self.known;
        let mut edit = confirmed.edit();
        for open in &self.open {
            match open {
                Open::Step { input, .. } => self.player.step(edit.grid(), *input),
                Open::Guess {
                    target, changes, ..
                } if target.is_none_or(|target| self.player.reaches(&target)) => {
                    let start = edit.len();
                    if change(&mut edit, changes).is_err() {
                        // The server will not do half of it, either.
                        edit.undo_to(start);
                        continue;
                    }
                    self.guessed.extend(changes.iter().map(Change::voxel));
                }
                Open::Guess { .. } => {}
            }
        }
        // Comparing a refined voxel takes a while, so none may be listed twice.
        self.guessed.sort_unstable();
        self.guessed.dedup();
        changed.extend(&self.guessed);
        changed.sort_unstable();
        changed.dedup();
        let mut show = shown.edit();
        for at in changed {
            // Otherwise, the chunk has just left.
            if let Some(cell) = edit.grid().cell(at) {
                let copied = show.copy(at, cell);
                copied.expect("both have the same chunks, and there is no limit for this one");
            }
        }
        show.commit()
    }
}

impl Change {
    fn voxel(&self) -> InSpace<VoxelPos> {
        match self {
            Self::Voxel(at, _) | Self::Micro(at, ..) => *at,
        }
    }
}

fn change(edit: &mut Edit, changes: &[Change]) -> Result<(), EditError> {
    for change in changes {
        match *change {
            Change::Voxel(at, material) => edit.set(at, material)?,
            Change::Micro(at, micro, material) => edit.set_micro(at, micro, material)?,
        };
    }
    Ok(())
}
