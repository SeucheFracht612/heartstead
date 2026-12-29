//! Measures voxel storage and fails if any kind of edit is slow.
//!
//! Run with `cargo bench -p hs_world`. Takes a few seconds. Results are recorded in
//! `docs/project_status.md`.

use std::{hint::black_box, process::ExitCode, time::Instant};

use hs_core::{
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_world::{
    chunk::{Brick, Chunk, Fluid},
    grid::{DEFAULT_MAX_REFINED, Edit, Grid, Rules},
    material::MaterialId,
    raycast::Ray,
};

const VOXELS: usize = LocalPos::COUNT;
const EDIT_LIMIT_NS: f64 = 500.0;

fn here<T>(pos: T) -> InSpace<T> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos,
    }
}

fn origin() -> InSpace<ChunkPos> {
    here(ChunkPos::new(0, 0, 0).unwrap())
}

fn voxel(index: usize) -> InSpace<VoxelPos> {
    here(origin().pos.voxel(LocalPos::from_index(index).unwrap()))
}

fn micro(index: usize) -> MicroPos {
    MicroPos::from_index(index).unwrap()
}

fn material(number: usize) -> MaterialId {
    MaterialId(number as u16)
}

fn grid_of(chunk: Chunk) -> Grid {
    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    grid.insert(origin(), chunk);
    grid
}

/// Makes some edits and keeps them.
fn batch<R>(grid: &mut Grid, edits: impl FnOnce(&mut Edit<'_>) -> R) {
    let mut edit = grid.edit();
    edits(&mut edit);
    edit.commit();
}

/// Goes through some steps, and keeps the edits after every thousandth.
fn batches(grid: &mut Grid, steps: usize, mut make: impl FnMut(&mut Edit<'_>, usize)) {
    let mut edit = grid.edit();
    for step in 0..steps {
        if step % 1000 == 999 {
            edit.commit();
            edit = grid.edit();
        }
        make(&mut edit, step);
    }
    edit.commit();
}

/// Nanoseconds per operation: the median of nine runs, each on a fresh setup.
fn time<S>(operations: usize, mut setup: impl FnMut() -> S, mut run: impl FnMut(&mut S)) -> f64 {
    let mut runs: Vec<f64> = (0..9)
        .map(|_| {
            let mut state = setup();
            let start = Instant::now();
            run(&mut state);
            start.elapsed().as_nanos() as f64 / operations as f64
        })
        .collect();
    runs.sort_by(f64::total_cmp);
    runs[4]
}

struct Report {
    too_slow: usize,
}

impl Report {
    fn edit(&mut self, name: &str, ns: f64) {
        let slow = ns > EDIT_LIMIT_NS;
        self.too_slow += usize::from(slow);
        println!(
            "  {name:<58} {ns:>8.1} ns{}",
            if slow { "  TOO SLOW" } else { "" }
        );
    }
}

/// A chunk with exactly this many materials, randomly mixed.
fn mixed(materials: usize) -> Chunk {
    let mut rng = Rng::new(Seed(1));
    let solids: Vec<_> = (0..VOXELS)
        .map(|index| match index < materials {
            true => material(index),
            false => material(rng.below(materials as u32) as usize),
        })
        .collect();
    Chunk::from_solids(&solids)
}

/// This many refined voxels of two materials each, all different.
fn carved(refined: usize) -> Grid {
    let mut grid = grid_of(Chunk::uniform(material(1)));
    batch(&mut grid, |edit| {
        for index in 0..refined {
            for cell in [index % 4096, (index * 7 + 1) % 4096] {
                edit.set_micro(voxel(index * 8), micro(cell), material(2))
                    .unwrap();
            }
        }
    });
    grid
}

fn edits(report: &mut Report) {
    println!("Average edit, in batches of 1,000:");
    for materials in [2, 16, 17, 256, 257, 4096, VOXELS] {
        let mut rng = Rng::new(Seed(2));
        let edits: Vec<_> = (0..100_000)
            .map(|_| {
                let place = voxel(rng.below(VOXELS as u32) as usize);
                (place, material(rng.below(materials as u32) as usize))
            })
            .collect();
        let ns = time(
            edits.len(),
            || grid_of(mixed(materials)),
            |grid| {
                batches(grid, edits.len(), |edit, step| {
                    let (at, material) = &edits[step];
                    edit.set(*at, *material).unwrap();
                });
            },
        );
        report.edit(&format!("random voxels, {materials} materials"), ns);
    }

    for full in [2, 4, 16, 256] {
        let solids: Vec<_> = (0..VOXELS)
            .map(|index| material(if index < full { index } else { 0 }))
            .collect();
        let ns = time(
            20_000,
            || grid_of(Chunk::from_solids(&solids)),
            |grid| {
                batches(grid, 20_000, |edit, step| {
                    let at = voxel(1 + step % (full - 1));
                    edit.set(at, material(1000 + step)).unwrap();
                });
            },
        );
        report.edit(
            &format!("palette full with {full}, each edit a new material"),
            ns,
        );
    }

    let ns = time(
        VOXELS,
        || grid_of(Chunk::uniform(material(0))),
        |grid| {
            batches(grid, VOXELS, |edit, index| {
                edit.set(voxel(index), material(index)).unwrap();
            });
        },
    );
    report.edit("filling air with 32,768 different materials", ns);

    let ns = time(
        10_000,
        || grid_of(Chunk::uniform(material(0))),
        |grid| {
            for step in 0..10_000 {
                batch(grid, |edit| {
                    edit.set(voxel(5), material(step % 2 + 1)).unwrap()
                });
            }
        },
    );
    report.edit("one voxel per batch", ns);

    let mut rng = Rng::new(Seed(6));
    let places: Vec<_> = (0..100_000)
        .map(|_| {
            (
                voxel(rng.below(VOXELS as u32) as usize),
                material(rng.below(16) as usize),
            )
        })
        .collect();
    let ns = time(
        places.len(),
        || grid_of(mixed(16)),
        |grid| {
            for thousand in places.chunks(1000) {
                let mut edit = grid.edit();
                for (at, material) in thousand {
                    edit.set(*at, *material).unwrap();
                }
            }
        },
    );
    report.edit("random voxels, 16 materials, and taking them back", ns);

    let mut rng = Rng::new(Seed(3));
    let targets: Vec<_> = (0..100_000)
        .map(|_| {
            (
                rng.below(4096) as usize,
                rng.below(4096) as usize,
                rng.below(2) as usize,
            )
        })
        .collect();
    let ns = time(
        targets.len(),
        || carved(4096),
        |grid| {
            batches(grid, targets.len(), |edit, step| {
                let (index, cell, kind) = &targets[step];
                edit.set_micro(voxel(index * 8), micro(*cell), material(1 + kind))
                    .unwrap();
            });
        },
    );
    report.edit("random microvoxels, 4,096 refined voxels", ns);

    let ns = time(
        20_000,
        || carved(4095),
        |grid| {
            batches(grid, 10_000, |edit, step| {
                // In front of all others, where the most has to move.
                edit.set_micro(voxel(1), micro(step % 4096), material(2))
                    .unwrap();
                edit.set_micro(voxel(1), micro(step % 4096), material(1))
                    .unwrap();
            });
        },
    );
    report.edit("refining and unrefining next to 4,095 others", ns);

    let many: Vec<_> = (0..4096).map(|cell| material(cell % 3000)).collect();
    let ns = time(
        50_000,
        || {
            let mut grid = grid_of(Chunk::uniform(material(1)));
            let brick = Brick::from_cells(&many);
            batch(&mut grid, |edit| {
                edit.set_brick(voxel(9), material(1), brick).unwrap()
            });
            grid
        },
        |grid| {
            batches(grid, 50_000, |edit, step| {
                // Towards a single material, so that checking for it takes longest.
                edit.set_micro(voxel(9), micro(step % 4095), material(0))
                    .unwrap();
                if step % 4095 == 4094 {
                    edit.set_micro(voxel(9), micro(0), material(5)).unwrap();
                }
            });
        },
    );
    report.edit("clearing a brick of 3,000 materials", ns);

    let ns = time(
        100_000,
        || grid_of(Chunk::uniform(material(0))),
        |grid| {
            let mut rng = Rng::new(Seed(4));
            batches(grid, 100_000, |edit, _| {
                let fluid = Fluid {
                    material: material(1),
                    state: rng.below(200) as u8,
                };
                let at = voxel(rng.below(VOXELS as u32) as usize);
                edit.set_fluid(at, Some(fluid)).unwrap();
            });
        },
    );
    report.edit("random fluid with 200 states", ns);
}

/// Hills, layers, caves, and ore veins, with water up to a fixed height.
fn terrain() -> Vec<Chunk> {
    let corner = |x: i64, y: i64, z: i64| f64::from(Seed(9).at(x, y, z).unit_f32());
    let noise = |x: i64, y: i64, z: i64, size: i64| {
        let part = |c: i64| c.rem_euclid(size) as f64 / size as f64;
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t * t * (3.0 - 2.0 * t);
        let (cx, cy, cz) = (x.div_euclid(size), y.div_euclid(size), z.div_euclid(size));
        let row = |dy, dz| {
            mix(
                corner(cx, cy + dy, cz + dz),
                corner(cx + 1, cy + dy, cz + dz),
                part(x),
            )
        };
        let layer = |dz| mix(row(0, dz), row(1, dz), part(y));
        mix(layer(0), layer(1), part(z))
    };
    let mut chunks = Vec::new();
    for index in 0..360 {
        let at = ChunkPos::new(index % 6, index / 36 - 6, index / 6 % 6).unwrap();
        let solids: Vec<_> = (0..VOXELS)
            .map(|index| {
                let pos = at.voxel(LocalPos::from_index(index).unwrap());
                let (x, y, z) = (pos.x(), pos.y(), pos.z());
                let ground = (noise(x, 0, z, 90) * 70.0) as i64 - 20;
                material(if y > ground || noise(x, y, z, 24) > 0.72 {
                    0
                } else if y == ground {
                    2
                } else if y > ground - 4 {
                    3
                } else if noise(x, y, z, 7) > 0.86 {
                    10 + (noise(x, y, z, 60) * 9.0) as usize
                } else {
                    4 + usize::from(y < -90)
                })
            })
            .collect();
        chunks.push(Chunk::from_solids(&solids));
    }
    chunks
}

/// Checks whether two chunks are equal that were made separately, so they share nothing.
fn compare() {
    println!("Comparing equal chunks:");
    let pairs = [
        (
            "air",
            Chunk::uniform(material(0)),
            Chunk::uniform(material(0)),
        ),
        ("16 materials", mixed(16), mixed(16)),
        (
            "4,096 bricks",
            carved(4096).chunk(origin()).unwrap().clone(),
            carved(4096).chunk(origin()).unwrap().clone(),
        ),
    ];
    for (name, one, other) in pairs {
        let ns = time(1, || (), |()| assert!(black_box(&one) == black_box(&other)));
        println!("  {name:<58} {:>8.1} us", ns / 1000.0);
    }
}

fn everything_else() {
    println!("First edit after a snapshot, which copies:");
    for (name, chunk) in [
        ("2 materials", mixed(2)),
        ("256 materials", mixed(256)),
        ("32,768 materials", mixed(VOXELS)),
    ] {
        let ns = time(
            1,
            || {
                let grid = grid_of(chunk.clone());
                let snapshot = grid.snapshot(origin());
                (grid, snapshot)
            },
            |(grid, _)| {
                batch(grid, |edit| {
                    assert!(edit.set(voxel(0), material(1)).unwrap())
                });
            },
        );
        println!("  {name:<58} {:>8.1} us", ns / 1000.0);
    }
    let carved = carved(4096);
    let ns = time(
        1,
        || {
            let grid = grid_of(carved.chunk(origin()).unwrap().clone());
            let snapshot = grid.snapshot(origin());
            (grid, snapshot)
        },
        |(grid, _)| {
            batch(grid, |edit| {
                edit.set_micro(voxel(8), micro(99), material(2)).unwrap()
            });
        },
    );
    println!(
        "  {:<58} {:>8.1} us",
        "a microvoxel among 4,096 refined voxels",
        ns / 1000.0
    );

    println!("Reading and background work:");
    let print = |name: &str, value: f64, unit: &str| println!("  {name:<58} {value:>8.1} {unit}");
    let mut rng = Rng::new(Seed(5));
    let places: Vec<_> = (0..100_000)
        .map(|_| voxel(rng.below(VOXELS as u32) as usize))
        .collect();
    for (name, grid) in [
        ("one voxel, 16 materials", &grid_of(mixed(16))),
        ("one voxel, 4,096 refined voxels", &carved),
    ] {
        let ns = time(
            places.len(),
            || (),
            |()| {
                for at in &places {
                    black_box(grid.cell(*at));
                }
            },
        );
        print(name, ns, "ns");
    }
    let mut out = vec![material(0); VOXELS];
    let chunk = mixed(16);
    print(
        "all voxels, 16 materials",
        time(1, || (), |()| chunk.read_solids(&mut out)) / 1000.0,
        "us",
    );
    let mut grid = grid_of(mixed(16));
    batch(&mut grid, |edit| {
        for index in 0..300 {
            edit.set(voxel(index), material(index)).unwrap();
        }
        for index in 0..300 {
            edit.set(voxel(index), material(index % 16)).unwrap();
        }
    });
    let widened = grid.chunk(origin()).unwrap().clone();
    for (name, chunk) in [
        ("16 materials after having 300", widened),
        ("4,096 bricks", carved.chunk(origin()).unwrap().clone()),
    ] {
        let ns = time(1, || chunk.clone(), Chunk::compact);
        print(&format!("compact, {name}"), ns / 1000.0, "us");
    }

    let mut air = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    for index in 0..64 {
        let at = here(ChunkPos::new(index % 4, index / 16, index / 4 % 4).unwrap());
        air.insert(at, Chunk::uniform(material(0)));
    }
    let ray = Ray::new([1.3, 2.4, 3.5].into(), [1.0, 0.8, 0.9].into(), 100.0).unwrap();
    let cast = |grid: &Grid| {
        time(
            1000,
            || (),
            |()| {
                for _ in 0..1000 {
                    black_box(grid.raycast(SpaceId::DEFAULT, black_box(&ray), |_| true));
                }
            },
        )
    };
    print("ray through 100 m of air", cast(&air) / 1000.0, "us");
    let mut brick = Brick::filled(material(0));
    brick.set(micro(0), material(1));
    batch(&mut air, |edit| {
        for step in 0..1000 {
            let point = ray.point(f64::from(step) / 10.0).floor().as_i64vec3();
            let at = here(VoxelPos::new(point.x, point.y, point.z).unwrap());
            edit.set_brick(at, material(0), brick.clone()).unwrap();
        }
    });
    print(
        "ray through 100 m of refined voxels",
        cast(&air) / 1000.0,
        "us",
    );

    println!("Memory:");
    let chunks = terrain();
    let total: usize = chunks.iter().map(Chunk::memory).sum();
    let average = total as f64 / chunks.len() as f64 / 1024.0;
    print("test terrain, per chunk", average, "KiB");
    print(
        "test terrain, 10,625 chunks",
        average * 10_625.0 / 1024.0,
        "MiB",
    );
    print(
        "4,096 different bricks of two materials",
        carved.chunk(origin()).unwrap().memory() as f64 / 1024.0,
        "KiB",
    );
}

fn main() -> ExitCode {
    let mut report = Report { too_slow: 0 };
    edits(&mut report);
    everything_else();
    compare();
    if report.too_slow > 0 {
        println!(
            "{} kinds of edits average more than {EDIT_LIMIT_NS} ns",
            report.too_slow
        );
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
