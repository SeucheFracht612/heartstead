//! Making the world. Start with `use heartstead::worldgen::prelude::*`.
//!
//! This code lives in the folder `world` of a mod, next to `code`. It becomes a file of its own,
//! because a world keeps the code that has made it.
//!
//! ```
//! use heartstead::worldgen::prelude::*;
//!
//! struct Hills {
//!     stone: Material,
//!     height: Noise,
//! }
//!
//! heartstead::register_world!(Hills);
//!
//! impl Generator for Hills {
//!     fn start(start: &mut Start<Self>) -> Result<Self> {
//!         start.terrain(Self::ground);
//!         start.begin_at(|_| Ok([0, 0, 0]));
//!         Ok(Self {
//!             stone: start.material("sandbox:stone")?,
//!             height: start.noise("height", 200),
//!         })
//!     }
//! }
//!
//! impl Hills {
//!     fn ground(&self, area: &mut Terrain) -> Result {
//!         let heights = area.columns(|x, z| self.height.at(x, z) * 40.0);
//!         area.fill(|[x, y, z], before| match (y as f32) < *heights.at(x, z) {
//!             true => self.stone,
//!             false => before,
//!         });
//!         Ok(())
//!     }
//! }
//! ```
//!
//! There are three stages:
//!
//! - **Plans** are for everything that is larger than a few chunks, such as rivers and biomes.
//!   They are data about large cells. A plan can read those that were declared before it.
//! - **Terrain** fills a part of the world. It can read plans.
//! - **Features** add things to the finished terrain, such as trees and ores. They can read plans
//!   and look at the terrain around them, but not at other features.
//!
//! The engine calls these functions in any order, on many threads, and for parts of any size.
//! What is at a place must only depend on the seed and on the place. So never remember anything
//! from one call to the next, and never use where an area begins to decide how it looks.
//!
//! If a function returns an error or panics, this part of the world stays missing.
//!
//! The usual functions for sines, powers, and so on are a little different on every computer. Use
//! those in [`math`](crate::math).

mod area;
mod host;
mod noise;
mod plan;
mod start;
#[cfg(not(target_arch = "wasm32"))]
pub mod testing;

pub use area::{Columns, Features, Terrain, Volume};
pub use noise::Noise;
pub use plan::{Cell, Plan};
pub use start::{Generator, Looks, Start};

/// What almost every generator uses.
pub mod prelude {
    pub use super::{Cell, Features, Generator, Noise, Plan, Start, Terrain};
    pub use crate::{Brick, Error, Material, MicroPos, Property, Result, Rng, Seed, math};
}

/// For the macros of this crate only.
#[doc(hidden)]
pub mod internal {
    #[cfg(target_arch = "wasm32")]
    pub use super::host::{Exports, bindings};
}

/// Makes this type the generator of the mod. Has to be there exactly once.
#[macro_export]
macro_rules! register_world {
    ($name:ty) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            ::std::thread_local! {
                static RUNNING: $crate::worldgen::internal::Exports<$name> =
                    const { $crate::worldgen::internal::Exports::new() };
            }

            struct Code;

            impl $crate::worldgen::internal::bindings::Guest for Code {
                fn start(
                    seed: u64,
                ) -> ::std::result::Result<
                    $crate::worldgen::internal::bindings::Handlers,
                    ::std::string::String,
                > {
                    RUNNING.with(|running| running.start(seed))
                }

                fn make_plan(
                    plan: u32,
                    cell: $crate::worldgen::internal::bindings::Cell,
                ) -> ::std::result::Result<::std::vec::Vec<u8>, ::std::string::String> {
                    RUNNING.with(|running| running.plan(plan, cell))
                }

                fn make_terrain(function: u32) -> ::std::result::Result<(), ::std::string::String> {
                    RUNNING.with(|running| running.terrain(function))
                }

                fn make_features(
                    function: u32,
                ) -> ::std::result::Result<(), ::std::string::String> {
                    RUNNING.with(|running| running.features(function))
                }

                fn find_beginning() -> ::std::result::Result<(i64, i64, i64), ::std::string::String>
                {
                    RUNNING.with(|running| running.beginning())
                }
            }

            $crate::worldgen::internal::bindings::export!(
                Code with_types_in $crate::worldgen::internal::bindings
            );
        };
    };
}
