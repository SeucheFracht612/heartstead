//! How a mod starts, and which functions of it are called later.

use std::any::type_name;

use crate::{
    host,
    types::{Caller, Change, Material, Result},
    value::{Owner, PlayerValue, Property, Value, VoxelValue, WorldValue},
    world::World,
};

/// The code of a mod. See [`register`](crate::register).
pub trait Mod: Sized + Send + 'static {
    /// Looks up everything that the mod needs, and says what it wants to handle. If this fails,
    /// the mods are not loaded.
    ///
    /// This may be called again at any time, and then has to do the same.
    fn start(start: &mut Start<Self>) -> Result<Self>;
}

type OnChange<M> = Box<dyn Fn(&M, &mut World, &Change) -> Result + Send>;
type OnCommand<M> = Box<dyn Fn(&M, &mut World, &Caller, &[u8]) -> Result + Send>;

/// Given to a mod when it starts.
///
/// Names always say which mod they are from, like `sandbox:gravel`. Those of another mod can only
/// be used if `mod.toml` lists it.
pub struct Start<M> {
    changes: Vec<(String, OnChange<M>)>,
    commands: Vec<(String, OnCommand<M>)>,
}

impl<M: Mod> Start<M> {
    /// Calls this for every voxel that changes, whoever changed it.
    ///
    /// Players and commands are told in the same tick. What handlers change themselves is told in
    /// the next one.
    pub fn on_change<F>(&mut self, handler: F)
    where
        F: Fn(&M, &mut World, &Change) -> Result + Send + 'static,
    {
        self.changes.push((short_name::<F>(), Box::new(handler)));
    }

    /// Calls this when a player sends the command `<mod>:<name>`.
    ///
    /// The content comes from the player, so it can be anything. The text of an error is shown to
    /// the player.
    pub fn on_command<F>(&mut self, name: &str, handler: F)
    where
        F: Fn(&M, &mut World, &Caller, &[u8]) -> Result + Send + 'static,
    {
        self.commands.push((name.to_owned(), Box::new(handler)));
    }

    pub fn material(&self, name: &str) -> Result<Material> {
        Ok(host::material(name)?)
    }

    /// Whether another mod is there. Only useful for one that is `optional`.
    pub fn has(&self, id: &str) -> Result<bool> {
        Ok(host::has(id)?)
    }

    pub fn property<T: Value>(&self, name: &str) -> Result<Property<T>> {
        Ok(Property::new(host::property(name, T::KIND)?))
    }

    /// A field that is declared below `[state.world.<name>]`.
    pub fn world_value<T: Value>(&self, state: &str, field: &str) -> Result<WorldValue<T>> {
        let field = host::field(Owner::World, state, field, T::KIND)?;
        Ok(WorldValue::new(field))
    }

    /// A field that is declared below `[state.player.<name>]`.
    pub fn player_value<T: Value>(&self, state: &str, field: &str) -> Result<PlayerValue<T>> {
        let field = host::field(Owner::Player, state, field, T::KIND)?;
        Ok(PlayerValue::new(field))
    }

    /// A field that is declared below `[state.voxel.<name>]`.
    pub fn voxel_value<T: Value>(&self, state: &str, field: &str) -> Result<VoxelValue<T>> {
        let field = host::field(Owner::Voxel, state, field, T::KIND)?;
        Ok(VoxelValue::new(field))
    }
}

/// A mod that has started.
pub(crate) struct Running<M> {
    code: M,
    handlers: Start<M>,
}

/// The names of its handlers.
pub(crate) struct Names {
    pub changes: Vec<String>,
    pub commands: Vec<String>,
}

impl<M: Mod> Running<M> {
    pub fn start() -> Result<Self> {
        let mut handlers = Start {
            changes: vec![],
            commands: vec![],
        };
        let code = M::start(&mut handlers)?;
        Ok(Self { code, handlers })
    }

    pub fn names(&self) -> Names {
        let changes = self.handlers.changes.iter().map(|(name, _)| name.clone());
        let commands = self.handlers.commands.iter().map(|(name, _)| name.clone());
        Names {
            changes: changes.collect(),
            commands: commands.collect(),
        }
    }

    pub fn change(&self, handler: usize, change: &Change) -> Result {
        let (_, run) = &self.handlers.changes[handler];
        run(&self.code, &mut World(()), change)
    }

    pub fn command(&self, handler: usize, caller: &Caller, content: &[u8]) -> Result {
        let (_, run) = &self.handlers.commands[handler];
        run(&self.code, &mut World(()), caller, content)
    }
}

/// The name of a function without the modules that it is in, such as `Sandbox::fall`.
pub(crate) fn short_name<F>() -> String {
    let name = type_name::<F>();
    let start = name.rmatch_indices("::").nth(1);
    let name = start.map_or(name, |(place, _)| &name[place + 2..]);
    // In another module than the type, it is `<impl a::Sandbox>::fall`.
    let name = name.replace(">::", "::");
    name.replace("{{closure}}", "closure")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Thing;

    impl Thing {
        fn here() {}
    }

    mod elsewhere {
        impl super::Thing {
            pub fn there() {}
        }
    }

    fn name_of<F>(_: F) -> String {
        short_name::<F>()
    }

    #[test]
    fn functions_are_named_after_their_type_wherever_they_are() {
        assert_eq!(name_of(Thing::here), "Thing::here");
        assert_eq!(name_of(Thing::there), "Thing::there");
        let closure = name_of(|| {});
        assert!(closure.ends_with("_are::closure"), "{closure}");
    }
}
