//! Measures how long it takes to load mods, and fails if a normal number of materials is slow.
//!
//! Run with `cargo bench -p hs_mod`. Takes a few seconds. Results are recorded in
//! `docs/project_status.md`.

use std::{
    fmt::Write,
    fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

use hs_mod::Content;

const MODS: usize = 10;
const RUNS: usize = 11;
/// For 1,000 materials.
const LIMIT: Duration = Duration::from_millis(50);

const PROPERTIES: &str = r#"
[property.material]
hardness = { type = "number", min = 0, max = 100, default = 1 }
weight = { type = "integer", min = 1 }
sound = { type = "choice", choices = ["soft", "hard", "loud"] }
becomes = { type = "material" }
"#;

/// Each mod has its own materials, and changes one of ten of the mod before it.
fn write(folder: &Path, materials: usize) -> io::Result<()> {
    let each = materials / MODS;
    for number in 0..MODS {
        let mut manifest = format!("id = \"m{number}\"\nname = \"Mod\"\nversion = \"1.0.0\"\n");
        let mut data = PROPERTIES.to_owned();
        if let Some(before) = number.checked_sub(1) {
            write!(manifest, "[needs]\nm{before} = \"1\"\n").expect("a text takes everything");
        }
        for material in 0..each {
            let color = material * 251 % (1 << 24);
            write!(
                data,
                "\n[material.x{material}]\ncolor = \"#{color:06x}\"\n\
                 \"m{number}:hardness\" = {}.5\n\"m{number}:weight\" = {}\n\
                 \"m{number}:sound\" = \"loud\"\n\"m{number}:becomes\" = \"m{number}:x{}\"\n",
                material % 100,
                material + 1,
                (material + 1) % each,
            )
            .expect("a text takes everything");
            if let (Some(before), 0) = (number.checked_sub(1), material % 10) {
                write!(
                    data,
                    "\n[patch.material.\"m{before}:x{material}\"]\n\"m{before}:hardness\" = 7\n"
                )
                .expect("a text takes everything");
            }
        }
        let folder = folder.join(format!("m{number}"));
        fs::create_dir_all(folder.join("data"))?;
        fs::write(folder.join("mod.toml"), manifest)?;
        fs::write(folder.join("data/materials.toml"), data)?;
    }
    Ok(())
}

/// The time of the run in the middle, with everything in the memory of the system already.
fn measure(folder: &Path, materials: usize) -> io::Result<Duration> {
    if folder.exists() {
        fs::remove_dir_all(folder)?;
    }
    write(folder, materials)?;
    let folders = [PathBuf::from(folder)];
    let mut times: Vec<_> = (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            let content = Content::load(&folders).expect("nothing is wrong with these mods");
            let time = start.elapsed();
            assert_eq!(content.material_count(), materials + 1);
            time
        })
        .collect();
    fs::remove_dir_all(folder)?;
    times.sort();
    println!(
        "{materials:6} materials of {MODS} mods: {:7.2} ms, longest {:7.2} ms",
        times[RUNS / 2].as_secs_f64() * 1000.0,
        times[RUNS - 1].as_secs_f64() * 1000.0,
    );
    Ok(times[RUNS / 2])
}

fn main() -> io::Result<ExitCode> {
    let folder = std::env::temp_dir().join(format!("hs_mod-loading-{}", std::process::id()));
    let time = measure(&folder, 1_000)?;
    measure(&folder, 65_530)?;
    if time > LIMIT {
        println!("1,000 materials take longer than {} ms", LIMIT.as_millis());
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}
