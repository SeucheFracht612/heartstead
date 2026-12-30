//! Whatever happens to the mods of a world, everything in it stays, or comes back with its mod.

mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use hs_core::{
    jobs::JobPool,
    pos::{InSpace, MicroPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_mod::{Content, FieldId, Owner, Source, Value};
use hs_server::{About, Mods, Save, Server, Settings, Subject, WriteError};
use hs_world::{chunk::Solid, grid::DEFAULT_MAX_REFINED, material::MaterialId};

use common::{ABILITIES, Folder, chunk, material, patient, source, state};

/// Two mods that change, and what they say about their materials.
struct Rules {
    /// With those that they have now.
    mods: BTreeMap<&'static str, Vec<String>>,
    /// What else something is called now, in the same mod.
    renamed: BTreeMap<String, String>,
    /// The same, but by another mod, which is only there if both are.
    merged: Option<(String, String)>,
}

const MODS: [&str; 2] = ["a", "b"];

impl Rules {
    fn new(rng: &mut Rng) -> Self {
        let mut rules = Self {
            mods: BTreeMap::new(),
            renamed: BTreeMap::new(),
            merged: None,
        };
        for id in MODS {
            if rng.below(3) == 0 {
                continue;
            }
            let mut names: Vec<_> = (0..3).map(|number| format!("{id}:m{number}")).collect();
            // The first one always stays.
            let gone = names.split_off(1 + rng.below(3) as usize);
            for name in gone {
                if rng.below(2) == 0 {
                    let into = names[rng.below(names.len() as u32) as usize].clone();
                    rules.renamed.insert(name, into);
                }
            }
            rules.mods.insert(id, names);
        }
        if rules.mods.len() == MODS.len() && rng.below(3) == 0 {
            rules.merged = Some(("a:m0".into(), "b:m0".into()));
        }
        rules
    }

    fn sources(&self) -> Vec<Source> {
        let path = |name: &str| name.split_once(':').unwrap().1.to_owned();
        let mut sources = vec![source("base", "", &material("rock", true))];
        for (id, names) in &self.mods {
            let materials = names.iter().map(|name| material(&path(name), true));
            let own = self.renamed.iter().filter(|(name, _)| name.starts_with(id));
            let renamed: String = own
                .map(|(name, into)| format!("{} = \"{}\"\n", path(name), path(into)))
                .collect();
            let data = [
                materials.collect(),
                state("voxel.mark", "count", "integer", "0"),
                state("world.all", "count", "integer", "0"),
                format!("[renamed.material]\n{renamed}"),
            ];
            sources.push(source(id, "", &data.concat()));
        }
        if let Some((name, into)) = &self.merged {
            let data = format!("[merge.material]\n\"{name}\" = \"{into}\"\n");
            sources.push(source("c", "needs = { a = \"1\", b = \"1\" }", &data));
        }
        sources
    }

    /// What a material is called today.
    fn now(&self, name: &str) -> String {
        let name = self.renamed.get(name).map_or(name, |into| into);
        match &self.merged {
            Some((from, into)) if from == name => into.clone(),
            _ => name.to_owned(),
        }
    }
}

/// A voxel, only in words. One of its corners can be another material.
#[derive(Debug, Clone, PartialEq)]
struct Voxel {
    name: String,
    corner: String,
    /// What each mod remembers about it.
    marks: BTreeMap<String, i64>,
}

/// A row of voxels in one chunk.
const COUNT: usize = 6;
const CHUNKS: usize = 3;

/// What is in a save.
#[derive(Clone)]
struct Model {
    chunks: [[Voxel; COUNT]; CHUNKS],
    values: BTreeMap<String, i64>,
}

fn voxel(chunk: usize, number: usize) -> InSpace<VoxelPos> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos: VoxelPos::new(chunk as i64 * 32 + number as i64 * 5, 7, 1).unwrap(),
    }
}

const CORNER: usize = 0;

fn field(content: &Content, id: &str, owner: Owner) -> Option<FieldId> {
    let name = match owner {
        Owner::Voxel => format!("{id}:mark"),
        _ => format!("{id}:all"),
    };
    content.find_field(owner, &name, "count")
}

fn number(server: &Server, field: FieldId, of: Subject) -> i64 {
    match server.world().memory.get(field, of) {
        Ok(Value::Integer(number)) => *number,
        other => panic!("{other:?} is no number"),
    }
}

/// Everything that the world and its mods can tell now.
fn look(server: &Server, content: &Content) -> Model {
    let name = |material: MaterialId| content.name(material).to_string();
    let ids = |owner| {
        MODS.iter()
            .filter_map(move |id| Some((id, field(content, id, owner)?)))
    };
    let voxel = |place| {
        let cell = server.world().grid.cell(place).unwrap();
        let corner = MicroPos::from_index(CORNER).unwrap();
        let marks = ids(Owner::Voxel);
        let marks = marks.map(|(id, field)| {
            let mark = number(server, field, Subject::Voxel(place));
            (id.to_string(), mark)
        });
        Voxel {
            name: name(cell.solid.material()),
            corner: name(match cell.solid {
                Solid::Whole(material) => material,
                Solid::Refined { brick, .. } => brick.get(corner),
            }),
            marks: marks.filter(|(_, mark)| *mark != 0).collect(),
        }
    };
    let values = ids(Owner::World);
    let values = values.map(|(id, field)| (id.to_string(), number(server, field, Subject::World)));
    Model {
        chunks: std::array::from_fn(|x| std::array::from_fn(|n| voxel(self::voxel(x, n)))),
        values: values.filter(|(_, value)| *value != 0).collect(),
    }
}

/// What they should tell, according to the model.
fn expected(model: &Model, rules: &Rules) -> Model {
    let mut model = model.clone();
    let is_there = |id: &String| rules.mods.contains_key(&id[..]);
    for voxel in model.chunks.iter_mut().flatten() {
        voxel.name = rules.now(&voxel.name);
        voxel.corner = rules.now(&voxel.corner);
        voxel.marks.retain(|id, _| is_there(id));
    }
    model.values.retain(|id, _| is_there(id));
    model
}

#[track_caller]
fn check(server: &Server, content: &Content, model: &Model, rules: &Rules) {
    let (found, expected) = (look(server, content), expected(model, rules));
    assert_eq!(found.values, expected.values);
    assert_eq!(found.chunks, expected.chunks);
}

#[test]
fn everything_keeps_its_meaning_whatever_happens_to_the_mods() {
    let threads = (0..4).map(|part| {
        let seeds = (0..60).filter(move |seed| seed % 4 == part);
        std::thread::spawn(move || random_mods(seeds))
    });
    let threads: Vec<_> = threads.collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

fn random_mods(seeds: impl Iterator<Item = u64>) {
    let pool = JobPool::new(1, 1000).unwrap();
    let (mut missing, mut back, mut lost) = (0, 0, 0);
    for seed in seeds {
        let mut rng = Rng::new(Seed(seed));
        let folder = Folder::new();
        let rock = Voxel {
            name: "base:rock".into(),
            corner: "base:rock".into(),
            marks: BTreeMap::new(),
        };
        let new = std::array::from_fn(|_| rock.clone());
        let mut model = Model {
            chunks: std::array::from_fn(|_| new.clone()),
            values: BTreeMap::new(),
        };
        let mut was_missing = BTreeSet::new();
        for _ in 0..10 {
            let rules = Rules::new(&mut rng);
            let save = Save::open(&folder.0).unwrap();
            let content = Content::resolve(rules.sources());
            let content = content.unwrap_or_else(|problems| panic!("{problems}"));
            let content = Arc::new(content.continuing(save.numbers()).unwrap());
            let before = model.clone();
            let mut server = open(&pool, save, &content);
            check(&server, &content, &model, &rules);

            let names = model.chunks.iter().flatten();
            let names = names.map(|voxel| rules.now(&voxel.name));
            let now: BTreeSet<_> = names.filter(|name| content.find(name).is_none()).collect();
            missing += now.len();
            back += was_missing.difference(&now).count();
            was_missing = now;

            for _ in 0..rng.below(8) {
                act(&mut rng, &mut server, &content, &mut model, &rules);
            }
            check(&server, &content, &model, &rules);
            if rng.below(4) == 0 {
                // As if it had crashed.
                model = before;
                lost += 1;
            } else {
                server.save().unwrap();
            }
        }
    }
    let counts = [missing, back, lost];
    assert!(counts.iter().all(|count| *count > 15), "{counts:?}");
}

/// Waits until everything is there.
fn open(pool: &JobPool, mut save: Save, content: &Arc<Content>) -> Server {
    if save.about().is_none() {
        save.create(About {
            seed: Seed(0),
            max_refined: DEFAULT_MAX_REFINED,
            save_all: false,
        });
    }
    let world = save.world(content, &ABILITIES).unwrap();
    let settings = Settings {
        // The first save comes at once, and all others only if a test wants one.
        save_time: Duration::from_secs(1_000_000),
        ..patient()
    };
    let mut server = Server::new(world, settings, ABILITIES, |_, _, _| None);
    server
        .use_mods(Mods::new(content.clone(), []).unwrap())
        .unwrap();
    let rock = content.find("base:rock").unwrap();
    server.load_with(pool, save, move |_| {
        Ok(hs_world::chunk::Chunk::uniform(rock))
    });
    let all: BTreeSet<_> = (0..CHUNKS as i64).map(chunk).collect();
    server.keep_loaded(all.clone());
    let end = Instant::now() + Duration::from_secs(20);
    while !all
        .iter()
        .all(|at| server.world().grid.revision(*at).is_some())
    {
        assert!(Instant::now() < end, "it takes too long");
        server.tick();
        std::thread::sleep(Duration::from_micros(50));
    }
    server
}

/// Something happens in the world and in the model.
fn act(rng: &mut Rng, server: &mut Server, content: &Content, model: &mut Model, rules: &Rules) {
    let [x, n] = [CHUNKS, COUNT].map(|count| rng.below(count as u32) as usize);
    let place = voxel(x, n);
    let own: Vec<_> = rules.mods.iter().collect();
    let Some(&(id, names)) = own.get(rng.below(2) as usize) else {
        return;
    };
    // What this is called now, if it has been merged.
    let name = rules.now(&names[rng.below(names.len() as u32) as usize]);
    let material = content.find(&name).unwrap();
    let mark = 1 + i64::from(rng.below(100));
    let what = rng.below(5);
    let (field, of) = match what {
        4 => (field(content, id, Owner::World), Subject::World),
        _ => (field(content, id, Owner::Voxel), Subject::Voxel(place)),
    };
    let field = field.expect("the mod is there");
    let before = number(server, field, of);
    let result: Result<bool, WriteError> = server.transact(|transaction| match what {
        0 => Ok(transaction.set(place, material)?),
        1 => {
            let corner = MicroPos::from_index(CORNER).unwrap();
            Ok(transaction.set_micro(place, corner, material)?)
        }
        _ => {
            transaction.remember(id, field, of, Value::Integer(mark))?;
            Ok(mark != before)
        }
    });
    if !result.unwrap() {
        return;
    }
    if what == 4 {
        model.values.insert(id.to_string(), mark);
        return;
    }
    // From now on, the save has the names that everything in this chunk has now.
    for voxel in &mut model.chunks[x] {
        voxel.name = rules.now(&voxel.name);
        voxel.corner = rules.now(&voxel.corner);
    }
    let voxel = &mut model.chunks[x][n];
    match what {
        0 => {
            *voxel = Voxel {
                name: name.clone(),
                corner: name,
                marks: BTreeMap::new(),
            };
        }
        1 => voxel.corner = name,
        _ => drop(voxel.marks.insert(id.to_string(), mark)),
    }
}
