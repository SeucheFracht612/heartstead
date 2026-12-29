//! How a generator starts, and which functions of it are called later.

use std::sync::{Arc, Mutex};

use hs_core::rng::Seed;
use serde::{Serialize, de::DeserializeOwned};

use super::{
    area::{Features, Terrain},
    host,
    noise::Noise,
    plan::{Cell, Known, Plan},
};
use crate::{
    start::short_name,
    types::{Material, Result},
    value::{Property, Value},
};

/// Code that makes the world, or a part of it. See [`register_world`](crate::register_world).
pub trait Generator: Sized + Send + 'static {
    /// Looks up everything that it needs, and says which functions make what. If this fails, the
    /// mods are not loaded.
    ///
    /// This is called for every thread, and has to do the same each time.
    fn start(start: &mut Start<Self>) -> Result<Self>;
}

type OnPlan<G> = Box<dyn Fn(&G, &Cell) -> Result<Vec<u8>> + Send>;
type OnTerrain<G> = Box<dyn Fn(&G, &mut Terrain) -> Result + Send>;
type OnFeatures<G> = Box<dyn Fn(&G, &mut Features) -> Result + Send>;
type OnBeginning<G> = Box<dyn Fn(&G) -> Result<[i64; 3]> + Send>;

/// Given to a generator when it starts. Only then can it ask about the mods.
///
/// Names of materials and properties always say which mod they are from, like `sandbox:gravel`.
/// Those of another mod can only be used if `mod.toml` lists it.
pub struct Start<G> {
    seed: Seed,
    plans: Vec<(String, u32, OnPlan<G>)>,
    terrain: Vec<(String, OnTerrain<G>)>,
    features: Vec<(String, u32, OnFeatures<G>)>,
    beginning: Option<(String, OnBeginning<G>)>,
}

/// Says more about a function that makes features.
pub struct Looks<'s>(&'s mut u32);

impl Looks<'_> {
    /// How many metres around the area it looks, at most 32. Without this, it only sees the area
    /// itself.
    ///
    /// This is also how far away something can stand that reaches into the area.
    pub fn looks(self, metres: u32) {
        *self.0 = metres;
    }
}

impl<G: Generator> Start<G> {
    /// Declares data about large cells of `size` metres along each side, from 32 to about a
    /// million. The engine calls this function for each cell that something else reads.
    ///
    /// What it returns can have up to 1 MiB for each cell.
    pub fn plan<T, F>(&mut self, size: u32, make: F) -> Plan<T>
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
        F: Fn(&G, &Cell) -> Result<T> + Send + 'static,
    {
        let index = u32::try_from(self.plans.len()).expect("nobody has that many functions");
        let run = move |code: &G, cell: &Cell| {
            let plan = make(code, cell)?;
            Ok(postcard::to_stdvec(&plan)?)
        };
        self.plans.push((short_name::<F>(), size, Box::new(run)));
        Plan {
            index,
            size: size.into(),
            known: Arc::new(Mutex::new(Known::default())),
        }
    }

    /// Calls this for every part of the world. If there are several, each of them changes what
    /// those before it have made. That includes those of mods that load earlier.
    pub fn terrain<F>(&mut self, make: F)
    where
        F: Fn(&G, &mut Terrain) -> Result + Send + 'static,
    {
        self.terrain.push((short_name::<F>(), Box::new(make)));
    }

    /// Calls this for every part of the world when the terrain of all mods is finished.
    pub fn features<F>(&mut self, make: F) -> Looks<'_>
    where
        F: Fn(&G, &mut Features) -> Result + Send + 'static,
    {
        self.features.push((short_name::<F>(), 0, Box::new(make)));
        let (_, looks, _) = self.features.last_mut().expect("it was just added");
        Looks(looks)
    }

    /// Says where the world begins, as `[x, y, z]`. The game looks for the ground up and down from
    /// there. If several mods say something, the last one is right.
    pub fn begin_at<F>(&mut self, find: F)
    where
        F: Fn(&G) -> Result<[i64; 3]> + Send + 'static,
    {
        self.beginning = Some((short_name::<F>(), Box::new(find)));
    }

    /// A seed of its own for each purpose, and different in every world and mod.
    pub fn seed(&self, purpose: &str) -> Seed {
        self.seed.derive(purpose)
    }

    /// Noise with hills that are about `period` metres apart. Each purpose has its own.
    #[track_caller]
    pub fn noise(&self, purpose: &str, period: u32) -> Noise {
        Noise::new(self.seed(purpose), period)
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
}

/// A generator that has started.
pub(super) struct Running<G> {
    code: G,
    start: Start<G>,
}

/// What it has declared. The numbers are the sizes of plans, and how far features look.
pub(super) struct Names {
    pub plans: Vec<(String, u32)>,
    pub terrain: Vec<String>,
    pub features: Vec<(String, u32)>,
    pub beginning: Option<String>,
}

impl<G: Generator> Running<G> {
    pub fn start(seed: Seed) -> Result<Self> {
        let mut start = Start {
            seed,
            plans: vec![],
            terrain: vec![],
            features: vec![],
            beginning: None,
        };
        let code = G::start(&mut start)?;
        Ok(Self { code, start })
    }

    pub fn names(&self) -> Names {
        let start = &self.start;
        let plans = (start.plans.iter()).map(|(name, size, _)| (name.clone(), *size));
        let features = (start.features.iter()).map(|(name, looks, _)| (name.clone(), *looks));
        Names {
            plans: plans.collect(),
            terrain: start.terrain.iter().map(|(name, _)| name.clone()).collect(),
            features: features.collect(),
            beginning: start.beginning.as_ref().map(|(name, _)| name.clone()),
        }
    }

    pub fn plan(&self, plan: usize, [x, z]: [i64; 2]) -> Result<Vec<u8>> {
        let (_, size, make) = &self.start.plans[plan];
        let size = i64::from(*size);
        make(&self.code, &Cell { x, z, size })
    }

    pub fn terrain(&self, function: usize) -> Result {
        let (_, make) = &self.start.terrain[function];
        make(&self.code, &mut Terrain::new(host::area()))
    }

    pub fn features(&self, function: usize) -> Result {
        let (_, looks, make) = &self.start.features[function];
        let mut area = Features::new(host::area(), (*looks).into(), self.start.seed);
        make(&self.code, &mut area)?;
        area.finish();
        Ok(())
    }

    pub fn beginning(&self) -> Result<[i64; 3]> {
        let (_, find) = (self.start.beginning.as_ref()).expect("the engine knows that it is there");
        find(&self.code)
    }
}
