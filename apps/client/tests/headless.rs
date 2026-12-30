//! The whole client, drawing to a renderer that only checks what it gets.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process, slice,
    sync::{Arc, LazyLock},
    thread,
    time::{Duration, Instant},
};

use client::{
    Button, Client, Hold, Input,
    game::{Game, Settings},
    inspector::{self, Line},
    reload::Watcher,
    sandbox::FLYING,
    scene::SITES,
    tools::Size,
    world::{Opened, Start},
};
use glam::{DVec3, dvec3};
use hs_core::{
    pos::{ChunkPos, InSpace, MicroPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_mod::{
    Content, Source,
    worldgen::{self, Worldgen},
};
use hs_net::memory::Link;
use hs_render::{Color, Drawn, Frame, Mesh, Overlay};
use hs_render_headless::Headless;
use hs_render_vk::Stats;
use hs_server::{ModStatus, Unmade};
use hs_sim::movement::STEP;
use hs_world::{chunk::Solid, material::MaterialId};

const SEED: Seed = Seed(0);
const STONE: &str = "sandbox:stone";
const SIZE: [u32; 2] = [1280, 720];
/// Straight down.
const DOWN: f32 = -std::f32::consts::FRAC_PI_2;

fn folder(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

/// The mods that the client loads when it is started normally.
static SANDBOX: LazyLock<PathBuf> = LazyLock::new(|| {
    let mods = folder("../../mods");
    xtask::build_mods(&mods).unwrap();
    mods
});

fn sandbox() -> Content {
    Content::load(slice::from_ref(&*SANDBOX)).unwrap()
}

/// The same, and two mods that want stone to have other colours.
fn with_other_stones() -> Opened {
    open(&[folder("tests/mods"), SANDBOX.clone()])
}

/// A new world with these mods, which is gone in the end.
fn open(mods: &[PathBuf]) -> Opened {
    Opened::new(&Start {
        mods: mods.to_vec(),
        seed: Some(SEED),
        ..Start::default()
    })
    .unwrap()
}

fn stone() -> MaterialId {
    sandbox().find(STONE).unwrap()
}

struct Tester {
    client: Client,
    renderer: Headless,
    /// When the last picture in real time was drawn.
    last: Instant,
}

impl Tester {
    /// Sees almost nothing of the world.
    fn new() -> Self {
        Self::with_view(1, 1)
    }

    fn with_view(radius: u8, height: u8) -> Self {
        Self::with(Settings {
            threads: 2,
            radius,
            height,
            ..Settings::default()
        })
    }

    fn with(settings: Settings) -> Self {
        Self::playing(open(slice::from_ref(&*SANDBOX)), settings)
    }

    fn playing(opened: Opened, settings: Settings) -> Self {
        Self {
            client: Client::new(Game::start(opened, settings).unwrap()),
            renderer: Headless::new(SIZE),
            last: Instant::now(),
        }
    }

    /// Draws frames in real time, because the server runs at its own pace.
    fn play_until(&mut self, what: &str, done: impl Fn(&Client) -> bool) {
        let start = Instant::now();
        while !done(&self.client) {
            assert!(start.elapsed() < Duration::from_secs(60), "never: {what}");
            self.live();
        }
    }

    /// Waits until the server knows everything that has happened until now.
    fn let_server_catch_up(&mut self) {
        let since = Instant::now();
        self.play_until("the server knows it", |client| {
            let unconfirmed = client.game().unconfirmed() as f64 * STEP;
            unconfirmed + 0.1 < since.elapsed().as_secs_f64()
        });
    }

    /// Draws one frame in real time.
    fn live(&mut self) {
        thread::sleep(Duration::from_millis(3));
        let now = Instant::now();
        let seconds = (now - self.last).as_secs_f64();
        self.last = now;
        let drawn = (self.client).frame(seconds, SIZE, 1.0, &mut self.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
    }

    fn live_for(&mut self, seconds: f64) {
        let start = Instant::now();
        while start.elapsed().as_secs_f64() < seconds {
            self.live();
        }
    }

    /// Waits until the player has been standing on the ground for a moment. In the air above
    /// unknown chunks, they do not fall either.
    fn land(&mut self) {
        let start = Instant::now();
        let mut since = Instant::now();
        while since.elapsed() < Duration::from_millis(100) {
            assert!(start.elapsed() < Duration::from_secs(60), "they never land");
            self.live();
            let game = self.client.game();
            let stands = game.player().is_some_and(|player| {
                let below = voxel(player.body().at - DVec3::Y * 0.01);
                player.body().on_ground && game.grid().cell(below).is_some()
            });
            if !stands {
                since = Instant::now();
            }
        }
    }

    /// Goes where anybody can come back to, in contrast to where the world begins.
    fn go_to_first_site(&mut self) {
        let (_, [x, _, z]) = SITES[0];
        self.client.input(Input::Go(0));
        self.play_until("they are there", |client| {
            let player = client.game().player();
            player.is_some_and(|player| {
                let at = player.voxel().pos;
                [at.x(), at.z()] == [x, z]
            })
        });
        self.land();
    }

    fn hold(&mut self, key: Hold, on: bool) {
        self.client.input(Input::Hold(key, on));
    }

    fn click(&mut self, button: Button) {
        self.client.input(Input::Button(button, true));
        self.client.input(Input::Button(button, false));
    }

    /// Lets the game have the mouse.
    fn capture(&mut self) {
        self.client.input(BESIDE_THE_OVERLAY);
        self.frame();
        self.click(Button::Left);
        assert!(self.client.captured());
    }

    /// Looks at this point from wherever the player is, and clicks.
    fn click_at(&mut self, at: DVec3, button: Button) {
        let to = (at - self.client.view.eyes.pos).normalize();
        let look = &mut self.client.view.look;
        look.pitch = to.y.asin() as f32;
        look.yaw = to.x.atan2(-to.z) as f32;
        self.click(button);
        self.live();
    }

    /// Flies up, builds a pillar right below, and goes back far enough to see its side. Returns
    /// the middle of each voxel. The first one is where the player stood.
    fn build_pillar(&mut self, materials: [MaterialId; 3]) -> [DVec3; 3] {
        let start = self.feet();
        let fly = |game: &mut Self, key, done: &dyn Fn(DVec3) -> bool| {
            // A server without enough time moves them back a little.
            for attempt in 0.. {
                assert!(attempt < 10, "they are always moved back");
                game.hold(key, true);
                game.play_until("they fly there", |client| done(feet(client) - start));
                game.hold(key, false);
                game.play_until("they stop", |client| client.view.moving == 0.0);
                game.let_server_catch_up();
                if done(game.feet() - start) {
                    break;
                }
            }
        };
        self.client.fly(Some(3.0));
        self.client.view.look.pitch = DOWN;
        let places = [0.5, 1.5, 2.5].map(|up| start.with_y(start.y.floor() + up));
        for (below, (material, at)) in (1..).zip(materials.into_iter().zip(places)) {
            fly(self, Hold::Jump, &|way| way.y > f64::from(below) + 0.1);
            self.client.view.material = material;
            self.click(Button::Right);
            // The next one goes on top of it.
            self.play_until("the block is there", |client| {
                material_at(client, at) == material
            });
        }
        fly(self, Hold::Back, &|way| way.z > 2.5);
        fly(self, Hold::Crouch, &|way| way.y < 1.2);
        assert_eq!(places.map(|at| self.material(at)), materials);
        places
    }

    fn material(&self, at: DVec3) -> MaterialId {
        material_at(&self.client, at)
    }

    /// Waits until the server has sent every chunk in view, and all of them are shown.
    fn arrive(&mut self) {
        let view = |client: &Client| -> BTreeSet<ChunkPos> {
            let center = center(client);
            let settings = client.game().settings();
            let (radius, height) = (i64::from(settings.radius), i64::from(settings.height));
            let along = |center: i64, reach: i64| center - reach..=center + reach;
            let all = along(center.y(), height).flat_map(move |y| {
                along(center.z(), radius)
                    .flat_map(move |z| along(center.x(), radius).map(move |x| [x, y, z]))
            });
            // Nothing is beyond the edge of the world.
            all.filter_map(|[x, y, z]| ChunkPos::new(x, y, z).ok())
                .collect()
        };
        self.play_until("everything is there", |client| {
            // Right after a long way, there are old chunks while some of the new ones are missing.
            let loaded = client.game().grid().positions().map(|at| at.pos);
            client.game().surfaces().is_quiet() && loaded.collect::<BTreeSet<_>>() == view(client)
        });
        // The outermost chunks have to wait for others.
        let game = self.client.game();
        for at in game.grid().positions() {
            let known = hs_render::Around::of(game.grid(), at).is_some();
            assert!(!known || game.surfaces().is_shown(at), "{at} is missing");
        }
    }

    /// The meshes on the screen, by their place.
    fn meshes(&self) -> BTreeMap<ChunkPos, Mesh> {
        let shown = self.client.game().surfaces().shown().iter();
        let mesh = |id| Mesh::clone(self.renderer.mesh(id).unwrap());
        shown.map(|at| (at.chunk, mesh(at.mesh))).collect()
    }

    fn fact(&self, name: &str) -> Option<String> {
        let facts = self.client.view.facts();
        facts
            .into_iter()
            .find(|(n, _)| *n == name)
            .map(|(_, value)| value)
    }

    fn frame(&mut self) -> &Frame {
        let drawn = self.client.frame(STEP, SIZE, 1.0, &mut self.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
        self.renderer.last().unwrap()
    }

    fn feet(&self) -> DVec3 {
        feet(&self.client)
    }
}

fn material_at(client: &Client, at: DVec3) -> MaterialId {
    let cell = client.game().grid().cell(voxel(at));
    cell.expect("it is loaded").solid.material()
}

fn feet(client: &Client) -> DVec3 {
    let player = client.game().player();
    player.expect("the server has said where").body().at
}

fn here<T>(pos: T) -> InSpace<T> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos,
    }
}

fn voxel(at: DVec3) -> InSpace<VoxelPos> {
    let [x, y, z] = at.floor().to_array().map(|n| n as i64);
    here(VoxelPos::new(x, y, z).unwrap())
}

/// The chunk that the server puts in the middle of what it sends.
fn center(client: &Client) -> ChunkPos {
    let player = client.game().player();
    player.map_or(ChunkPos::MIN, |player| player.voxel().pos.chunk())
}

/// What the generator would put there, if nobody had changed it.
fn untouched(at: DVec3) -> MaterialId {
    static WORLDGEN: LazyLock<Worldgen> = LazyLock::new(|| worldgen(&Arc::new(sandbox())));
    let pos = voxel(at).pos;
    let chunk = WORLDGEN.chunk(pos.chunk()).unwrap();
    chunk.cell(pos.local()).solid.material()
}

fn worldgen(content: &Arc<Content>) -> Worldgen {
    Worldgen::load(content, SEED, worldgen::Settings::default()).unwrap()
}

#[test]
fn the_overlay_is_there_from_the_start() {
    let mut game = Tester::new();
    let frame = game.frame();
    let at = frame.camera.at.voxel;
    // Until the server has said where the player is.
    assert_eq!([at.x(), at.y(), at.z()], SITES[0].1);
    let dirt = sandbox().find("sandbox:dirt").unwrap();
    assert_eq!(game.client.view.material, dirt, "the first solid one");
    let green = Color([106, 150, 74]);
    let grass = sandbox().find("sandbox:grass").unwrap();
    assert_eq!(game.renderer.materials()[usize::from(grass.0)], green);
    assert_eq!(game.renderer.materials().len(), 9);
    // `egui` measures new windows for one frame before it shows them.
    let frame = game.frame();
    assert!(!frame.overlay.parts.is_empty());
    // Something of the overlay is inside the picture.
    let corner = frame.overlay.vertices[0].pos;
    assert!(corner[0] < 1280.0 && corner[1] < 720.0, "{corner:?}");
}

#[test]
fn the_overlay_can_be_hidden_and_shown_again() {
    let mut game = Tester::new();
    game.frame();
    let size = |game: &mut Tester| game.frame().overlay.vertices.len();
    game.frame();
    let whole = size(&mut game);
    game.client.input(Input::ToggleOverlay);
    let frame = game.frame();
    // Only the cross is left, exactly in the middle.
    let places = || frame.overlay.vertices.iter().map(|vertex| vertex.pos);
    for (axis, middle) in [(0, 640.0), (1, 360.0)] {
        let low = places().map(|pos| pos[axis]).fold(f32::MAX, f32::min);
        let high = places().map(|pos| pos[axis]).fold(f32::MIN, f32::max);
        assert!((10.0..30.0).contains(&(high - low)), "{low} to {high}");
        assert!(((low + high) / 2.0 - middle).abs() < 1.0);
    }
    assert!(size(&mut game) < whole / 10);
    game.client.input(Input::ToggleOverlay);
    // Some numbers in it may have become longer or shorter.
    assert!(size(&mut game).abs_diff(whole) < whole / 10);
}

#[test]
fn text_follows_the_scale_of_the_system() {
    let height = |scale: f32| {
        let mut game = Tester::new();
        for _ in 0..3 {
            let drawn = game.client.frame(STEP, SIZE, scale, &mut game.renderer);
            assert_eq!(drawn.unwrap(), Drawn::Shown);
        }
        let vertices = &game.renderer.last().unwrap().overlay.vertices;
        // Without the cross.
        let places = vertices.iter().map(|vertex| vertex.pos[0]);
        places.filter(|x| *x < 600.0).fold(0.0, f32::max)
    };
    let (small, large) = (height(1.0), height(1.5));
    assert!((large / small - 1.5).abs() < 0.1, "{small} and {large}");
}

#[test]
fn a_player_walks_through_the_real_terrain() {
    let mut game = Tester::new();
    game.land();
    let start = game.feet();
    assert!(start.y < 60.0, "they never fell");
    for (key, way) in [
        (Hold::Forward, dvec3(0.0, 0.0, -1.0)),
        (Hold::Right, dvec3(1.0, 0.0, 0.0)),
        (Hold::Back, dvec3(0.0, 0.0, 1.0)),
        (Hold::Left, dvec3(-1.0, 0.0, 0.0)),
    ] {
        let before = game.feet();
        game.hold(key, true);
        game.play_until("they walk", |client| (feet(client) - before).dot(way) > 4.0);
        game.hold(key, false);
        let after = game.feet() - before;
        assert!(after.with_y(0.0).reject_from(way).length() < 0.5, "{after}");
        game.play_until("they stop", |client| client.view.moving == 0.0);
        // On the ground: right below their feet, there is something.
        let feet = game.feet();
        let below = |x: f64, z: f64| game.material(feet + dvec3(x, -0.01, z)) != MaterialId::AIR;
        let edges = [-0.3, 0.3];
        assert!(edges.iter().any(|x| edges.iter().any(|z| below(*x, *z))));
        assert!(game.fact("Speed").unwrap().starts_with("0.00 m/s"));
    }
}

/// A copy of the sandbox without its code, which can be edited while it runs.
struct Edited(PathBuf);

impl Edited {
    fn new(name: &str) -> Self {
        let name = format!("{name}-{}", process::id());
        let new = Self(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name));
        // An older process with the same number may have crashed.
        let _ = fs::remove_dir_all(&new.0);
        fs::create_dir_all(new.0.join("sandbox/data")).unwrap();
        for file in ["mod.toml", MATERIALS, PLAYER, WORLD] {
            new.write(file, new.original(file));
        }
        new
    }

    /// Puts another mod next to it that makes land as well.
    fn add_lands(&self) {
        let mods = folder("../../sdk/tests/mods");
        xtask::build_mods(&mods).unwrap();
        // As a whole, as every file.
        let new = self.0.with_extension("lands");
        fs::create_dir_all(new.join("data")).unwrap();
        for file in ["mod.toml", "data/lands.toml", WORLD] {
            fs::copy(mods.join("lands").join(file), new.join(file)).unwrap();
        }
        fs::rename(new, self.0.join("lands")).unwrap();
    }

    fn original(&self, file: &str) -> Vec<u8> {
        fs::read(SANDBOX.join("sandbox").join(file)).unwrap()
    }

    /// As a whole, so that nobody can read half of it.
    fn write(&self, file: &str, content: impl AsRef<[u8]>) {
        let new = self.0.with_extension("new");
        fs::write(&new, content).unwrap();
        fs::rename(new, self.0.join("sandbox").join(file)).unwrap();
    }
}

impl Drop for Edited {
    fn drop(&mut self) {
        // Only temporary files.
        _ = fs::remove_dir_all(&self.0);
    }
}

const MATERIALS: &str = "data/materials.toml";
const PLAYER: &str = "data/player.toml";
const WORLD: &str = "world.wasm";

#[test]
fn mods_can_be_edited_while_the_game_runs() {
    const NEW: &str = "data/new.toml";
    let mods = Edited::new("edited");
    let opened = open(slice::from_ref(&mods.0));
    let settings = Settings {
        threads: 2,
        radius: 1,
        height: 1,
        ..Settings::default()
    };
    let mut game = Tester::playing(opened, settings);
    game.land();
    game.capture();
    let gravel = sandbox().find("sandbox:gravel").unwrap();
    let air = MaterialId::AIR;
    // Without code, the upper one stays where it is.
    let [ground, low, high] = game.build_pillar([stone(), gravel, gravel]);
    game.click_at(low, Button::Left);
    game.live_for(0.5);
    assert_eq!([low, high].map(|at| game.material(at)), [air, gravel]);

    let text = String::from_utf8(mods.original(MATERIALS)).unwrap();
    mods.write(MATERIALS, text.replace("#a09687", "#ff0000"));
    let color = |client: &Client| client.view.content.color(gravel);
    game.play_until("gravel is red", |client| color(client) == Some([255, 0, 0]));
    assert_eq!(
        game.renderer.materials()[usize::from(gravel.0)],
        Color([255, 0, 0])
    );

    mods.write(NEW, "[material.amber]\ncolor = \"#ffaa00\"");
    let find = |client: &Client, name| client.view.content.find(name);
    game.play_until("there is amber", |client| {
        find(client, "sandbox:amber").is_some()
    });
    let amber = find(&game.client, "sandbox:amber").unwrap();
    assert_eq!(
        find(&game.client, "sandbox:gravel"),
        Some(gravel),
        "the number is the same"
    );
    game.client.view.material = amber;
    game.click_at(ground + DVec3::Y * 0.5, Button::Right);
    game.live_for(0.5);
    assert_eq!([low, high].map(|at| game.material(at)), [amber, gravel]);

    // From now on, gravel falls.
    mods.write("server.wasm", mods.original("server.wasm"));
    let before = game.client.view.content.clone();
    let is_new = |client: &Client| !Arc::ptr_eq(&client.view.content, &before);
    game.play_until("there is code", is_new);
    let falls = |game: &mut Tester| {
        assert_eq!(game.material(high), gravel);
        game.click_at(low, Button::Left);
        game.play_until("it falls", |client| {
            let grid = client.game().grid();
            let now = [low, high].map(|at| grid.cell(voxel(at)).unwrap().solid.material());
            now == [gravel, air]
        });
    };
    falls(&mut game);

    // The player is there already, and jumps higher from now on.
    let text = String::from_utf8(mods.original(PLAYER)).unwrap();
    mods.write(PLAYER, text.replace("jump_speed = 8.4", "jump_speed = 12"));
    game.play_until("they jump higher", |client| {
        let player = client.game().player().unwrap();
        player.abilities().jump_speed == 12.0
    });

    // Whatever is wrong, the game goes on, and says why it does so with the mods from before.
    let merged = b"[material.amber]\ncolor = \"#ffaa00\"\n[merge.material]\n\"sandbox:amber\" = \"sandbox:gravel\"";
    let nonsense: [(&str, &[u8], &str); 5] = [
        ("server.wasm", b"nonsense", "server.wasm"),
        (WORLD, b"nonsense", WORLD),
        (NEW, b"[material.amber]\ncolor = 1", "new.toml:2"),
        (NEW, merged, "`sandbox:amber` is now `sandbox:gravel`"),
        (PLAYER, b"[player]\nspeed = 5", "`reach` is missing"),
    ];
    // Without the overlay, there is only the cross.
    game.client.input(Input::ToggleOverlay);
    let drawn = |game: &mut Tester| {
        (0..3).for_each(|_| _ = game.frame());
        game.frame().overlay.vertices.len()
    };
    let cross = drawn(&mut game);
    for (file, content, why) in nonsense {
        let right = fs::read(mods.0.join("sandbox").join(file)).unwrap();
        mods.write(file, content);
        let before = game.client.view.content.clone();
        game.play_until(why, |client| {
            let mistake = client.view.mistake.as_ref();
            mistake.is_some_and(|mistake| mistake.contains(why))
        });
        assert!(Arc::ptr_eq(&game.client.view.content, &before));
        assert!(drawn(&mut game) > cross + 100, "nobody can see why");
        game.client.view.material = gravel;
        game.click_at(low + DVec3::Y * 0.5, Button::Right);
        falls(&mut game);
        mods.write(file, right);
        game.play_until("it is right again", |client| client.view.mistake.is_none());
        assert_eq!(drawn(&mut game), cross);
    }

    // A material that is gone stays where it is, in a colour that nobody can overlook.
    let place = low + DVec3::Y * 0.5;
    game.client.view.material = amber;
    game.click_at(place, Button::Right);
    game.play_until("there is amber again", |client| {
        let grid = client.game().grid();
        grid.cell(voxel(high)).unwrap().solid.material() == amber
    });
    mods.write(NEW, "");
    game.play_until("amber is missing", |client| {
        client.view.content.is_missing(amber)
    });
    assert_eq!(game.material(high), amber);
    let pink = game.renderer.materials()[usize::from(amber.0)];
    assert_eq!(pink, Color(Content::MISSING));
    let lines = inspector::lines(&game.client.view.content, amber);
    assert_eq!(lines[0], Line::About("no mod defines it any more".into()));
    assert_eq!(game.fact("Refused"), None);
    assert_eq!(game.fact("Game over"), None);
}

#[test]
fn a_mod_can_be_taken_out_of_a_world_and_put_back() {
    let place = Edited::new("away");
    let amber_mod = place.0.with_extension("amber");
    fs::create_dir_all(&amber_mod).unwrap();
    let manifest = "id = \"amber\"\nname = \"Amber\"\nversion = \"1.0.0\"";
    fs::write(amber_mod.join("mod.toml"), manifest).unwrap();
    fs::create_dir_all(amber_mod.join("data")).unwrap();
    let material = "[material.amber]\ncolor = \"#ffaa00\"";
    fs::write(amber_mod.join("data/materials.toml"), material).unwrap();
    let world = place.0.with_extension("world");
    let start = Start {
        mods: vec![place.0.clone()],
        world: Some(world.clone()),
        ..Start::default()
    };
    let play = |start: &Start| {
        let settings = Settings {
            threads: 2,
            radius: 1,
            height: 1,
            ..Settings::default()
        };
        Tester::playing(Opened::new(start).unwrap(), settings)
    };
    let install = || fs::rename(&amber_mod, place.0.join("amber")).unwrap();
    let find = |game: &Tester| game.client.view.content.find("amber:amber");
    let color = |game: &Tester, of: MaterialId| game.renderer.materials()[usize::from(of.0)];

    install();
    let mut game = play(&start);
    game.land();
    game.capture();
    let amber = find(&game).unwrap();
    assert_eq!(color(&game, amber), Color([255, 170, 0]));
    let [low, middle, high] = game.build_pillar([amber, stone(), amber]);
    let stood = game.feet();
    game.client.close().unwrap();

    fs::rename(place.0.join("amber"), &amber_mod).unwrap();
    let mut game = play(&Start {
        remove: vec!["amber".into()],
        ..start.clone()
    });
    game.arrive();
    // Still in the air, because they were flying.
    assert!(
        (game.feet() - stood).length() < 0.1,
        "{stood} {}",
        game.feet()
    );
    game.capture();
    assert_eq!(find(&game), None);
    assert!(game.client.view.content.is_missing(amber));
    assert_eq!(color(&game, amber), Color(Content::MISSING));
    let materials = [low, middle, high].map(|at| game.material(at));
    assert_eq!(materials, [amber, stone(), amber]);
    // It can be dug out and built on like everything else.
    game.click_at(high, Button::Left);
    game.play_until("it is gone", |client| {
        material_at(client, high) == MaterialId::AIR
    });
    game.client.view.material = stone();
    game.click_at(middle + DVec3::Y * 0.5, Button::Right);
    game.let_server_catch_up();
    assert_eq!(game.material(high), stone());
    assert_eq!(game.fact("Refused"), None);
    game.client.close().unwrap();

    install();
    let mut game = play(&Start {
        add: vec!["amber".into()],
        ..start
    });
    game.arrive();
    assert_eq!(find(&game), Some(amber), "it has another number");
    assert_eq!(color(&game, amber), Color([255, 170, 0]));
    let materials = [low, middle, high].map(|at| game.material(at));
    assert_eq!(materials, [amber, stone(), stone()]);
    game.client.close().unwrap();
    fs::remove_dir_all(world).unwrap();
}

#[test]
fn the_game_ends_and_says_why_if_the_world_cannot_be_written() {
    let mods = Edited::new("unwritten");
    let world = mods.0.with_extension("world");
    let start = Start {
        mods: vec![mods.0.clone()],
        world: Some(world.clone()),
        new_land: true,
        ..Start::default()
    };
    let settings = Settings {
        threads: 2,
        radius: 1,
        height: 1,
        ..Settings::default()
    };
    Game::start(Opened::new(&start).unwrap(), settings)
        .unwrap()
        .close()
        .unwrap();
    let mut game = Tester::playing(Opened::new(&start).unwrap(), settings);
    game.land();
    // Without the overlay, there is only the cross.
    game.client.input(Input::ToggleOverlay);
    let drawn = |game: &mut Tester| {
        (0..3).for_each(|_| _ = game.frame());
        let vertices = game.frame().overlay.vertices.iter();
        vertices.map(|vertex| vertex.pos).collect::<Vec<_>>()
    };
    let cross = drawn(&mut game);

    // The world does not get this one, because nobody has added it, until another one needs it.
    // Then it has to be copied before it gets new land, but something is in the way.
    fs::create_dir_all(world.join("before_new_land.unfinished/full")).unwrap();
    mods.add_lands();
    let manifest = String::from_utf8(mods.original("mod.toml")).unwrap();
    mods.write("mod.toml", format!("{manifest}[needs]\nlands = \"1\""));
    game.play_until("the game ends", |client| client.game().end().is_some());
    let end = drawn(&mut game);
    assert!(end.len() > cross.len() + 100, "nobody can see why");
    assert!(!end.contains(&cross[0]), "the cross covers it");
    let why = game.fact("Game over").unwrap();
    assert!(why.starts_with("the world cannot be saved"), "{why}");
    let message = game.client.close().unwrap_err();
    assert!(message.contains("the world cannot be saved"), "{message}");
    assert!(
        message.contains("Everything up to the last save"),
        "{message}"
    );
    fs::remove_dir_all(world).unwrap();
}

#[test]
fn the_land_changes_while_the_game_runs() {
    let mods = Edited::new("land");
    let opened = open(slice::from_ref(&mods.0));
    let settings = Settings {
        threads: 2,
        radius: 1,
        height: 1,
        ..Settings::default()
    };
    let mut game = Tester::playing(opened, settings);
    game.land();
    game.capture();
    // Everything that nobody has changed is what the mods make.
    let differs = |client: &Client, worldgen: &Worldgen| {
        let grid = client.game().grid();
        let mut all: Vec<_> = grid.positions().collect();
        all.retain(|at| *grid.chunk(*at).unwrap() != worldgen.chunk(at.pos).unwrap());
        all
    };
    let before = game.client.view.content.clone();
    let old = worldgen(&before);
    game.arrive();
    assert_eq!(differs(&game.client, &old), []);
    let pillar = game.build_pillar([stone(); 3]);
    let changed: BTreeSet<_> = pillar.map(|at| here(voxel(at).pos.chunk())).into();

    mods.add_lands();
    let content = Content::load(slice::from_ref(&mods.0)).unwrap();
    let new = worldgen(&Arc::new(content.after(&before).unwrap()));
    game.play_until("there is new land", |client| {
        let rest = differs(client, &new);
        !rest.is_empty() && rest.iter().all(|at| changed.contains(at))
    });
    assert_eq!(pillar.map(|at| game.material(at)), [stone(); 3]);
    assert!(!differs(&game.client, &old).is_empty());
    assert_eq!(game.client.view.mistake, None);
    assert_eq!(game.fact("Missing"), None);
}

#[test]
fn the_overlay_says_what_is_missing_in_the_world() {
    let mut game = Tester::new();
    game.land();
    assert_eq!(game.fact("Missing"), None);
    game.client.view.unmade = Unmade {
        count: 12,
        last: Some("sandbox: `ground` gave up: no\nmore".into()),
    };
    assert_eq!(game.fact("Missing").as_deref(), Some("12 chunks"));
    assert_eq!(
        game.fact("").as_deref(),
        Some("sandbox: `ground` gave up: no")
    );
}

#[test]
fn every_mistake_is_reported_once() {
    let mods = Edited::new("mistakes");
    let loaded = open(slice::from_ref(&mods.0)).loaded;
    let watcher = Watcher::new(&loaded, ["sandbox:blast".parse().unwrap()].into());
    let next = || {
        let start = Instant::now();
        loop {
            if let Some(new) = watcher.poll() {
                return new.map(drop).unwrap_err();
            }
            assert!(start.elapsed() < Duration::from_secs(60), "nothing happens");
            thread::sleep(Duration::from_millis(10));
        }
    };
    mods.write(MATERIALS, "nonsense");
    let mistake = next();
    assert!(mistake.contains("materials.toml:1"), "{mistake}");
    // Long enough to look at the files several times.
    thread::sleep(Duration::from_secs(2));
    assert!(watcher.poll().is_none());

    // The code has a command that the game has as well.
    mods.write("server.wasm", mods.original("server.wasm"));
    next();
    mods.write(MATERIALS, mods.original(MATERIALS));
    let mistake = next();
    assert!(mistake.contains("sandbox:blast"), "{mistake}");
}

#[test]
fn gravel_that_a_player_places_in_the_air_lands() {
    let mut game = Tester::new();
    game.land();
    game.capture();
    let gravel = sandbox().find("sandbox:gravel").unwrap();
    let [_, _, high] = game.build_pillar([stone(); 3]);
    game.client.view.material = gravel;
    // Beside the pillar, with nothing below it.
    let placed = high + DVec3::Z;
    let mut landed = placed;
    while game.material(landed - DVec3::Y) == MaterialId::AIR {
        landed -= DVec3::Y;
    }
    assert_ne!(placed, landed);
    game.click_at(high + DVec3::Z * 0.5, Button::Right);
    game.play_until("it lands", |client| {
        let grid = client.game().grid();
        let now = [placed, landed].map(|at| grid.cell(voxel(at)).unwrap().solid.material());
        now == [MaterialId::AIR, gravel]
    });
    game.live_for(0.3);
    assert_eq!(game.material(landed), gravel);
    assert_eq!(game.fact("Refused"), None);
}

#[test]
fn the_overlay_lists_all_mods_and_what_is_wrong_with_them() {
    let mut game = Tester::playing(with_other_stones(), Settings::default());
    game.frame();
    let normal = game.client.view.mods();
    let lines: Vec<_> = normal.lines().collect();
    assert_eq!(
        lines[1..],
        ["bright_stone: only data", "dark_stone: only data"]
    );
    assert!(lines[0].starts_with("sandbox: ") && lines[0].ends_with(" ms per tick"));

    let status = |failures, last: Option<&str>, off: &[&str]| ModStatus {
        id: "sandbox".to_owned(),
        time: Duration::from_micros(1_500),
        failures,
        last: last.map(str::to_owned),
        off: off.iter().map(|name| (*name).to_owned()).collect(),
    };
    let mut show = |status| {
        game.client.view.mods = vec![status];
        let shown = game.client.view.mods();
        let (about, _) = shown.split_once("\nbright_stone").unwrap();
        about.to_owned()
    };
    assert_eq!(
        show(status(1, Some("fall: no\nmore"), &[])),
        "sandbox: 1.50 ms per tick, failed once\n  fall: no"
    );
    assert_eq!(
        show(status(12, Some("fall: no"), &["fall", "blast"])),
        "sandbox: 1.50 ms per tick, failed 12 times\n  fall: no\n  switched off: fall, blast"
    );
    let long = show(status(1, Some(&"ä".repeat(1_000)), &[]));
    assert!(long.ends_with("ää...") && long.chars().count() < 130);
}

#[test]
fn a_player_digs_a_tunnel_and_builds_a_pillar_in_it() {
    let mut game = Tester::new();
    game.go_to_first_site();
    game.capture();
    game.client.view.material = stone();
    let start = game.feet();

    // Straight down.
    game.client.view.look.pitch = DOWN;
    game.client.input(Input::Button(Button::Left, true));
    game.play_until("they dig a shaft", |client| feet(client).y < start.y - 5.0);
    // And from there forward, always deeper.
    game.hold(Hold::Forward, true);
    for pitch in [0.0, -0.4, -0.8].into_iter().cycle() {
        game.client.view.look.pitch = pitch;
        game.live_for(0.25);
        if game.feet().z < start.z - 6.0 {
            break;
        }
        assert!(game.last.elapsed().as_secs() < 60);
    }
    game.client.input(Input::Button(Button::Left, false));
    game.hold(Hold::Forward, false);
    game.live_for(0.5);
    let end = game.feet();
    assert!(end.y < start.y - 4.0, "{end} is not in the ground");
    for up in [0.5, 1.5] {
        let at = end + DVec3::Y * up;
        assert_ne!(untouched(at), MaterialId::AIR, "it was a cave");
        assert_eq!(game.material(at), MaterialId::AIR);
    }

    // Back to the shaft, and up again on a pillar.
    game.go_to_first_site();
    let bottom = game.feet();
    assert!(bottom.y < start.y - 4.0, "the shaft is gone");
    game.client.view.look.pitch = DOWN;
    game.hold(Hold::Jump, true);
    game.client.input(Input::Button(Button::Right, true));
    game.play_until("they build a pillar", |client| {
        feet(client).y > start.y + 2.0
    });
    game.client.input(Input::Button(Button::Right, false));
    game.hold(Hold::Jump, false);
    game.land();
    let top = game.feet();
    assert!(top.y > start.y + 0.5, "{top} is not above the ground");
    for up in 0..5 {
        let at = bottom + DVec3::Y * (f64::from(up) + 0.5);
        assert_eq!(game.material(at), stone());
    }
    // Nothing of it was only a guess.
    game.live_for(0.5);
    assert_eq!(game.feet(), top);
    assert_eq!(game.fact("Refused"), None);
}

/// Nothing stops them, neither on their own screen nor on the server.
#[test]
fn a_player_can_plant_a_bush_around_themselves_and_walk_through_it() {
    // A server that hears nothing of somebody for too long corrects them, but not every time.
    let is_corrected = |_| is_corrected_while_walking_through_a_bush();
    assert!(!(0..5).all(is_corrected), "they always are");
}

fn is_corrected_while_walking_through_a_bush() -> bool {
    let bush = sandbox().find("sandbox:bush").unwrap();
    let mut game = Tester::with(Settings {
        link: Link {
            delay: Duration::from_millis(60),
            ..Link::default()
        },
        threads: 2,
        radius: 1,
        height: 1,
    });
    game.land();
    game.capture();
    let start = game.feet();
    // They fell as soon as the server knew the ground, and their screen only heard of it later.
    let corrections = game.client.view.corrections;
    // The ground may consist of microvoxels here, so exactly at the feet.
    let around = |client: &Client| {
        let at = start + DVec3::Y * 0.01;
        let [x, y, z] = ((at - at.floor()) * 16.0).to_array().map(|n| n as u8);
        match client.game().grid().cell(voxel(at)).unwrap().solid {
            Solid::Whole(material) => material,
            Solid::Refined { brick, .. } => brick.get(MicroPos::new(x, y, z).unwrap()),
        }
    };
    game.client.view.look.pitch = DOWN;
    // They would be stuck in stone.
    game.click(Button::Right);
    game.live();
    assert_eq!(around(&game.client), MaterialId::AIR);
    game.client.view.material = bush;
    game.click(Button::Right);
    game.live();
    assert_eq!(around(&game.client), bush, "nothing was placed");
    game.live_for(0.5);
    assert_eq!(game.client.view.corrections, corrections);

    // Out of it, and through it from one side to the other.
    game.client.view.look.pitch = 0.0;
    for (key, way) in [(Hold::Forward, -1.0), (Hold::Back, 1.0)] {
        game.hold(key, true);
        game.play_until("they walk", |client| (feet(client).z - start.z) * way > 1.5);
        game.hold(key, false);
    }
    assert!((game.feet().x - start.x).abs() < 0.1);
    game.live_for(0.5);
    assert_eq!(around(&game.client), bush);
    assert_eq!(game.fact("Refused"), None);
    game.client.view.corrections != corrections
}

#[test]
fn the_inspector_says_who_won_and_why() {
    let content = with_other_stones().loaded.content;
    let stone = content.find(STONE).unwrap();
    let shown = |path: &str| folder(path).to_string_lossy().replace('\\', "/");
    let value = |field: &str, value: &str| Line::Value(field.into(), value.into());
    let bright = shown("tests/mods/bright_stone/data/stone.toml");
    let dark = shown("tests/mods/dark_stone/data/stone.toml");
    let first = shown("../../mods/sandbox/data/materials.toml");
    let expected = [
        value("bright_stone:hardness", "7.5"),
        Line::About(format!("from `bright_stone`, {bright}:8")),
        value("color", "\"#303034\""),
        Line::About(format!("from `dark_stone`, {dark}:2")),
        Line::About(format!(
            "instead of \"#d0d0d8\" from `bright_stone`, {bright}:7. `dark_stone` loads after \
             `bright_stone`, because of the order of their IDs"
        )),
        Line::About(format!(
            "instead of \"#808084\" from `sandbox`, {first}:8. `dark_stone` loads after \
             `sandbox`, because it uses `sandbox`"
        )),
        value("solid", "true"),
        Line::About("a default of the engine".into()),
    ];
    assert_eq!(inspector::lines(&content, stone), expected);
    let dirt = inspector::lines(&content, content.find("sandbox:dirt").unwrap());
    let default = Line::About(format!("a default from `bright_stone`, {bright}:4"));
    assert_eq!(dirt[..2], [value("bright_stone:hardness", "1.0"), default]);
}

#[test]
fn the_inspector_explains_merged_materials() {
    let source = |id: &str, uses: &str, data: &str| Source {
        folder: id.into(),
        files: [
            (
                "mod.toml".into(),
                format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{uses}"),
            ),
            ("data/x.toml".into(), data.into()),
        ]
        .into(),
        ..Source::default()
    };
    let color = "[material]\ncopper.color = \"#ff8040\"";
    let tools = "[property.material]\nlevel = { type = \"integer\" }\n[material.copper]\n\
                 color = \"#ff8050\"\n\"tools:level\" = 3";
    let pack = "[merge.material]\n\"tools:copper\" = \"base:copper\"";
    let content = Content::resolve(vec![
        source("base", "", color),
        source("tools", "", tools),
        source("pack", "[needs]\nbase = \"1\"\ntools = \"1\"", pack),
    ]);
    let content = content.unwrap();
    let about = |text: &str| Line::About(text.into());
    let value = |field: &str, value: &str| Line::Value(field.into(), value.into());
    let expected = [
        about("`tools:copper` is the same, because of `pack`, pack/data/x.toml:2"),
        value("color", "\"#ff8040\""),
        about("from `base`, base/data/x.toml:2"),
        about(
            "instead of \"#ff8050\" from `tools`, tools/data/x.toml:4, because that was about \
             `tools:copper`",
        ),
        value("solid", "true"),
        about("a default of the engine"),
        value("tools:level", "3"),
        about("from `tools`, tools/data/x.toml:5, about `tools:copper`"),
    ];
    let copper = content.find("tools:copper").unwrap();
    assert_eq!(inspector::lines(&content, copper), expected);
}

#[test]
fn the_inspector_never_shows_endless_lines() {
    let lines = |properties: usize| {
        let mod_toml = "id = \"a\"\nname = \"A\"\nversion = \"1.0.0\"";
        let mut data = "[property.material]\n".to_owned();
        for number in 0..properties {
            data += &format!("p{number} = {{ type = \"bool\", default = true }}\n");
        }
        let files = [("mod.toml", mod_toml), ("data/x.toml", &data)];
        let content = Content::resolve(vec![Source {
            folder: "a".into(),
            files: files.map(|(path, text)| (path.into(), text.into())).into(),
            ..Source::default()
        }]);
        inspector::lines(&content.unwrap(), MaterialId::AIR)
    };
    // Two for each, and two about whether air is solid.
    let more = Line::About("and more".into());
    let fits = lines(149);
    assert!(fits.len() == 300 && !fits.contains(&more));
    let too_many = lines(150);
    assert_eq!((too_many.len(), too_many.last()), (301, Some(&more)));
}

#[test]
fn the_winner_is_what_everyone_sees() {
    let opened = with_other_stones();
    let stone = opened.loaded.content.find(STONE).unwrap();
    let mut game = Tester::playing(
        opened,
        Settings {
            threads: 2,
            radius: 1,
            height: 1,
            ..Settings::default()
        },
    );
    game.frame();
    let dark = Color([0x30, 0x30, 0x34]);
    assert_eq!(game.renderer.materials()[usize::from(stone.0)], dark);

    // `egui` measures new windows for one frame before it shows them.
    let shown = |game: &mut Tester| {
        (0..3).for_each(|_| _ = game.frame());
        game.frame().overlay.vertices.len()
    };
    game.client.input(Input::ToggleOverlay);
    let without = shown(&mut game);
    game.client.input(Input::ToggleInspector);
    assert!(shown(&mut game) > without + 100);
    // It follows what the player looks at. In the sky, it is about what they would place.
    game.land();
    game.client.view.look.pitch = DOWN;
    game.frame();
    let ground = game.material(game.feet() - DVec3::Y * 0.01);
    assert_eq!(game.client.view.aimed, Some(ground));
    assert_ne!(ground, stone);
    let about_ground = shown(&mut game);
    game.client.view.look.pitch = -DOWN;
    game.frame();
    assert_eq!(game.client.view.aimed, None);
    // There is more to say about stone, because the mods do not agree about it.
    game.client.view.material = stone;
    game.frame();
    assert!(shown(&mut game) > about_ground + 100);
    game.client.input(Input::ToggleInspector);
    assert_eq!(shown(&mut game), without);
}

#[test]
fn a_hole_is_there_at_once_even_if_the_server_is_far_away() {
    let mut game = Tester::with(Settings {
        threads: 2,
        radius: 1,
        height: 1,
        link: Link {
            delay: Duration::from_millis(400),
            ..Link::default()
        },
    });
    game.land();
    game.capture();
    game.client.view.look.pitch = DOWN;
    // The ground is not a whole voxel everywhere.
    game.live_for(1.0);
    let ground = game.feet() - DVec3::Y * 0.01;
    assert_ne!(game.material(ground), MaterialId::AIR);
    let rounds = game.client.view.surfaces.rounds;
    game.click(Button::Left);
    game.live();
    assert_eq!(game.material(ground), MaterialId::AIR, "it has to wait");
    // The surface follows without the server, which cannot answer that fast.
    let start = Instant::now();
    game.play_until("it is visible", |client| {
        client.view.surfaces.rounds > rounds
    });
    let shown = start.elapsed();
    assert!(game.client.view.behind > 0);
    game.live_for(1.5);
    assert_eq!(game.material(ground), MaterialId::AIR);
    assert!(shown < Duration::from_millis(800), "it took {shown:?}");
}

#[test]
fn even_the_shortest_press_of_a_key_counts() {
    let mut game = Tester::new();
    game.land();
    let start = game.feet();
    game.hold(Hold::Jump, true);
    game.hold(Hold::Jump, false);
    let frame = |game: &mut Tester, seconds: f64| {
        let drawn = game.client.frame(seconds, SIZE, 1.0, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
    };
    // Not yet enough time for a step.
    let steps = |game: &Tester| game.client.view.behind;
    frame(&mut game, 0.0);
    frame(&mut game, STEP * 1.01);
    assert!(steps(&game) > 0);
    assert!(game.client.view.moving > 5.0, "they did not jump");
    // Only once, although holding the key would let them jump again.
    game.play_until("they land", |client| feet(client).y <= start.y);
    game.live_for(0.2);
    assert_eq!(game.feet(), start);
}

#[test]
fn after_a_long_break_only_half_a_second_is_made_up_for() {
    let mut game = Tester::new();
    game.land();
    game.live_for(0.5);
    let start = game.feet();
    game.hold(Hold::Right, true);
    let drawn = game.client.frame(100.0, SIZE, 1.0, &mut game.renderer);
    assert_eq!(drawn.unwrap(), Drawn::Shown);
    let way = (game.feet() - start).x;
    assert!((1.5..=2.5).contains(&way), "they walked {way} m");
}

#[test]
fn losing_the_window_releases_everything() {
    let mut game = Tester::new();
    game.land();
    game.capture();
    game.client.view.look.pitch = DOWN;
    let start = game.feet();
    game.hold(Hold::Forward, true);
    game.client.input(Input::Button(Button::Left, true));
    game.client.input(Input::FocusLost);
    assert!(!game.client.captured());
    game.live_for(0.5);
    assert_eq!(game.feet(), start);
}

#[test]
fn the_mouse_turns_the_camera_only_while_it_is_captured() {
    let mut game = Tester::new();
    let moved = Input::MouseMoved {
        right: 100.0,
        down: 50.0,
    };
    game.client.input(moved);
    let camera = game.frame().camera;
    assert_eq!((camera.yaw, camera.pitch), (0.0, 0.0));
    for (index, end) in [Input::Release, Input::FocusLost].into_iter().enumerate() {
        game.capture();
        game.client.input(moved);
        let camera = game.frame().camera;
        let turns = index as f32 + 1.0;
        assert!((camera.yaw - 0.2 * turns).abs() < 1e-6, "{}", camera.yaw);
        assert!(
            (camera.pitch + 0.1 * turns).abs() < 1e-6,
            "{}",
            camera.pitch
        );
        game.client.input(end);
        game.client.input(moved);
        assert_eq!(game.frame().camera.yaw, camera.yaw);
    }
}

#[test]
fn the_first_click_only_captures_the_mouse() {
    let mut game = Tester::new();
    game.land();
    game.client.view.look.pitch = DOWN;
    let ground = game.feet() - DVec3::Y * 0.01;
    for button in [Button::Left, Button::Right] {
        game.client.input(BESIDE_THE_OVERLAY);
        game.frame();
        game.client.input(Input::Button(button, true));
        assert!(game.client.captured());
        game.live_for(0.3);
        game.client.input(Input::Button(button, false));
        game.client.input(Input::Release);
        game.live_for(0.1);
        assert_ne!(game.material(ground), MaterialId::AIR, "{button:?}");
    }
}

#[test]
fn the_wheel_changes_the_size_and_the_middle_button_the_material() {
    let mut game = Tester::new();
    game.land();
    game.capture();
    game.client.view.material = stone();
    assert_eq!(game.client.view.size, Size::Voxel);
    // Half steps add up.
    game.client.input(Input::Wheel(-0.5));
    assert_eq!(game.client.view.size, Size::Voxel);
    game.client.input(Input::Wheel(-0.5));
    assert_eq!(game.client.view.size, Size::Cube(8));
    for (steps, size, text) in [
        (100.0, Size::Hole, "rough holes"),
        (-1.0, Size::Voxel, "whole voxels, sandbox:stone"),
        (-100.0, Size::Cube(1), "single microvoxels, sandbox:stone"),
        (2.0, Size::Cube(4), "cubes of 4 microvoxels, sandbox:stone"),
    ] {
        game.client.input(Input::Wheel(steps));
        assert_eq!(game.client.view.size, size);
        assert_eq!(game.fact("Tools").unwrap(), text);
    }

    game.client.view.look.pitch = DOWN;
    let ground = game.material(game.feet() - DVec3::Y * 0.01);
    assert_ne!(ground, stone());
    // Nothing happens any more once the mouse is free.
    game.click(Button::Middle);
    game.client.input(Input::Release);
    game.frame();
    assert_eq!(game.client.view.material, stone());
    game.capture();
    game.click(Button::Middle);
    game.frame();
    assert_eq!(game.client.view.material, ground);
    // Twelve lines around what would be changed.
    assert_eq!(game.frame().lines.len(), 12);
    // There is nothing in the sky.
    game.client.view.look.pitch = -DOWN;
    game.click(Button::Middle);
    assert!(game.frame().lines.is_empty());
    assert_eq!(game.client.view.material, ground);
}

#[test]
fn a_player_can_fly_through_everything_and_walk_again() {
    let mut game = Tester::new();
    game.go_to_first_site();
    let start = game.feet();
    game.client.input(Input::ToggleFlight);
    game.play_until("they fly", |client| {
        !client.game().player().unwrap().body().on_ground
    });
    // Nobody falls while flying.
    game.live_for(0.2);
    assert_eq!(game.feet(), start);
    game.hold(Hold::Jump, true);
    game.play_until("they rise", |client| feet(client).y > start.y + 5.0);
    game.hold(Hold::Jump, false);
    game.hold(Hold::Crouch, true);
    game.play_until("they dive", |client| feet(client).y < start.y - 10.0);
    game.hold(Hold::Crouch, false);

    let normal = game.client.view.flying_speed;
    assert!(game.fact("Speed").unwrap().ends_with(", flies with 10 m/s"));
    game.client.input(BESIDE_THE_OVERLAY);
    game.client.input(Input::Wheel(1.0));
    assert!(game.client.view.flying_speed > normal);
    for (steps, limit) in [(500.0, FLYING.1), (-1000.0, FLYING.0)] {
        game.client.input(Input::Wheel(steps));
        assert_eq!(game.client.view.flying_speed, limit);
        game.play_until("the server allows it", |client| {
            let flying = client.game().player().unwrap().abilities().flying;
            flying.is_some_and(|flight| flight.speed == limit)
        });
    }
    // The wheel did not change the tool, and nothing was refused.
    assert_eq!(game.client.view.size, Size::Voxel);
    assert_eq!(game.fact("Refused"), None);

    game.client.input(Input::ToggleFlight);
    game.client.input(Input::Go(0));
    game.play_until("they fall again", |client| {
        let player = client.game().player().unwrap();
        player.abilities().flying.is_none() && player.body().velocity.y < -1.0
    });
    game.land();
    assert_eq!(game.feet(), start);
    // The speed is still the one that they chose.
    game.client.input(Input::ToggleFlight);
    assert_eq!(game.client.view.flying, Some(FLYING.0));
}

#[test]
fn the_picture_stays_with_the_player_when_the_server_is_far_behind() {
    let mut game = Tester::new();
    game.land();
    game.client.input(Input::ToggleFlight);
    game.play_until("they fly", |client| {
        let player = client.game().player().unwrap();
        player.abilities().flying.is_some()
    });
    game.hold(Hold::Forward, true);
    let (start, mut waited) = (Instant::now(), 0);
    while waited < 10 {
        assert!(start.elapsed() < Duration::from_secs(60), "they never wait");
        let before = game.feet();
        // Much more than the server can do in the same time.
        let drawn = game.client.frame(0.5, SIZE, 1.0, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
        waited += u32::from(game.feet() == before);
        let player = game.client.game().player().unwrap();
        let away = (game.client.game().eyes().unwrap().pos).distance(player.eyes());
        assert!(away < 0.5, "the picture is {away} m away");
    }
}

#[test]
fn the_picture_moves_evenly_between_steps() {
    let mut game = Tester::new();
    game.land();
    game.client.input(Input::ToggleFlight);
    game.hold(Hold::Forward, true);
    game.play_until("they fly", |client| {
        let player = client.game().player().unwrap();
        player.abilities().flying.is_some()
    });
    // The later the server answers, the more it corrects the player, and that has to fade first.
    game.live_for(0.5);
    let mut last = None;
    for frame in 0..200 {
        // The steps are three times as long.
        let drawn = (game.client).frame(STEP / 3.0, SIZE, 1.0, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
        let eyes = game.client.game().eyes().unwrap().pos;
        let way = last.map(|last: DVec3| last.distance(eyes));
        last = Some(eyes);
        // The server answers at its own pace. If that takes too long, the player has to wait.
        if game.client.game().unconfirmed() > 100 {
            game.live_for(0.1);
            last = None;
        }
        if let Some(way) = way {
            let expected = 10.0 * STEP / 3.0;
            assert!((way - expected).abs() < 0.2 * expected, "{frame}: {way}");
        }
    }
}

#[test]
fn the_eyes_follow_the_player_but_not_at_once() {
    let mut game = Tester::new();
    game.land();
    game.live_for(0.5);
    let eyes = |game: &Tester| game.client.game().eyes().unwrap().pos.y - game.feet().y;
    let standing = eyes(&game);
    let abilities = *game.client.game().player().unwrap().abilities();
    assert!((standing - abilities.eyes).abs() < 0.01, "{standing}");
    game.hold(Hold::Crouch, true);
    // Exactly one step, so that the player crouches.
    for _ in 0..2 {
        let drawn = (game.client).frame(STEP / 2.0, SIZE, 1.0, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
    }
    assert!(game.client.game().player().unwrap().body().crouched);
    assert!(eyes(&game) > standing - 0.4, "they jumped down");
    game.live_for(0.5);
    let lower = abilities.height - abilities.crouched_height;
    let crouched = standing - eyes(&game);
    assert!((crouched - lower).abs() < 0.01, "{crouched}");
}

#[test]
fn whoever_goes_far_away_is_there_at_once() {
    let mut game = Tester::new();
    game.land();
    // Otherwise, they fall as soon as they are there, and may be gone before anybody looks.
    game.client.fly(Some(1.0));
    game.play_until("they fly", |client| {
        let player = client.game().player().unwrap();
        player.abilities().flying.is_some()
    });
    let mut count = game.client.game().corrections().count;
    for (index, (name, place)) in SITES.iter().enumerate().rev() {
        game.client.input(Input::Go(index));
        let expected = DVec3::from(place.map(|n| n as f64));
        let start = Instant::now();
        while game.feet().distance(expected) > 10.0 {
            assert!(start.elapsed() < Duration::from_secs(20), "never: {name}");
            game.live();
            // The picture is never somewhere on the way.
            let eyes = game.client.game().eyes().unwrap().pos;
            assert!(eyes.distance(game.feet()) < 5.0, "{name}: {eyes}");
        }
        let corrections = game.client.game().corrections();
        assert!(corrections.count > count, "{name}: {corrections:?}");
        count = corrections.count;
    }
}

#[test]
fn every_site_can_be_visited_and_has_something_to_see() {
    let mut game = Tester::with_view(3, 3);
    game.client.fly(Some(1.0));
    game.play_until("they fly", |client| {
        let player = client.game().player();
        player.is_some_and(|player| player.abilities().flying.is_some())
    });
    for (index, (name, place)) in SITES.iter().enumerate().rev() {
        game.client.input(Input::Go(index));
        let expected = DVec3::from(place.map(|n| n as f64)) + dvec3(0.5, 0.0, 0.5);
        game.play_until(name, |client| feet(client) == expected);
        game.arrive();
        let text = game.fact("Position").unwrap();
        assert!(text.contains(&place[0].to_string()), "{name}");
        let eyes = game.frame().camera.at.voxel;
        assert_eq!([eyes.x(), eyes.y() - 1, eyes.z()], *place, "{name}");
        let meshes = game.meshes();
        assert!(meshes.len() > 10, "{name} has only {}", meshes.len());
        assert!(meshes.values().all(|mesh| !mesh.quads().is_empty()));
        assert_eq!(game.renderer.meshes(), meshes.len(), "{name}");
    }
}

#[test]
fn borders_can_be_switched_on() {
    let mut game = Tester::new();
    assert!(game.frame().lines.is_empty());
    game.client.input(Input::NextBorders);
    let chunks = game.frame().lines.clone();
    game.client.input(Input::NextBorders);
    let regions = game.frame().lines.clone();
    assert!(!chunks.is_empty() && !regions.is_empty() && chunks != regions);
    game.client.input(Input::NextBorders);
    assert!(game.frame().lines.is_empty());
}

#[test]
fn vsync_can_be_switched_with_a_key() {
    let mut game = Tester::new();
    assert!(game.client.view.vsync);
    game.client.input(Input::ToggleVsync);
    assert!(!game.client.view.vsync);
    game.client.input(Input::ToggleVsync);
    assert!(game.client.view.vsync);
}

#[test]
fn the_facts_are_exact_at_negative_positions() {
    let mut game = Tester::new();
    let view = &mut game.client.view;
    view.feet = Some(dvec3(-1.0, 64.25, -536_870_912.0) + dvec3(0.999_999, 0.0, 0.0));
    view.look.yaw = 1.0;
    view.look.pitch = -0.5;
    view.moving = 4.996;
    view.behind = 12;
    view.corrections.count = 3;
    view.corrections.last = Some(0.126);
    view.refusal = Some("no".to_owned());
    let (frame, work) = (Duration::from_micros(8_000), Duration::from_micros(500));
    game.client.measured(
        frame,
        work,
        Stats {
            gpu_name: "Test Card".to_owned(),
            gpu_time: Some(Duration::from_micros(1_250)),
            waited: Duration::ZERO,
            memory_used: 3 << 20,
            memory_reserved: 64 << 20,
        },
    );
    let surfaces = &mut game.client.view.surfaces;
    surfaces.chunks = 27;
    surfaces.waiting = 3;
    surfaces.bytes = 5 << 20;
    surfaces.left_out = 2;
    surfaces.rounds = 1;
    surfaces.last_round = Duration::from_micros(12_340);
    game.client.view.shown = 9;
    let facts = game.client.view.facts();
    for (name, expected) in [
        ("Chunks", "27 loaded, 3 waiting, 9 to see"),
        ("Surfaces", "5 MiB, no room for 2 chunks"),
        ("Last change", "visible after 12.34 ms"),
        // Cut off instead of rounded, so that it never shows the wrong voxel.
        ("Position", "-1, 64, -536870912 + 0.999, 0.250, 0.000"),
        ("Space", "0"),
        ("Chunk", "-1, 2, -16777216 in region -1, 0, -2097152"),
        ("Direction", "57° right of -z, 29° down"),
        ("Speed", "5.00 m/s"),
        ("Tools", "whole voxels, sandbox:dirt"),
        ("Server", "200 ms behind (12 steps)"),
        ("Corrected", "3 times, the last by 0.13 m"),
        ("Refused", "no"),
        ("Frame", "8.00 ms, longest 8.00 ms (125 fps)"),
        ("Processor", "0.50 ms, longest 0.50 ms"),
        ("Graphics", "1.25 ms on Test Card"),
        ("Memory", "3 MiB used, 64 MiB reserved"),
    ] {
        let found = facts
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, value)| value.as_str());
        assert_eq!(found, Some(expected), "{name}");
    }
}

/// Clicks its way down the left side of the overlay until something has happened, and returns how
/// far down that was.
fn click_until(game: &mut Tester, scale: f32, done: impl Fn(&Client) -> bool) -> f64 {
    let frame = |game: &mut Tester| {
        let drawn = game.client.frame(STEP, SIZE, scale, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
    };
    (0..3).for_each(|_| frame(game));
    // A click above it would capture the mouse.
    let mut y = 8.0 * f64::from(scale);
    while !done(&game.client) {
        y += 4.0;
        assert!(y < 720.0, "nothing happened");
        let x = 30.0 * f64::from(scale);
        game.client.input(Input::PointerAt([x, y]));
        frame(game);
        game.client.input(Input::Button(Button::Left, true));
        frame(game);
        game.client.input(Input::Button(Button::Left, false));
        frame(game);
    }
    y
}

#[test]
fn the_overlay_reacts_to_clicks_at_any_scale() {
    let mut found = vec![];
    for scale in [1.0, 1.4] {
        let mut game = Tester::new();
        found.push(click_until(&mut game, scale, |client| !client.view.vsync));
        game.play_until("the player is there", |client| {
            client.game().player().is_some()
        });
        // The first button of the first row, and one further down.
        click_until(&mut game, scale, |client| client.view.go == Some(0));
        click_until(&mut game, scale, |client| client.view.go > Some(0));
    }
    // The larger the text, the further down.
    assert!((found[1] / found[0] - 1.4).abs() < 0.05, "{found:?}");
}

const ON_THE_OVERLAY: Input = Input::PointerAt([100.0, 100.0]);
const BESIDE_THE_OVERLAY: Input = Input::PointerAt([1200.0, 100.0]);

#[test]
fn the_mouse_does_one_thing_at_a_time() {
    let mut game = Tester::new();
    (0..3).for_each(|_| _ = game.frame());
    let size = game.client.view.size;
    game.client.input(ON_THE_OVERLAY);
    game.frame();
    game.client.input(Input::Wheel(1.0));
    assert_eq!(game.client.view.size, size);
    for button in [Button::Right, Button::Left] {
        game.click(button);
        assert!(!game.client.captured());
    }

    // Once it is captured, everything belongs to the game.
    game.capture();
    game.client.input(ON_THE_OVERLAY);
    game.frame();
    game.client.input(Input::Wheel(1.0));
    assert_ne!(game.client.view.size, size);
    let before = game.frame().overlay.clone();
    game.client.input(Input::PointerAt([400.0, 300.0]));
    game.client.input(Input::PointerAt([100.0, 20.0]));
    game.client.input(Input::Button(Button::Left, true));
    game.frame();
    game.client.input(Input::PointerAt([500.0, 220.0]));
    (0..2).for_each(|_| _ = game.frame());
    let left = |overlay: &Overlay| overlay.vertices.iter().map(|v| v.pos[0] as i32).min();
    assert_eq!(
        left(&game.frame().overlay),
        left(&before),
        "the overlay was dragged"
    );
}

#[test]
fn a_minimized_window_leaves_the_overlay_where_it_was() {
    let mut game = Tester::new();
    (0..60).for_each(|_| _ = game.frame());
    // Moves the overlay by its title.
    game.client.input(Input::PointerAt([100.0, 20.0]));
    game.frame();
    game.client.input(Input::Button(Button::Left, true));
    game.frame();
    game.client.input(Input::PointerAt([400.0, 120.0]));
    game.frame();
    game.client.input(Input::Button(Button::Left, false));
    game.client.input(Input::PointerGone);
    (0..60).for_each(|_| _ = game.frame());
    let left = |frame: &Frame| frame.overlay.vertices.iter().map(|v| v.pos[0] as i32).min();
    let before = left(game.frame());
    assert!(before > Some(200), "it did not move: {before:?}");

    game.renderer.resize([0, 0]);
    let drawn = game.client.frame(STEP, [0, 0], 1.0, &mut game.renderer);
    assert_eq!(drawn.unwrap(), Drawn::Skipped);
    game.renderer.resize(SIZE);
    assert_eq!(left(game.frame()), before);
}

#[test]
fn starting_minimized_loses_nothing() {
    let mut game = Tester::new();
    game.renderer.resize([0, 0]);
    for _ in 0..10 {
        let drawn = game.client.frame(STEP, [0, 0], 1.0, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Skipped);
    }
    game.renderer.resize(SIZE);
    game.frame();
    assert!(!game.frame().overlay.parts.is_empty());
}

#[test]
fn no_input_ever_leads_to_a_refused_frame() {
    let holds = [
        Hold::Forward,
        Hold::Back,
        Hold::Left,
        Hold::Right,
        Hold::Jump,
        Hold::Crouch,
        Hold::Sprint,
    ];
    let sizes = [
        SIZE,
        [0, 0],
        [1, 1],
        [5, 3000],
        [3840, 2160],
        [300, 0],
        [200, 100],
    ];
    for seed in 0..8 {
        let mut rng = Rng::new(Seed(seed));
        let mut game = Tester::new();
        let (mut size, mut scale) = (SIZE, 1.0);
        for step in 0..1_500 {
            for _ in 0..rng.below(4) {
                let on = rng.below(2) == 0;
                let far = f64::from(rng.unit_f32()) * 3_000.0 - 500.0;
                let other = f64::from(rng.unit_f32()) * 2_000.0 - 500.0;
                let button = [Button::Left, Button::Middle, Button::Right];
                let input = match rng.below(18) {
                    0..4 => Input::Hold(holds[rng.below(7) as usize], on),
                    4 => Input::ToggleOverlay,
                    5 => Input::NextBorders,
                    6 => Input::Go(rng.below(20) as usize),
                    7 => Input::MouseMoved {
                        right: far,
                        down: other,
                    },
                    8 => Input::PointerAt([far, other]),
                    9 => Input::PointerGone,
                    10 | 11 => Input::Button(button[rng.below(3) as usize], on),
                    12 => Input::Wheel(if on { 3.0 } else { -2.0 }),
                    13 => Input::ToggleFlight,
                    14 => Input::ToggleOutlines,
                    15 => Input::Release,
                    16 => Input::ToggleInspector,
                    _ => Input::FocusLost,
                };
                game.client.input(input);
            }
            if rng.below(20) == 0 {
                size = sizes[rng.below(sizes.len() as u32) as usize];
                scale = [1.0, 1.25, 2.0, 3.0][rng.below(4) as usize];
                game.renderer.resize(size);
            }
            let seconds = f64::from(rng.unit_f32()) * 0.1;
            let drawn = game.client.frame(seconds, size, scale, &mut game.renderer);
            match drawn {
                Ok(drawn) => assert_eq!(drawn == Drawn::Skipped, size.contains(&0)),
                Err(error) => panic!("seed {seed}, step {step}: {error}"),
            }
        }
    }
}

#[test]
fn an_edge_stops_whoever_crouches_until_they_press_again() {
    let mut game = Tester::new();
    game.land();
    game.arrive();
    game.capture();
    let top = game.feet();
    // A hole of 3 m right in front of them, where the ground is neither much higher nor lower.
    game.client.view.size = Size::Hole;
    let mut lines = |yaw: u8, pitch: f32| {
        let look = &mut game.client.view.look;
        (look.yaw, look.pitch) = (f32::from(yaw) * 0.4, pitch);
        game.frame().lines.len()
    };
    let is_flat = |yaw: &u8| lines(*yaw, -0.3) == 0 && lines(*yaw, -0.45) == 96;
    (0..16).find(is_flat).expect("it is flat somewhere");
    let digs = |client: &Client| client.game().surfaces().stats().rounds;
    let before = digs(&game.client);
    game.click(Button::Left);
    game.play_until("the hole is there", |client| digs(client) > before);
    let at_edge = |client: &Client| client.game().player().unwrap().body().at_edge;
    let falls = |client: &Client| feet(client).y < top.y - 0.9;

    game.hold(Hold::Crouch, true);
    game.hold(Hold::Forward, true);
    game.play_until("the edge stops them", at_edge);
    game.live_for(0.5);
    // Too late.
    game.hold(Hold::Forward, false);
    game.live_for(0.6);
    game.hold(Hold::Forward, true);
    game.live_for(0.5);
    assert!(at_edge(&game.client) && !falls(&game.client));
    // Quickly enough. The game may be slow, but no time passes without a frame.
    game.hold(Hold::Forward, false);
    game.frame();
    game.hold(Hold::Forward, true);
    game.play_until("they drop", falls);
}

#[test]
fn a_hole_is_still_there_after_a_long_flight() {
    let mut game = Tester::with_view(4, 2);
    game.go_to_first_site();
    game.arrive();
    let untouched = game.meshes();
    let top = game.feet();
    game.capture();
    game.client.view.look.pitch = DOWN;
    game.client.view.size = Size::Hole;
    game.client.input(Input::ToggleOutlines);
    let stats = |client: &Client| client.game().surfaces().stats();
    let before = stats(&game.client).rounds;
    game.click(Button::Left);
    game.play_until("the hole is there", |client| stats(client).rounds > before);
    // More than the three circles that show how large the hole will be.
    assert!(game.frame().lines.len() > 96, "nothing is outlined");
    // Only for a moment, once nothing changes any more. Another chunk can come at any time.
    let mut quiet = 0;
    let mut lines = 0;
    while quiet < 40 {
        lines = game.frame().lines.len();
        quiet = match game.client.game().surfaces().redone().is_empty() {
            true => quiet + 1,
            false => 0,
        };
    }
    assert_eq!(lines, 96, "it stays outlined");
    let settle = |game: &mut Tester| {
        game.play_until("they are in the hole", |client| {
            let player = client.game().player().unwrap();
            let way = player.body().at - top;
            player.abilities().flying.is_none() && way.y < -1.0 && way.with_y(0.0).length() < 1.0
        });
        game.land();
        game.arrive();
    };
    settle(&mut game);
    let bottom = game.feet();
    let blasted = game.meshes();
    let changed = blasted
        .iter()
        // Others appear at the lower end of the view, if the hole leads into another chunk.
        .filter(|(at, mesh)| untouched.get(at).is_some_and(|old| old != *mesh));
    let changed: Vec<_> = changed.map(|(at, _)| *at).collect();
    assert!((1..=4).contains(&changed.len()), "{changed:?}");
    let time = game.fact("Last change").unwrap();
    assert!(time.starts_with("visible after "), "{time}");

    // Fast and far, so that nothing of it stays loaded, and back.
    game.client.fly(Some(400.0));
    game.play_until("they fly", |client| {
        let player = client.game().player();
        player.unwrap().abilities().flying.is_some()
    });
    for (key, far) in [(Hold::Right, true), (Hold::Left, false)] {
        game.hold(key, true);
        let mut most = 0;
        let start = game.feet();
        while (game.feet() - start).length() < 500.0 {
            game.live();
            most = most.max(stats(&game.client).chunks);
        }
        // The server may have sent the new ones before it takes the old ones away.
        assert!(most < 3 * 9 * 9 * 5, "{most} chunks are loaded");
        game.hold(key, false);
        game.live_for(0.5);
        game.arrive();
        // On the way back, nobody knows how far they get.
        let there = game.client.game().grid().chunk(here(changed[0]));
        assert!(!far || there.is_none());
    }
    game.client.fly(None);
    game.client.input(Input::Go(0));
    settle(&mut game);
    assert_eq!(game.feet(), bottom);
    let now = game.meshes();
    let center = center(&game.client);
    for (at, old) in &blasted {
        let Some(new) = now.get(at) else {
            panic!("{at:?} is gone, seen from {center:?}");
        };
        // Further away, the detail also depends on where the camera comes from.
        if at.distance_squared(center) <= 2 * 2 {
            assert!(old.quads() == new.quads(), "{at} looks different now");
        }
    }
    let near = |at: &ChunkPos| at.distance_squared(center) <= 2 * 2;
    assert!(changed.iter().any(near));
    // Nothing is left of what was far away.
    assert_eq!(game.renderer.meshes(), now.len());
    let bytes: usize = now.values().map(|mesh| mesh.bytes()).sum();
    assert_eq!(stats(&game.client).bytes, bytes);
}

#[test]
fn the_world_goes_on_while_the_window_is_minimized() {
    let mut game = Tester::with_view(3, 2);
    game.renderer.resize([0, 0]);
    let start = Instant::now();
    while !game.client.game().surfaces().is_quiet() || game.client.view.surfaces.chunks < 7 * 7 * 5
    {
        assert!(start.elapsed() < Duration::from_secs(30));
        let drawn = game.client.frame(STEP, [0, 0], 1.0, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Skipped);
        thread::sleep(Duration::from_millis(1));
    }
    game.renderer.resize(SIZE);
    assert!(!game.frame().meshes.is_empty());
}

#[test]
fn digging_where_nothing_is_changes_nothing() {
    let mut game = Tester::new();
    game.capture();
    // Nothing is loaded yet, and later, there is only sky.
    for button in [Button::Left, Button::Right, Button::Middle] {
        game.client.input(Input::Button(button, true));
    }
    game.frame();
    game.client.view.look.pitch = -DOWN;
    game.land();
    game.arrive();
    game.live_for(0.5);
    assert_eq!(game.client.view.surfaces.rounds, 0);
    assert_eq!(game.client.view.end, None);
    assert_eq!(game.fact("Game over"), None);
    assert_eq!(game.fact("Refused"), None);
}
