//! Everything that the code of a mod needs. Start with `use heartstead::prelude::*`.
//!
//! ```
//! use heartstead::prelude::*;
//!
//! struct Example {
//!     gravel: Material,
//! }
//!
//! heartstead::register!(Example);
//!
//! impl Mod for Example {
//!     fn start(start: &mut Start<Self>) -> Result<Self> {
//!         start.on_change(Self::fall);
//!         let gravel = start.material("sandbox:gravel")?;
//!         Ok(Self { gravel })
//!     }
//! }
//!
//! impl Example {
//!     fn fall(&self, world: &mut World, change: &Change) -> Result {
//!         let (at, below) = (change.at, change.at.down());
//!         if world.is(at, self.gravel) && world.is(below, Material::AIR) {
//!             world.set(at, Material::AIR)?;
//!             world.set(below, self.gravel)?;
//!         }
//!         Ok(())
//!     }
//! }
//! ```
//!
//! Every call of a handler is a transaction: if it returns an error or panics, everything that it
//! did is taken back. A mod can be stopped at any time, and then starts again before its next
//! call. So whatever has to last belongs into the fields that the mod has declared in its data.
//!
//! There is no clock, no files, and no network. A mod does the same on every computer.

mod host;
mod start;
#[cfg(not(target_arch = "wasm32"))]
pub mod testing;
mod types;
mod value;
mod world;
pub mod worldgen;

pub use hs_core::{
    hash,
    id::PlayerId,
    pos::{Face, MicroPos, SpaceId},
    rng::{Rng, Seed},
};
pub use start::{Mod, Start};
pub use types::{Brick, Caller, Cell, Change, Error, Material, Place, Player, Result, Target};
pub use value::{PlayerValue, Property, Value, VoxelValue, WorldValue};
pub use world::{World, log};

/// Sines, powers, logarithms, and so on. In contrast to those of the standard library, they give
/// the same result on every computer.
///
/// They have the names of C: `sinf` is for `f32`, and `sin` is for `f64`.
pub mod math {
    pub use libm::*;
}

/// What almost every mod uses.
pub mod prelude {
    pub use crate::{
        Brick, Caller, Cell, Change, Error, Face, Material, MicroPos, Mod, Place, Player, PlayerId,
        PlayerValue, Property, Result, Rng, Seed, Start, Target, VoxelValue, World, WorldValue,
        log,
    };
}

/// For the macros of this crate only.
#[doc(hidden)]
pub mod internal {
    #[cfg(target_arch = "wasm32")]
    pub use crate::host::{Exports, bindings};
}

/// Makes this type the code of the mod. Has to be there exactly once.
#[macro_export]
macro_rules! register {
    ($name:ty) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            ::std::thread_local! {
                static RUNNING: $crate::internal::Exports<$name> =
                    const { $crate::internal::Exports::new() };
            }

            struct Code;

            impl $crate::internal::bindings::Guest for Code {
                fn start() -> ::std::result::Result<
                    $crate::internal::bindings::Handlers,
                    ::std::string::String,
                > {
                    RUNNING.with(|running| running.start())
                }

                fn handle_change(
                    handler: u32,
                    change: $crate::internal::bindings::Change,
                ) -> ::std::result::Result<(), ::std::string::String> {
                    RUNNING.with(|running| running.change(handler, change))
                }

                fn handle_command(
                    handler: u32,
                    caller: $crate::internal::bindings::Caller,
                    content: ::std::vec::Vec<u8>,
                ) -> ::std::result::Result<(), ::std::string::String> {
                    RUNNING.with(|running| running.command(handler, caller, &content))
                }
            }

    $crate::internal::bindings::export!(Code with_types_in $crate::internal::bindings);
        };
    };
}
