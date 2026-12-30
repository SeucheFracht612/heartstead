//! The world of the sandbox mod, as players see it.

use std::path::Path;

use client::{
    scene::SITES,
    world::{Opened, Start},
};
use hs_core::{
    pos::{LocalPos, MicroPos, VoxelPos},
    rng::Seed,
};
use hs_mod::worldgen::Worldgen;
use hs_world::{chunk::Solid, material::MaterialId};

fn worldgen(seed: u64) -> Worldgen {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    let start = Start {
        mods: vec![mods],
        seed: Some(Seed(seed)),
        ..Start::default()
    };
    Opened::new(&start).unwrap().loaded.worldgen
}

fn voxel(x: i64, y: i64, z: i64) -> VoxelPos {
    VoxelPos::new(x, y, z).unwrap()
}

#[test]
fn every_site_is_in_the_open_but_close_to_something() {
    xtask::build_mods(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods")).unwrap();
    for seed in 0..5 {
        let worldgen = worldgen(seed);
        for (name, [x, y, z]) in SITES {
            let site = voxel(x, y, z);
            let is_free = |up: i64| {
                let pos = site.offset(0, up, 0)?;
                let chunk = worldgen.chunk(pos.chunk()).unwrap();
                let solid = chunk.cell(pos.local()).solid;
                Some(matches!(solid, Solid::Whole(MaterialId::AIR)))
            };
            for up in 0..2 {
                assert_eq!(is_free(up), Some(true), "{name} with seed {seed}");
            }
            let near = (-90..=60).step_by(2).filter_map(is_free);
            assert!(near.into_iter().any(|free| !free), "{name}, seed {seed}");
        }
    }
}

/// How high the ground is in each of the 16 by 16 columns of a voxel, in microvoxels.
fn tops(worldgen: &Worldgen, x: i64, z: i64) -> Vec<i64> {
    let mut tops = vec![i64::MIN; 256];
    for y in [-32, 0, 32] {
        let chunk = worldgen.chunk(voxel(x, y, z).chunk()).unwrap();
        for up in 0..32 {
            let at = voxel(x, y + up, z);
            let solid = chunk.cell(at.local()).solid;
            for (index, top) in tops.iter_mut().enumerate() {
                let [i, k] = [index % 16, index / 16].map(|n| n as u8);
                let filled = (0..16_u8).rev().find(|j| match solid {
                    Solid::Whole(material) => material != MaterialId::AIR,
                    Solid::Refined { brick, .. } => {
                        brick.get(MicroPos::new(i, *j, k).unwrap()) != MaterialId::AIR
                    }
                });
                if let Some(j) = filled {
                    *top = at.y() * 16 + i64::from(j) + 1;
                }
            }
        }
    }
    tops
}

/// So that nobody is stopped by a step that they cannot see a reason for.
#[test]
fn rough_ground_goes_on_from_one_voxel_to_the_next() {
    xtask::build_mods(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods")).unwrap();
    let worldgen = worldgen(0);
    let mut checked = 0;
    for x in (0..400).step_by(32) {
        for z in (0..320).step_by(32) {
            let refined: Vec<_> = [-32, 0, 32]
                .into_iter()
                .flat_map(|y| {
                    let chunk = worldgen.chunk(voxel(x, y, z).chunk()).unwrap();
                    chunk.refined().map(|(at, _)| at).collect::<Vec<_>>()
                })
                .collect();
            let is_rough = |i: u8, k: u8| {
                let mut all = refined.iter();
                all.any(|at: &LocalPos| (at.x(), at.z()) == (i, k))
            };
            if checked >= 20 || !(is_rough(16, 16) && is_rough(17, 16)) {
                continue;
            }
            checked += 1;
            let [here, next] = [16, 17].map(|i| tops(&worldgen, x + i, z + 16));
            for k in 0..16 {
                let step = here[k * 16 + 15] - next[k * 16];
                // Small stones, and a slope that is never steeper than a wall of one voxel.
                assert!(step.abs() <= 4, "{x}, {z}: {step} microvoxels");
            }
            let (low, high) = (here.iter().min().unwrap(), here.iter().max().unwrap());
            assert!(high - low <= 24 && high > low, "{x}, {z}: {here:?}");
        }
    }
    assert!(checked >= 5, "{checked}");
}
