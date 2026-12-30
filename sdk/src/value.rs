//! Values that stand in the data of mods, or that mods remember.

use std::marker::PhantomData;

use hs_core::id::PlayerId;

use crate::types::{Material, Place};

/// Every type that a value can have.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
pub enum Any {
    Bool(bool),
    Integer(i64),
    Number(f64),
    Text(String),
    Material(Material),
    Color([u8; 3]),
    Bytes(Vec<u8>),
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Integer,
    Number,
    Text,
    Material,
    Color,
    Bytes,
}

/// What a field belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    World,
    Player,
    Voxel,
}

/// What a value is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Subject {
    World,
    Player(PlayerId),
    Voxel(Place),
}

/// A type that a value can have.
///
/// | Type in a file | Type here |
/// |---|---|
/// | `bool` | `bool` |
/// | `integer` | `i64` |
/// | `number` | `f64` |
/// | `text` and `choice` | `String` |
/// | `material` | [`Material`] |
/// | `color` | `[u8; 3]` |
/// | `bytes` | `Vec<u8>` |
pub trait Value: Sized {
    #[doc(hidden)]
    const KIND: Kind;
    #[doc(hidden)]
    fn from_any(any: Any) -> Option<Self>;
    #[doc(hidden)]
    fn into_any(self) -> Any;
}

macro_rules! values {
    ($($kind:ident: $type:ty,)*) => {
        $(impl Value for $type {
            const KIND: Kind = Kind::$kind;

            fn from_any(any: Any) -> Option<Self> {
                match any {
                    Any::$kind(value) => Some(value),
                    _ => None,
                }
            }

            fn into_any(self) -> Any {
                Any::$kind(self)
            }
        })*
    };
}

values! {
    Bool: bool,
    Integer: i64,
    Number: f64,
    Text: String,
    Material: Material,
    Color: [u8; 3],
    Bytes: Vec<u8>,
}

/// Reads what the engine has already checked.
pub(crate) fn checked<T: Value>(any: Any) -> T {
    T::from_any(any).expect("the engine only gives the type that was asked for")
}

/// A property of materials.
#[derive(Debug, Clone, PartialEq)]
pub struct Property<T> {
    /// By the number of the material.
    values: Vec<Option<T>>,
}

impl<T: Value> Property<T> {
    pub(crate) fn new(values: Vec<Option<Any>>) -> Self {
        let values = values.into_iter().map(|value| value.map(checked));
        let values = values.collect();
        Self { values }
    }

    /// `None` if nobody has said anything about this material, and there is no default.
    pub fn of(&self, material: Material) -> Option<&T> {
        self.values[usize::from(material.0)].as_ref()
    }

    /// Every material that has a value.
    pub fn iter(&self) -> impl Iterator<Item = (Material, &T)> {
        let values = (0..).map(Material).zip(&self.values);
        values.filter_map(|(material, value)| Some((material, value.as_ref()?)))
    }
}

macro_rules! remembered {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, PartialEq, Eq)]
        pub struct $name<T> {
            pub(crate) field: u32,
            of: PhantomData<fn() -> T>,
        }

        impl<T> $name<T> {
            pub(crate) fn new(field: u32) -> Self {
                let of = PhantomData;
                Self { field, of }
            }
        }

        impl<T> Clone for $name<T> {
            fn clone(&self) -> Self {
                *self
            }
        }

        impl<T> Copy for $name<T> {}
    };
}

remembered! {
    /// A value that some mod remembers about the world.
    WorldValue
}
remembered! {
    /// A value that some mod remembers about each player.
    PlayerValue
}
remembered! {
    /// A value that some mod remembers about each voxel.
    VoxelValue
}
