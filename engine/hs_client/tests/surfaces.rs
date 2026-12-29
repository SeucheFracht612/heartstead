//! Checks the surfaces on the screen in every single frame.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use hs_client::{
    Applied,
    surfaces::{Settings, Surfaces},
};
use hs_core::{
    jobs::JobPool,
    pos::{ChunkPos, Face, InSpace, LocalPos, MicroPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
    time::WorldTime,
};
use hs_render::{
    Around, Camera, Color, Detail, Drawn, Frame, ImageChanges, Mesh, MeshChanges, MeshId, Mesher,
    Overlay, Point, Refused, RenderError, Renderer,
};
use hs_render_headless::Headless;
use hs_world::{
    chunk::{Brick, Chunk, Fluid},
    grid::{DEFAULT_MAX_REFINED, Edit, Grid, Rules},
    material::MaterialId,
};

type At = InSpace<ChunkPos>;

const AIR: MaterialId = MaterialId::AIR;
const STONE: MaterialId = MaterialId(1);
const SPACE: SpaceId = SpaceId(2);

fn here<T>(pos: T) -> InSpace<T> {
    InSpace { space: SPACE, pos }
}

fn chunk(x: i64, y: i64, z: i64) -> At {
    here(ChunkPos::new(x, y, z).unwrap())
}

fn voxel([x, y, z]: [i64; 3]) -> InSpace<VoxelPos> {
    here(VoxelPos::new(x, y, z).unwrap())
}

fn neighbours(at: At) -> impl Iterator<Item = At> {
    let normals = Face::ALL.into_iter().map(Face::normal);
    normals.filter_map(move |[x, y, z]| {
        let pos = at.pos.offset(x, y, z)?;
        Some(InSpace { pos, ..at })
    })
}

/// Has limited memory, and remembers how much was sent.
struct Recorder {
    inner: Headless,
    capacity: usize,
    used: usize,
    /// The size of every mesh, for each change that added some.
    sent: Vec<Vec<usize>>,
}

impl Renderer for Recorder {
    fn change_images(&mut self, changes: &ImageChanges) -> Result<(), RenderError> {
        self.inner.change_images(changes)
    }

    fn change_meshes(&mut self, changes: &MeshChanges) -> Result<(), RenderError> {
        let mut used = self.used;
        for (id, mesh) in &changes.add {
            assert!(mesh.bytes() > 0, "an empty mesh is a waste");
            used += mesh.bytes();
            if used > self.capacity {
                return Err(Refused::NoRoom(*id).into());
            }
        }
        let size = |id: &MeshId| self.inner.mesh(*id).map_or(0, |mesh| mesh.bytes());
        used -= changes.remove.iter().map(size).sum::<usize>();
        self.inner.change_meshes(changes)?;
        self.used = used;
        if !changes.add.is_empty() {
            let sizes = changes.add.iter().map(|(_, mesh)| mesh.bytes());
            self.sent.push(sizes.collect());
        }
        Ok(())
    }

    fn set_materials(&mut self, colors: &[Color]) -> Result<(), RenderError> {
        self.inner.set_materials(colors)
    }

    fn draw(&mut self, frame: &Frame) -> Result<Drawn, RenderError> {
        self.inner.draw(frame)
    }
}

/// The part of a client that matters here.
struct Stage {
    grid: Grid,
    surfaces: Surfaces,
    renderer: Recorder,
    camera: InSpace<VoxelPos>,
    /// See [`Stage::is_balanced`].
    sums: HashMap<MeshId, [u64; 3]>,
    mesher: Mesher,
}

impl Stage {
    fn new(pool: &JobPool) -> Self {
        Self::with(pool, Settings::default())
    }

    fn with(pool: &JobPool, settings: Settings) -> Self {
        Self {
            grid: Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED)),
            surfaces: Surfaces::new(pool, settings),
            renderer: Recorder {
                inner: Headless::new([320, 200]),
                capacity: usize::MAX,
                used: 0,
                sent: vec![],
            },
            camera: voxel([0; 3]),
            sums: HashMap::new(),
            mesher: Mesher::new(),
        }
    }

    fn note(&mut self, applied: Applied) {
        self.surfaces.note(&applied);
    }

    fn insert(&mut self, at: At, chunk: Chunk) {
        self.grid.insert(at, chunk);
        self.note(Applied {
            entered: vec![at],
            ..nothing()
        });
    }

    fn remove(&mut self, at: At) -> Chunk {
        let removed = self.grid.remove(at).unwrap();
        self.note(Applied {
            left: vec![at],
            ..nothing()
        });
        removed.chunk().clone()
    }

    fn edit(&mut self, work: impl FnOnce(&mut Edit)) {
        let mut edit = self.grid.edit();
        work(&mut edit);
        let changes = edit.commit();
        self.note(Applied {
            changes,
            ..nothing()
        });
    }

    fn frame(&mut self) {
        let update = (self.surfaces).update(&self.grid, self.camera, &mut self.renderer);
        update.unwrap();
        let frame = Frame {
            camera: Camera {
                space: SPACE,
                at: Point {
                    voxel: self.camera.pos,
                    offset: glam::Vec3::ZERO,
                },
                yaw: 0.0,
                pitch: 0.0,
                fov: 1.0,
            },
            background: Color([0; 3]),
            meshes: self.surfaces.shown().to_vec(),
            boxes: vec![],
            lines: vec![],
            overlay: Overlay::default(),
        };
        // Refuses meshes that do not exist.
        self.renderer.draw(&frame).unwrap();
    }

    fn settle(&mut self) {
        let start = Instant::now();
        self.frame();
        while !self.surfaces.is_quiet() {
            assert!(start.elapsed() < Duration::from_secs(20), "it never ends");
            std::thread::yield_now();
            self.frame();
        }
    }

    fn mesh(&self, id: MeshId) -> &Arc<Mesh> {
        self.renderer.inner.mesh(id).unwrap()
    }

    /// Whether every line through the world enters the surface as often as it leaves it.
    ///
    /// Seen along an axis, the sides that face one way have to cover the same area as those that
    /// face the other way, counted with multiplicity. That is so exactly if their corners cancel
    /// out. Each corner stands for a random number, so that looking at the sum is enough.
    fn is_balanced(&mut self) -> bool {
        let mut total = [0_u64; 3];
        for index in 0..self.surfaces.shown().len() {
            let at = self.surfaces.shown()[index];
            let sums = match self.sums.get(&at.mesh) {
                Some(sums) => *sums,
                None => {
                    let sums = corner_sums(self.mesh(at.mesh), at.chunk);
                    self.sums.insert(at.mesh, sums);
                    sums
                }
            };
            for (total, sum) in total.iter_mut().zip(sums) {
                *total = total.wrapping_add(sum);
            }
        }
        total == [0; 3]
    }

    /// Everything that can be shown is shown, and looks as if it was made just now.
    fn check_complete(&mut self) {
        let shown: Vec<_> = self.surfaces.shown().to_vec();
        assert_eq!(
            self.renderer.inner.meshes(),
            shown.len(),
            "some are left over"
        );
        let shown: BTreeMap<_, _> = shown.iter().map(|at| (at.chunk, at.mesh)).collect();
        assert_eq!(
            self.renderer.inner.meshes(),
            shown.len(),
            "a chunk is shown twice"
        );
        let all: BTreeSet<_> = self.grid.positions().collect();
        assert!(shown.keys().all(|&at| all.contains(&here(at))));
        let mut bytes = 0;
        for at in all.into_iter().filter(|at| at.space == SPACE) {
            let Some(around) = Around::of(&self.grid, at) else {
                continue;
            };
            assert!(self.surfaces.is_shown(at), "{at} is missing");
            let details = details(self.camera.pos.chunk(), at.pos);
            let expected = details.map(|detail| self.mesher.mesh(&around, detail));
            let Some(&found) = shown.get(&at.pos) else {
                assert!(expected[0].quads().is_empty(), "{at} is missing");
                continue;
            };
            let found = self.mesh(found);
            bytes += found.bytes();
            let same = |mesh: &Mesh| {
                mesh.quads() == found.quads()
                    && Face::ALL.iter().all(|&f| mesh.range(f) == found.range(f))
            };
            assert!(expected.iter().any(same), "{at} is wrong");
        }
        assert!(self.surfaces.stats().bytes >= bytes);
        assert_eq!(self.surfaces.stats().bytes, self.renderer.used);
    }
}

fn nothing() -> Applied {
    Applied {
        time: WorldTime(0),
        left: vec![],
        changes: vec![],
        entered: vec![],
        answers: vec![],
        corrected: None,
    }
}

/// The two details that are fine for a chunk: the one for its distance, and the next finer one if
/// the camera is just a bit further away than it would have to be.
fn details(camera: ChunkPos, at: ChunkPos) -> [Detail; 2] {
    [1, 2].map(|closer: i64| {
        let gap = |a: i64, b: i64| ((a - b).abs() - closer).max(0) as f64 * 32.0;
        let gaps = [
            gap(camera.x(), at.x()),
            gap(camera.y(), at.y()),
            gap(camera.z(), at.z()),
        ];
        let distance = gaps.iter().map(|gap| gap * gap).sum::<f64>().sqrt();
        let mut detail = Detail::FULL;
        let mut limit = 64.0;
        while distance >= limit {
            detail = detail.coarser().unwrap_or(detail);
            limit *= 2.0;
        }
        detail
    })
}

fn corner_sums(mesh: &Mesh, at: ChunkPos) -> [u64; 3] {
    let chunk = [at.x(), at.y(), at.z()].map(|n| n * 512);
    let number = |u: i64, v: i64| {
        let mut n = (u as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (v as u64);
        for _ in 0..2 {
            n = (n ^ (n >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            n = (n ^ (n >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            n ^= n >> 31;
        }
        n
    };
    let mut sums = [0_u64; 3];
    for face in Face::ALL {
        let axis = face as usize / 2;
        let [a, b] = [[1, 2], [0, 2], [0, 1]][axis];
        for quad in mesh.side(face) {
            let (low, high) = quad.corners(face);
            let at = |corner: [u16; 3], along: usize| chunk[along] + i64::from(corner[along]);
            let plus =
                number(at(low, a), at(low, b)).wrapping_add(number(at(high, a), at(high, b)));
            let minus =
                number(at(high, a), at(low, b)).wrapping_add(number(at(low, a), at(high, b)));
            let area = plus.wrapping_sub(minus);
            sums[axis] = match face as usize % 2 {
                0 => sums[axis].wrapping_sub(area),
                _ => sums[axis].wrapping_add(area),
            };
        }
    }
    sums
}

fn random_material(rng: &mut Rng) -> MaterialId {
    MaterialId(rng.below(4).saturating_sub(1) as u16)
}

/// What refined voxels can look like.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Any,
    /// Each side is either empty or completely solid. Otherwise, the side of a whole voxel next to
    /// it would be drawn although some of it is covered, and the world would not be balanced.
    Plain,
    /// This is true in every detail.
    PlainInEveryDetail,
}

/// A box of one material inside of another.
fn random_brick(rng: &mut Rng, shape: Shape) -> Brick {
    let mut brick = Brick::filled(random_material(rng));
    let material = random_material(rng);
    // The last one contains the center, so that some of it is in each half.
    let [low, high] = match shape {
        Shape::Any => [(0, 17), (0, 17)],
        Shape::Plain => [(1, 15), (1, 15)],
        Shape::PlainInEveryDetail => [(4, 4), (9, 4)],
    }
    .map(|(least, count)| [0; 3].map(|_: u32| least + rng.below(count)));
    for index in 0..MicroPos::COUNT {
        let pos = MicroPos::from_index(index).unwrap();
        let cell = [pos.x(), pos.y(), pos.z()].map(u32::from);
        if (0..3).all(|i| (low[i].min(high[i])..low[i].max(high[i])).contains(&cell[i])) {
            brick.set(pos, material);
        }
    }
    brick
}

/// Stone with some caves and refined voxels.
fn random_chunk(rng: &mut Rng, shape: Shape) -> Chunk {
    let mut solids = vec![STONE; LocalPos::COUNT];
    for _ in 0..rng.below(8) {
        let material = random_material(rng);
        let low = [0; 3].map(|_: u32| rng.below(32));
        let size = [0; 3].map(|_: u32| 1 + rng.below(20));
        for (index, solid) in solids.iter_mut().enumerate() {
            let pos = LocalPos::from_index(index).unwrap();
            let cell = [pos.x(), pos.y(), pos.z()].map(u32::from);
            if (0..3).all(|i| (low[i]..low[i] + size[i]).contains(&cell[i])) {
                *solid = material;
            }
        }
    }
    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    let at = chunk(0, 0, 0);
    grid.insert(at, Chunk::from_solids(&solids));
    let mut edit = grid.edit();
    for _ in 0..rng.below(8) {
        let pos = [0; 3].map(|_: u32| i64::from(rng.below(32)));
        if !can_refine(pos, shape) {
            continue;
        }
        let (parent, brick) = (random_material(rng), random_brick(rng, shape));
        edit.set_brick(voxel(pos), parent, brick).unwrap();
    }
    edit.commit();
    grid.chunk(at).unwrap().clone()
}

/// At the borders of chunks, coarse voxels do not add up: each chunk only knows what is really in
/// the other one, and not how coarse it is drawn.
fn can_refine(pos: [i64; 3], shape: Shape) -> bool {
    let border = pos.iter().any(|n| matches!(n % 32, 0 | 31));
    shape != Shape::PlainInEveryDetail || !border
}

/// How many chunks the closed world has along each axis.
const SIZE: i64 = 4;

fn inner() -> impl Iterator<Item = At> {
    let all = (0..SIZE).flat_map(|x| (0..SIZE).map(move |y| (x, y)));
    all.flat_map(|(x, y)| (0..SIZE).map(move |z| chunk(x, y, z)))
}

/// A random chunk of the closed world. Nothing is open towards the outside.
fn closed_chunk(rng: &mut Rng, at: At, shape: Shape) -> Chunk {
    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    grid.insert(at, random_chunk(rng, shape));
    let mut edit = grid.edit();
    for index in 0..LocalPos::COUNT {
        let pos = at.pos.voxel(LocalPos::from_index(index).unwrap());
        let outside = |n: i64| n == 0 || n == SIZE * 32 - 1;
        if [pos.x(), pos.y(), pos.z()].into_iter().any(outside) {
            edit.set(here(pos), STONE).unwrap();
        }
    }
    edit.commit();
    grid.chunk(at).unwrap().clone()
}

/// Solid chunks around the others. They have no neighbours outside, so they are never drawn.
fn shell() -> BTreeSet<At> {
    let inner: BTreeSet<_> = inner().collect();
    let around = inner.iter().flat_map(|at| neighbours(*at));
    around.filter(|at| !inner.contains(at)).collect()
}

/// Mostly close to where several chunks meet.
fn random_voxel(rng: &mut Rng) -> [i64; 3] {
    [0; 3].map(|_: u32| {
        let any = i64::from(rng.below(SIZE as u32 * 32));
        match rng.below(4) {
            0 => any,
            _ => (any / 32 * 32 + i64::from(rng.below(4)) - 2).clamp(0, SIZE * 32 - 1),
        }
    })
}

/// Changes a few voxels that are close together.
fn scribble(rng: &mut Rng, edit: &mut Edit, shape: Shape) {
    let center = random_voxel(rng);
    for _ in 0..1 + rng.below(12) {
        let pos = center.map(|n| (n + i64::from(rng.below(3)) - 1).clamp(1, SIZE * 32 - 2));
        let material = random_material(rng);
        // Some chunks may be gone, which is fine.
        let _ = match rng.below(4) {
            0 if can_refine(pos, shape) => {
                edit.set_brick(voxel(pos), material, random_brick(rng, shape))
            }
            1 if shape == Shape::Plain => {
                let [x, y, z] = [0; 3].map(|_: u32| 1 + rng.below(14) as u8);
                let micro = MicroPos::new(x, y, z).unwrap();
                edit.set_micro(voxel(pos), micro, material)
            }
            _ => edit.set(voxel(pos), material),
        };
    }
}

/// Changes a closed world at random, and looks at every frame.
///
/// How many frames pass during a round depends on the computer. So this goes on until it has seen
/// enough of both.
fn play(seed: u64, frames: u32, shape: Shape, camera: impl Fn(&mut Rng) -> [i64; 3]) {
    let mut rng = Rng::new(Seed(seed));
    let pool = JobPool::new(3, 1000).unwrap();
    let mut stage = Stage::new(&pool);
    for at in inner() {
        stage.insert(at, closed_chunk(&mut rng, at, shape));
    }
    let shell: Vec<_> = shell().into_iter().collect();
    for &at in &shell {
        stage.insert(at, Chunk::uniform(STONE));
    }
    stage.camera = voxel(camera(&mut rng));
    stage.settle();
    assert!(stage.is_balanced());

    let inner: Vec<_> = inner().collect();
    let mut gone = BTreeMap::new();
    let (mut checked, mut frame) = (0, 0);
    let start = Instant::now();
    let enough = |checked, rounds| checked > frames / 4 && rounds > u64::from(frames) / 20;
    while frame < frames || !enough(checked, stage.surfaces.stats().rounds) {
        assert!(start.elapsed() < Duration::from_secs(60), "too few rounds");
        frame += 1;
        if rng.below(2) == 0 {
            stage.edit(|edit| scribble(&mut rng, edit, shape));
        }
        if rng.below(20) == 0 {
            stage.camera = voxel(camera(&mut rng));
        }
        if rng.below(20) == 0 {
            // A chunk is replaced as a whole.
            let at = inner[rng.below(inner.len() as u32) as usize];
            if stage.grid.chunk(at).is_some() {
                let chunk = closed_chunk(&mut rng, at, shape);
                stage.grid.insert(at, chunk);
                let left = if rng.below(2) == 0 { vec![at] } else { vec![] };
                stage.note(Applied {
                    left,
                    entered: vec![at],
                    ..nothing()
                });
            }
        }
        if rng.below(10) == 0 {
            // A chunk leaves, which opens no gap if it never was on the screen.
            let list = if rng.below(4) == 0 { &inner } else { &shell };
            let at = list[rng.below(list.len() as u32) as usize];
            if stage.grid.chunk(at).is_some() {
                let chunk = stage.remove(at);
                gone.insert(at, chunk);
            }
        }
        if !gone.is_empty() && rng.below(5) == 0 {
            // It returns, and may have changed in the meantime.
            let at = *gone
                .keys()
                .nth(rng.below(gone.len() as u32) as usize)
                .unwrap();
            let mut chunk = gone.remove(&at).unwrap();
            if rng.below(2) == 0 {
                chunk = match shell.contains(&at) {
                    true => Chunk::uniform(MaterialId(1 + rng.below(3) as u16)),
                    false => closed_chunk(&mut rng, at, shape),
                };
            }
            stage.insert(at, chunk);
        }

        stage.frame();
        if inner.iter().all(|at| stage.surfaces.is_shown(*at)) {
            assert!(stage.is_balanced(), "there is a gap in frame {frame}");
            checked += 1;
        }
        if rng.below(3) == 0 {
            std::thread::sleep(Duration::from_micros(rng.below(400).into()));
        }
    }
    for (at, chunk) in gone {
        stage.insert(at, chunk);
    }
    stage.settle();
    assert!(stage.is_balanced());
    stage.check_complete();
    let rounds = stage.surfaces.stats().rounds;
    println!("{checked} of {frame} frames checked, {rounds} rounds");
}

#[test]
fn no_change_ever_opens_a_gap() {
    // Everything is so close that it is drawn in full detail.
    let camera = |rng: &mut Rng| [0; 3].map(|_: u32| 32 + i64::from(rng.below(64)));
    std::thread::scope(|scope| {
        for seed in 0..4 {
            scope.spawn(move || play(seed, 1500, Shape::Plain, camera));
        }
    });
}

#[test]
fn no_change_of_detail_ever_opens_a_gap() {
    let camera = |rng: &mut Rng| {
        let reach = [100, 300, 1000][rng.below(3) as usize];
        [0; 3].map(|_: u32| i64::from(rng.below(2 * reach)) - i64::from(reach) + 64)
    };
    std::thread::scope(|scope| {
        for seed in 10..14 {
            scope.spawn(move || play(seed, 1500, Shape::PlainInEveryDetail, camera));
        }
    });
}

#[test]
fn only_what_a_change_touches_is_made_again() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut stage = Stage::new(&pool);
    for at in inner().chain(shell()) {
        stage.insert(at, Chunk::uniform(STONE));
    }
    stage.settle();
    let redone = |stage: &mut Stage, work: &dyn Fn(&mut Edit)| {
        stage.edit(work);
        let before = stage.surfaces.stats().rounds;
        let mut redone = BTreeSet::new();
        let start = Instant::now();
        while redone.is_empty() || !stage.surfaces.is_quiet() {
            assert!(start.elapsed() < Duration::from_secs(20));
            stage.frame();
            redone.extend(stage.surfaces.redone().iter().copied());
            if stage.surfaces.is_quiet() {
                break;
            }
        }
        assert!(stage.surfaces.stats().rounds <= before + 1);
        Vec::from_iter(redone)
    };
    let set = |pos: [i64; 3], material: u16| {
        move |edit: &mut Edit| {
            edit.set(voxel(pos), MaterialId(material)).unwrap();
        }
    };
    let own = chunk(1, 1, 1);
    assert_eq!(redone(&mut stage, &set([40, 40, 40], 0)), [own]);
    assert_eq!(redone(&mut stage, &set([62, 40, 33], 0)), [own]);
    let side = redone(&mut stage, &set([63, 40, 40], 0));
    assert_eq!(side, [own, chunk(2, 1, 1)]);
    let corner = redone(&mut stage, &set([32, 32, 32], 0));
    let lower = [chunk(0, 1, 1), chunk(1, 0, 1), chunk(1, 1, 0), own];
    assert_eq!(corner, lower);
    // Neither fluid nor doing nothing changes the surface.
    let water = Some(Fluid {
        material: STONE,
        state: 0,
    });
    let nothing = redone(&mut stage, &|edit| {
        edit.set_fluid(voxel([40, 40, 40]), water).unwrap();
        edit.set(voxel([45, 40, 40]), STONE).unwrap();
    });
    assert_eq!(nothing, []);
    // It comes back as it was, so nothing around it has to be made again.
    let quiet = chunk(3, 3, 3);
    let rounds = stage.surfaces.stats().rounds;
    let same = stage.remove(quiet);
    stage.frame();
    assert!(!stage.surfaces.is_shown(quiet));
    stage.insert(quiet, same);
    stage.settle();
    assert_eq!(stage.surfaces.stats().rounds, rounds);
    stage.check_complete();
}

#[test]
fn a_chunk_that_changes_all_the_time_holds_up_nobody() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut stage = Stage::new(&pool);
    let late = chunk(1, 2, 2);
    for at in inner().chain(shell()).filter(|at| *at != late) {
        stage.insert(at, Chunk::uniform(STONE));
    }
    stage.camera = voxel([64; 3]);
    stage.settle();
    let busy = chunk(2, 2, 2);
    // Its neighbour is missing, so it has to wait.
    assert!(!stage.surfaces.is_shown(busy) && !stage.surfaces.is_shown(late));
    stage.insert(late, Chunk::uniform(STONE));
    let mut last = None;
    let mut updates = 0;
    let start = Instant::now();
    let mut frames = 0u64;
    while updates < 50 || !stage.surfaces.is_shown(late) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{updates} updates"
        );
        // Always at the border between the two.
        let material = MaterialId((frames % 3) as u16);
        stage.edit(|edit| {
            for x in [63, 64] {
                edit.set(voxel([x, 70, 70]), material).unwrap();
            }
        });
        frames += 1;
        stage.frame();
        let shown = stage.surfaces.shown().iter();
        let mesh = shown
            .clone()
            .find(|at| at.chunk == busy.pos)
            .map(|at| at.mesh);
        updates += u32::from(mesh != last);
        last = mesh;
        if stage.surfaces.is_shown(late) && stage.surfaces.is_shown(busy) {
            assert!(stage.is_balanced(), "there is a gap in frame {frames}");
        }
    }
    stage.settle();
    assert!(stage.is_balanced());
    stage.check_complete();
}

/// Chunks come and go around a camera that moves through a large world.
#[test]
fn everything_near_a_moving_camera_appears() {
    std::thread::scope(|scope| {
        for (seed, corner) in [
            (20, [0; 3]),
            (21, [0; 3]),
            (22, [i64::MAX; 3]),
            (23, [i64::MIN; 3]),
        ] {
            scope.spawn(move || travel(seed, corner));
        }
    });
}

fn travel(seed: u64, corner: [i64; 3]) {
    const RADIUS: i64 = 2;
    let mut rng = Rng::new(Seed(seed));
    let pool = JobPool::new(2, 1000).unwrap();
    let mut stage = Stage::new(&pool);
    let limits = |axis: usize| {
        let coordinate = |pos: ChunkPos| [pos.x(), pos.y(), pos.z()][axis];
        coordinate(ChunkPos::MIN)..=coordinate(ChunkPos::MAX)
    };
    let mut world: HashMap<At, Chunk> = HashMap::new();
    let mut center = [0, 1, 2].map(|axis| {
        let (low, high) = limits(axis).into_inner();
        corner[axis].clamp(low, high)
    });
    for step in 0..400 {
        if rng.below(4) == 0 {
            for (axis, n) in center.iter_mut().enumerate() {
                let (low, high) = limits(axis).into_inner();
                *n = (*n + i64::from(rng.below(3)) - 1).clamp(low, high);
            }
        }
        let [x, y, z] = center;
        stage.camera = here(ChunkPos::new(x, y, z).unwrap().origin());
        let far = |at: &At| {
            let pos = at.pos;
            let gaps = [pos.x() - x, pos.y() - y, pos.z() - z];
            at.space != SPACE || gaps.iter().any(|gap| gap.abs() > RADIUS)
        };
        let old: Vec<_> = stage.grid.positions().filter(far).collect();
        for at in old {
            let chunk = stage.remove(at);
            world.insert(at, chunk);
        }
        let mut missing = vec![];
        for dx in -RADIUS..=RADIUS {
            for dy in -RADIUS..=RADIUS {
                for dz in -RADIUS..=RADIUS {
                    let pos = ChunkPos::new(x + dx, y + dy, z + dz);
                    missing.extend(pos.ok().map(here));
                }
            }
        }
        missing.retain(|at| stage.grid.chunk(*at).is_none());
        for _ in 0..missing.len().min(40) {
            let at = missing.swap_remove(rng.below(missing.len() as u32) as usize);
            let chunk = world.remove(&at);
            let chunk = chunk.unwrap_or_else(|| match rng.below(3) {
                0 => Chunk::uniform(random_material(&mut rng)),
                _ => random_chunk(&mut rng, Shape::Any),
            });
            stage.insert(at, chunk);
        }
        if rng.below(2) == 0 {
            let loaded: BTreeSet<_> = stage.grid.positions().collect();
            let index = rng.below(loaded.len() as u32) as usize;
            let at = *loaded.iter().nth(index).unwrap();
            stage.edit(|edit| {
                let place = LocalPos::from_index(rng.below(32_768) as usize).unwrap();
                let voxel = here(at.pos.voxel(place));
                let _ = edit.set_brick(voxel, STONE, random_brick(&mut rng, Shape::Any));
            });
        }
        stage.frame();
        if step % 40 == 39 && missing.is_empty() {
            stage.settle();
            stage.check_complete();
        }
    }
    // Chunks in other spaces are none of our business.
    let other = InSpace {
        space: SpaceId(5),
        pos: stage.camera.pos.chunk(),
    };
    stage.insert(other, random_chunk(&mut rng, Shape::Any));
    stage.settle();
    assert!(!stage.surfaces.is_shown(other));
    let all: Vec<_> = stage.grid.positions().collect();
    for at in all {
        stage.remove(at);
    }
    stage.settle();
    assert_eq!(stage.renderer.inner.meshes(), 0);
    assert_eq!(stage.surfaces.stats().bytes, 0);
    assert_eq!(stage.surfaces.stats().chunks, 0);
}

/// The size of the mesh of a rough chunk.
const ROUGH: usize = 6 * 32 * 32 * 32 / 2 * 8;

fn rough() -> Chunk {
    rough_up_to(32)
}

/// Every second voxel is solid, up to this height. The size of the mesh grows with it.
fn rough_up_to(height: u32) -> Chunk {
    let solids: Vec<_> = (0..LocalPos::COUNT)
        .map(|index| {
            let pos = LocalPos::from_index(index).unwrap();
            let solid = (pos.x() + pos.y() + pos.z()).is_multiple_of(2);
            match solid && u32::from(pos.y()) < height {
                true => STONE,
                false => AIR,
            }
        })
        .collect();
    Chunk::from_solids(&solids)
}

/// A long row of rough chunks along x, with everything around them that they need.
fn row(stage: &mut Stage, length: i64) {
    let row: BTreeSet<_> = (0..length).map(|x| chunk(x, 0, 0)).collect();
    let around: BTreeSet<_> = row.iter().flat_map(|at| neighbours(*at)).collect();
    for at in around.difference(&row) {
        stage.insert(*at, Chunk::uniform(AIR));
    }
    for at in row {
        stage.insert(at, rough());
    }
}

#[test]
fn a_frame_sends_only_a_few_mib() {
    let pool = JobPool::new(3, 1000).unwrap();
    let settings = Settings {
        upload: 1_000_000,
        ..Settings::default()
    };
    let mut stage = Stage::with(&pool, settings);
    row(&mut stage, 30);
    stage.settle();
    stage.check_complete();
    let check = |sent: &mut Vec<Vec<usize>>| {
        assert!(sent.len() >= 10, "{} changes", sent.len());
        let sums = sent.iter().map(|sizes| sizes.iter().sum::<usize>());
        assert!(sums.max().unwrap() <= 1_000_000);
        sent.clear();
    };
    check(&mut stage.renderer.sent);
    // A round takes several frames as well, and then appears at once.
    stage.edit(|edit| {
        for x in 0..30 {
            edit.set(voxel([x * 32 + 5, 5, 5]), MaterialId(7)).unwrap();
        }
    });
    let mut appeared = vec![];
    while !stage.surfaces.is_quiet() {
        stage.frame();
        appeared.push(stage.surfaces.redone().len());
        std::thread::yield_now();
    }
    appeared.retain(|&count| count > 0);
    assert_eq!(appeared, [30]);
    check(&mut stage.renderer.sent);
    stage.check_complete();

    // One that is larger than that still gets its turn.
    let settings = Settings {
        upload: 1000,
        ..Settings::default()
    };
    let mut stage = Stage::with(&pool, settings);
    row(&mut stage, 5);
    stage.settle();
    assert!(stage.renderer.sent.iter().all(|sizes| sizes.len() == 1));
    stage.check_complete();
}

#[test]
fn without_room_the_farthest_chunks_are_left_out() {
    // It should not matter who runs out of memory, the renderer or what we allow it.
    let limits = [(10 * ROUGH, usize::MAX), (usize::MAX, 10 * ROUGH)];
    for (memory, capacity) in limits {
        let pool = JobPool::new(3, 1000).unwrap();
        let settings = Settings {
            memory,
            ..Settings::default()
        };
        let mut stage = Stage::with(&pool, settings);
        stage.renderer.capacity = capacity;
        row(&mut stage, 40);
        let before = pool.stats().accepted;
        let shown = |stage: &Stage| {
            let shown = stage.surfaces.shown().iter().map(|at| at.chunk.x());
            let mut shown: Vec<_> = shown.collect();
            shown.sort_unstable();
            (*shown.first().unwrap(), *shown.last().unwrap(), shown.len())
        };
        stage.settle();
        let (first, last, count) = shown(&stage);
        assert!(first == 0 && last + 1 == count as i64, "{first} to {last}");
        assert_eq!(count, 10);
        assert_eq!(stage.surfaces.stats().left_out, 40 - count);
        let jobs = pool.stats().accepted - before;
        assert_eq!(jobs, 40, "none should be made twice");

        // It follows the camera.
        for x in 0..20 {
            stage.camera = voxel([x * 32, 0, 0]);
            stage.settle();
        }
        let (first, last, count) = shown(&stage);
        assert!((first + last - 38).abs() <= 2, "{first} to {last}");
        assert_eq!(count, 10);

        // Nothing breaks if there is no room to replace what is there.
        for step in 0..60 {
            stage.edit(|edit| {
                for x in 10..30 {
                    let place = voxel([x * 32 + step % 32, 5, 5]);
                    edit.set(place, MaterialId(step as u16 % 5)).unwrap();
                }
            });
            stage.frame();
        }
        stage.settle();
        let (first, last, count) = shown(&stage);
        assert!((first + last - 38).abs() <= 4, "{first} to {last}");
        assert!((5..=10).contains(&count), "{count}");

        // Once others need less, everything appears.
        for x in 0..40 {
            if x % 5 > 0 {
                stage.insert(chunk(x, 0, 0), Chunk::uniform(AIR));
            }
        }
        stage.settle();
        assert_eq!(stage.surfaces.stats().left_out, 0);
        stage.check_complete();
    }
}

#[test]
fn a_small_chunk_in_the_place_of_a_large_one_starts_nothing_else() {
    let pool = JobPool::new(3, 1000).unwrap();
    let settings = Settings {
        memory: 5 * ROUGH + ROUGH / 10,
        ..Settings::default()
    };
    let mut stage = Stage::with(&pool, settings);
    row(&mut stage, 20);
    stage.settle();
    assert_eq!(stage.renderer.used, 5 * ROUGH);
    let before = pool.stats().accepted;
    // Closer than the last one that is visible. That one makes room, and leaves some over.
    let small = chunk(0, 0, 3);
    neighbours(small).for_each(|at| stage.insert(at, Chunk::uniform(AIR)));
    stage.insert(small, rough_up_to(8));
    stage.settle();
    assert_eq!(stage.renderer.used, 4 * ROUGH + ROUGH / 4);
    assert_eq!(pool.stats().accepted - before, 1);
}

#[test]
fn little_room_is_used_well_and_without_wasting_work() {
    const LENGTH: i64 = 40;
    let play = |seed| {
        let mut rng = Rng::new(Seed(seed));
        let pool = JobPool::new(3, 1000).unwrap();
        let room = (3 + rng.below(10) as usize) * ROUGH / 2 + rng.below(ROUGH as u32) as usize;
        let (memory, capacity) = match seed % 2 {
            0 => (room, usize::MAX),
            _ => (usize::MAX, room),
        };
        let settings = Settings {
            memory,
            ..Settings::default()
        };
        let mut stage = Stage::with(&pool, settings);
        stage.renderer.capacity = capacity;
        stage.camera = voxel([i64::from(rng.below(LENGTH as u32)) * 32, 0, 0]);
        row(&mut stage, LENGTH);
        let mut left_out = 0;
        for step in 0..12 {
            let before = pool.stats().accepted;
            // Many chunks change at once, and sometimes most of them need no room any more.
            let rarely_empty = step % 4 != 3;
            for x in 0..LENGTH {
                if step > 0 && rng.below(3) > 0 {
                    let new = match rarely_empty && rng.below(5) > 0 {
                        true => rough_up_to(rng.below(33)),
                        false => Chunk::uniform(AIR),
                    };
                    stage.insert(chunk(x, 0, 0), new);
                }
            }
            stage.settle();
            let jobs = pool.stats().accepted - before;
            // On its own, in the round, and once more with the room that the round gave back.
            assert!(jobs <= 3 * LENGTH as u64, "{jobs} jobs in step {step}");
            let used = stage.renderer.used;
            let is_full = stage.surfaces.stats().left_out > 0;
            // Nothing is tried again before an eighth of what was in use is free.
            assert!(
                !is_full || used >= (room - ROUGH) / 8 * 7,
                "only {used} of {room} in step {step}"
            );
            left_out += usize::from(is_full);
        }
        assert!(left_out >= 3, "there was nearly always enough room");
    };
    std::thread::scope(|scope| {
        for thread in 0..4 {
            scope.spawn(move || (0..4).for_each(|round| play(thread * 4 + round)));
        }
    });
}

/// A few chunks along x with some refined voxels each, or none.
fn bumpy_row(stage: &mut Stage, length: i64, refined: i64) {
    let row: BTreeSet<_> = (0..length).map(|x| chunk(x, 0, 0)).collect();
    let around: BTreeSet<_> = row.iter().flat_map(|at| neighbours(*at)).collect();
    for at in around.difference(&row) {
        stage.insert(*at, Chunk::uniform(AIR));
    }
    for (x, at) in (0..).zip(&row) {
        stage.insert(*at, Chunk::uniform(AIR));
        stage.edit(|edit| {
            edit.set(voxel([x * 32 + 9, 9, 9]), STONE).unwrap();
            for i in 0..refined {
                let mut brick = Brick::filled(AIR);
                for index in 0..MicroPos::COUNT {
                    let pos = MicroPos::from_index(index).unwrap();
                    if (pos.x() + pos.y() + pos.z()).is_multiple_of(2) {
                        brick.set(pos, STONE);
                    }
                }
                let place = voxel([x * 32 + 2 * i, 5, 5]);
                edit.set_brick(place, STONE, brick).unwrap();
            }
        });
    }
}

#[test]
fn a_moving_camera_changes_only_what_needs_another_detail() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut stage = Stage::new(&pool);
    bumpy_row(&mut stage, 20, 0);
    stage.settle();
    stage.renderer.sent.clear();
    for x in 0..20 {
        stage.camera = voxel([x * 32, 0, 0]);
        stage.settle();
    }
    assert_eq!(
        stage.renderer.sent.len(),
        0,
        "without refined voxels, all are the same"
    );

    let mut stage = Stage::new(&pool);
    bumpy_row(&mut stage, 20, 3);
    let go = |stage: &mut Stage, x: i64| {
        stage.renderer.sent.clear();
        stage.camera = voxel([x, 0, 0]);
        stage.settle();
        stage.check_complete();
        stage.renderer.sent.iter().map(Vec::len).sum::<usize>()
    };
    let cells = |stage: &Stage, x: i64| {
        let mut shown = stage.surfaces.shown().iter();
        let at = shown.find(|at| at.chunk.x() == x).unwrap();
        stage.mesh(at.mesh).detail().cells()
    };
    assert_eq!(go(&mut stage, 0), 20);
    // Full up to 64 metres, and half as much with each doubling.
    let found = [0, 2, 3, 4, 5, 8, 9, 16, 17, 19].map(|x| cells(&stage, x));
    assert_eq!(found, [16, 16, 8, 8, 4, 4, 2, 2, 1, 1]);
    // Only the first step changes something.
    assert_eq!(go(&mut stage, 32), 4);
    for x in [31, 32, 0, 63, 5, 40] {
        assert_eq!(go(&mut stage, x), 0);
    }
    assert!(go(&mut stage, 19 * 32) > 10);
    assert_eq!(cells(&stage, 19), 16);
}

#[test]
fn what_is_shown_stays_if_there_is_no_room_for_more_detail() {
    let pool = JobPool::new(2, 1000).unwrap();
    let settings = Settings {
        memory: 200_000,
        ..Settings::default()
    };
    let mut stage = Stage::with(&pool, settings);
    // In full detail, this one takes 1.5 MiB.
    bumpy_row(&mut stage, 1, 16);
    stage.camera = voxel([20 * 32, 0, 0]);
    stage.settle();
    assert_eq!(stage.surfaces.shown().len(), 1);
    let coarse = stage.surfaces.shown().to_vec();
    stage.camera = voxel([0; 3]);
    stage.settle();
    assert_eq!(stage.surfaces.shown(), coarse);
    assert_eq!(stage.surfaces.stats().left_out, 1);
}

#[test]
fn only_the_space_of_the_camera_is_shown() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut stage = Stage::new(&pool);
    let other = SpaceId(7);
    bumpy_row(&mut stage, 3, 1);
    let copies: Vec<_> = stage.grid.positions().collect();
    for at in copies {
        let content = stage.grid.chunk(at).unwrap().clone();
        let there = InSpace { space: other, ..at };
        stage.insert(there, content);
    }
    let mut last = vec![];
    for space in [SPACE, other, SPACE, other] {
        stage.camera.space = space;
        stage.settle();
        let shown = stage.surfaces.shown().to_vec();
        assert_eq!(shown.len(), 3);
        assert!(shown.iter().all(|at| !last.contains(at)));
        last = shown;
    }
    assert_eq!(stage.renderer.inner.meshes(), 6);
}

#[test]
fn a_large_round_goes_on_without_chunks_that_leave() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut stage = Stage::new(&pool);
    // Many more than can be in the making at once.
    row(&mut stage, 200);
    stage.settle();
    stage.edit(|edit| {
        for x in 0..200 {
            edit.set(voxel([x * 32 + 5, 5, 5]), MaterialId(7)).unwrap();
        }
    });
    for x in 0..60 {
        stage.frame();
        stage.remove(chunk(x * 3, 0, 0));
    }
    stage.settle();
    stage.check_complete();
}

#[test]
fn a_full_memory_makes_room_for_what_is_closer_after_a_jump() {
    let pool = JobPool::new(2, 1000).unwrap();
    let settings = Settings {
        memory: 10 * ROUGH,
        ..Settings::default()
    };
    let mut stage = Stage::with(&pool, settings);
    row(&mut stage, 40);
    // Lonely, and not very close to where the camera goes.
    let lonely = chunk(120, 0, 0);
    for at in neighbours(lonely) {
        stage.insert(at, Chunk::uniform(AIR));
    }
    stage.insert(lonely, rough());
    stage.settle();
    assert!(!stage.surfaces.is_shown(lonely));
    stage.camera = voxel([100 * 32, 0, 0]);
    stage.settle();
    assert!(stage.surfaces.is_shown(lonely));
}

#[test]
fn a_chunk_that_has_no_room_and_no_neighbour_any_more_is_gone() {
    let pool = JobPool::new(2, 1000).unwrap();
    let settings = Settings {
        memory: ROUGH / 2,
        ..Settings::default()
    };
    let mut stage = Stage::with(&pool, settings);
    bumpy_row(&mut stage, 1, 0);
    let own = chunk(0, 0, 0);
    stage.settle();
    assert!(stage.surfaces.is_shown(own));
    stage.remove(chunk(0, 1, 0));
    stage.insert(own, rough());
    // While that is being made, it goes on changing.
    let mut material = 0;
    while stage.surfaces.is_shown(own) {
        material = material % 7 + 1;
        stage.edit(|edit| {
            edit.set(voxel([5, 5, 5]), MaterialId(material)).unwrap();
        });
        stage.frame();
        std::thread::yield_now();
    }
    stage.settle();
    assert!(!stage.surfaces.is_shown(own));
    assert_eq!(stage.renderer.inner.meshes(), 0);
    // Less of it fits again, as soon as everything around it is known.
    stage.insert(own, Chunk::uniform(STONE));
    stage.insert(chunk(0, 1, 0), Chunk::uniform(AIR));
    stage.settle();
    assert!(stage.surfaces.is_shown(own));
    stage.check_complete();
}

#[test]
fn chunks_that_get_more_detail_at_once_can_push_each_other_out() {
    let pool = JobPool::new(4, 1000).unwrap();
    for limit_of_the_renderer in [false, true] {
        let mut stage = Stage::new(&pool);
        bumpy_row(&mut stage, 12, 2);
        stage.camera = voxel([-30 * 32, 0, 0]);
        stage.settle();
        assert_eq!(stage.surfaces.shown().len(), 12);
        // Enough for all of them as they are, but not for more detail everywhere.
        let limit = stage.renderer.used + 300_000;
        if limit_of_the_renderer {
            stage.renderer.capacity = limit;
        } else {
            let settings = Settings {
                memory: limit,
                ..Settings::default()
            };
            let grid = std::mem::replace(
                &mut stage.grid,
                Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED)),
            );
            stage = Stage::with(&pool, settings);
            stage.camera = voxel([-30 * 32, 0, 0]);
            stage.note(Applied {
                entered: grid.positions().collect(),
                ..nothing()
            });
            stage.grid = grid;
            stage.settle();
        }
        stage.camera = voxel([0; 3]);
        for _ in 0..10 {
            stage.frame();
            // All of them are finished before the next frame.
            std::thread::sleep(Duration::from_millis(30));
        }
        stage.settle();
        assert!(stage.surfaces.stats().left_out > 0);
        assert!(stage.renderer.used <= limit);
        // The closest one has all of its detail.
        let around = Around::of(&stage.grid, chunk(0, 0, 0)).unwrap();
        let expected = stage.mesher.mesh(&around, Detail::FULL);
        let shown = stage.surfaces.shown().iter();
        let closest = shown.min_by_key(|at| at.chunk.x()).unwrap();
        assert_eq!(closest.chunk, chunk(0, 0, 0).pos);
        assert!(**stage.mesh(closest.mesh) == expected);
    }
}

#[test]
fn a_round_that_does_not_fit_beside_the_old_surfaces_ends_well() {
    let pool = JobPool::new(3, 1000).unwrap();
    let settings = Settings {
        memory: 100 * ROUGH,
        ..Settings::default()
    };
    let mut stage = Stage::with(&pool, settings);
    // Many more than can be in the making at once.
    row(&mut stage, 90);
    stage.settle();
    assert_eq!(stage.surfaces.shown().len(), 90);
    stage.edit(|edit| {
        for x in 0..90 {
            edit.set(voxel([x * 32 + 5, 5, 5]), MaterialId(7)).unwrap();
        }
    });
    // Those far away make room, and the closest ones never disappear.
    while stage.surfaces.stats().rounds == 0 {
        stage.frame();
        let shown = stage.surfaces.shown().iter();
        let close = shown.filter(|at| at.chunk.x() < 40).count();
        assert_eq!(close, 40);
        std::thread::yield_now();
    }
    stage.settle();
    assert_eq!(stage.surfaces.stats().rounds, 1);
    assert_eq!(stage.surfaces.shown().len(), 90);
    stage.check_complete();
}

#[test]
fn a_new_chunk_appears_even_beside_one_that_never_stops_changing() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut stage = Stage::new(&pool);
    bumpy_row(&mut stage, 1, 0);
    stage.settle();
    let (old, new) = (chunk(0, 0, 0), chunk(1, 0, 0));
    assert!(stage.surfaces.is_shown(old) && !stage.surfaces.is_shown(new));
    let start = Instant::now();
    let mut material = 0;
    while !stage.surfaces.is_shown(new) {
        assert!(start.elapsed() < Duration::from_secs(5), "it never appears");
        material = material % 7 + 1;
        stage.edit(|edit| {
            edit.set(voxel([5, 5, 5]), MaterialId(material)).unwrap();
        });
        // Now everything around the new one is known.
        if material == 7 && !stage.grid.positions().any(|at| at == chunk(2, 0, 0)) {
            for at in neighbours(new).filter(|at| *at != old) {
                stage.insert(at, Chunk::uniform(AIR));
            }
        }
        stage.frame();
    }
}
