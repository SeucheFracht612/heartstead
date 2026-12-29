use std::{env, error::Error, process::ExitCode, sync::Arc, thread};

use hs_mod::{
    Content,
    worldgen::{Settings, Worldgen},
};
use world_tool::{
    check::{Extent, check},
    options::{Command, HELP, Options},
    picture::{View, map, section},
};

/// How many random places are checked.
const PLACES: usize = 16;

fn main() -> ExitCode {
    let options = match Options::read(env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::FAILURE;
        }
    };
    match run(&options) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

/// Returns whether everything is fine.
fn run(options: &Options) -> Result<bool, Box<dyn Error>> {
    let content = Arc::new(Content::load(&options.mods)?);
    let threads = thread::available_parallelism()?.get();
    if options.command == Command::Check {
        let extent = Extent {
            places: PLACES,
            threads,
        };
        let findings = check(&content, options.seed, Settings::default(), extent)?;
        println!("{findings}");
        return Ok(findings.is_good());
    }

    let worldgen = Worldgen::load(&content, options.seed, Settings::default())?;
    let at = match options.at {
        Some(at) => at,
        None => worldgen.beginning().map_err(|why| why.to_string())?,
    };
    let view = View {
        at: [at.x(), at.y(), at.z()],
        size: options.size,
        step: options.step,
    };
    let is_map = options.command == Command::Map;
    let picture = match is_map {
        true => map(&worldgen, view, threads),
        false => section(&worldgen, view, threads),
    };
    let colors = match is_map {
        true => picture.shaded_colors(&content, options.step),
        false => picture.colors(&content),
    };
    let out = options.out.display();
    let saved = picture.save(&colors, &options.out);
    saved.map_err(|why| format!("cannot write {out}: {why}"))?;

    let count = [picture.width, colors.len() / picture.width];
    let [(x0, x1), (n0, n1)] = [0, 1].map(|axis| {
        let low = picture.low[axis];
        (low, low + count[axis] as i64 * options.step)
    });
    let other = if is_map { "z" } else { "y" };
    println!("{out} shows x from {x0} to {x1}, and {other} from {n0} to {n1}.");
    if let (true, Some((low, high))) = (is_map, picture.heights()) {
        println!("The ground is between {low} and {high} m high.");
    }
    if let Some(first) = picture.failures.first() {
        let count = picture.failures.len();
        println!("MISSING: {count} parts, which are pink. The first one: {first}");
    }
    Ok(picture.failures.is_empty())
}
