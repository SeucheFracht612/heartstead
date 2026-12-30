//! The code of the sandbox mod, with the limits that it has in the real game.

use std::{path::Path, sync::Arc, time::Duration};

use client::{
    reload::Loaded,
    world::{Opened, Start},
};
use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace, MicroPos, SpaceId, VoxelPos},
};
use hs_server::{Caller, Settings, World};
use hs_sim::movement::Target;
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
};

#[test]
fn every_hole_is_blasted_or_refused_but_never_too_much_work() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&folder).unwrap();
    let Loaded {
        content, mut mods, ..
    } = Opened::new(&Start {
        mods: vec![folder],
        ..Start::default()
    })
    .unwrap()
    .loaded;
    let mut world = World::new(Grid::new(Rules {
        max_refined: DEFAULT_MAX_REFINED,
        materials: Arc::new(content.materials()),
    }));
    let at = InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(0, 0, 0).unwrap(),
    };
    let caller = Caller {
        player: PlayerId(1),
        target: Some(Target {
            at: InSpace {
                space: at.space,
                pos: VoxelPos::new(16, 16, 16).unwrap(),
            },
            micro: MicroPos::new(8, 8, 8),
        }),
    };
    let settings = Settings {
        // Only the instructions count here.
        mod_time: Duration::MAX,
        ..Settings::default()
    };
    let stone = content.find("sandbox:stone").unwrap();
    let blast = "sandbox:blast".parse().unwrap();

    let mut refused = 0;
    for step in 1..=24 {
        let radius = step as f32 * 0.5;
        world.grid.insert(at, Chunk::uniform(stone));
        let content = radius.to_le_bytes();
        let result = mods.command(&mut world, &settings, &blast, &caller, &content);
        match result.unwrap() {
            Ok(changes) => assert!(!changes.chunks.is_empty() && refused == 0, "{radius} m"),
            Err(why) => {
                let last = mods.status(&settings).remove(0).last;
                assert_eq!(why, "a hole of this size is impossible", "{last:?}");
                refused += 1;
            }
        }
    }
    assert!((1..24).contains(&refused));
}
