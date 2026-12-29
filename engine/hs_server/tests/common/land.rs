//! Worlds made by a generator that consists of closures.

use std::sync::Arc;

use hs_core::{
    pos::{ChunkPos, VoxelPos},
    rng::Seed,
};
use hs_mod::{
    Content,
    worldgen::{
        Code, Fault, Handlers, PlanKind, Questions, Running, Settings, Solids, Started, Work,
        Worldgen,
    },
};
use hs_world::material::MaterialId;

/// Along each side of a cell of the plan, in chunks.
pub const CELL: i64 = 4;

pub struct Land {
    /// Where the world begins.
    pub begins: [i64; 3],
    /// What a cell of the only plan contains.
    pub plan: Box<dyn Fn([i64; 2]) -> u8 + Send + Sync>,
    /// All voxels of a chunk, or why it cannot be made. Gets the plan of its cell.
    pub chunk: Box<dyn Fn(ChunkPos, u8) -> Result<Vec<MaterialId>, String> + Send + Sync>,
}

/// One that is the same as others for whoever does not call it.
struct Generator(Arc<Land>);

/// All materials of the content can be used.
pub fn worldgen(content: &Arc<Content>, land: Land) -> Worldgen {
    let code: Box<dyn Code> = Box::new(Generator(Arc::new(land)));
    Worldgen::new(content, Seed(0), Settings::default(), [(0, code)]).unwrap()
}

impl Code for Generator {
    fn start(&self, _: Seed, questions: Questions) -> (Questions, Result<Started, String>) {
        let handlers = Handlers {
            plans: vec![PlanKind {
                name: "plan".to_owned(),
                size: (CELL * 32) as u32,
            }],
            terrain: vec!["terrain".to_owned()],
            features: vec![],
            beginning: Some("beginning".to_owned()),
        };
        let copy = Box::new(Self(self.0.clone()));
        (questions, Ok(Started { handlers, copy }))
    }

    fn content(&self) -> &[u8] {
        b""
    }
}

impl Running for Generator {
    fn plan(&mut self, _: usize, cell: [i64; 2], work: Work) -> (Work, Result<Vec<u8>, Fault>) {
        (work, Ok(vec![(self.0.plan)(cell)]))
    }

    fn terrain(&mut self, _: usize, mut work: Work) -> (Work, Result<(), Fault>) {
        let [x, y, z] = work.area().unwrap().low;
        let at = VoxelPos::new(x, y, z).unwrap().chunk();
        let Ok(plan) = work.plan(0, [at.x(), at.z()].map(|n| n.div_euclid(CELL))) else {
            return (work, Err(Fault::Broken("this is never shown".to_owned())));
        };
        let result = (self.0.chunk)(at, plan[0]);
        let result = result.map(|cells| work.write(Solids::Cells(cells)).unwrap());
        (work, result.map_err(Fault::Refused))
    }

    fn features(&mut self, _: usize, _: Work) -> (Work, Result<(), Fault>) {
        unreachable!("it has none")
    }

    fn beginning(&mut self, work: Work) -> (Work, Result<[i64; 3], Fault>) {
        (work, Ok(self.0.begins))
    }
}
