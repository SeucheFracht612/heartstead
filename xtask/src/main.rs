//! Project commands. Run `cargo xtask check` before every push; CI runs the same thing.

mod rules;

use std::{
    path::Path,
    process::{Command, ExitCode},
};

use xtask::{MOD_TARGET, build_mods, packages};

/// A check's name, and the function that says whether it passed.
type Step = (&'static str, fn() -> bool);

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(),
        Some("play") => play(&args[1..]),
        Some("mods") => mods(),
        Some("world") => world(&args[1..]),
        _ => {
            eprintln!(
                "usage: cargo xtask <command>\n\n\
                 check   run every check\n\
                 play    build the mods, start the game, and build them again whenever their code\n        \
                 changes; the game gets all other arguments, such as --help\n\
                 mods    build the code of the mods in `mods`\n\
                 world   build the mods, and draw or check the world that they make; `--help`\n        \
                 lists what it can do"
            );
            ExitCode::FAILURE
        }
    }
}

fn mods() -> ExitCode {
    match build_mods(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../mods")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Draws or checks a world. The tool gets these arguments.
fn world(args: &[String]) -> ExitCode {
    if mods() != ExitCode::SUCCESS {
        return ExitCode::FAILURE;
    }
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let tool = [
        "run",
        "--quiet",
        "--release",
        "--package",
        "world_tool",
        "--",
    ];
    match cargo(&[&tool, &args[..]].concat()) {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    }
}

fn play(args: &[String]) -> ExitCode {
    match xtask::play(args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs every check, even after one fails, so a single run shows all problems.
fn check() -> ExitCode {
    let steps: [Step; 6] = [
        ("dependency rules", dependency_rules),
        ("formatting", || cargo(&["fmt", "--all", "--check"])),
        ("lints", || clippy(&["--workspace", "--all-targets"])),
        ("lints of mods in a sandbox", || {
            clippy_mods(&["--target", MOD_TARGET])
        }),
        // Without anything that only the rest of the workspace turns on.
        ("lints of mods on their own", || {
            clippy_mods(&["--all-targets"])
        }),
        ("tests", || {
            cargo(&["test", "--workspace", "--locked", "--no-fail-fast"])
        }),
    ];
    let mut failed = Vec::new();
    for (name, run) in steps {
        println!("== {name}");
        if !run() {
            failed.push(name);
        }
    }
    if failed.is_empty() {
        println!("== all checks passed");
        ExitCode::SUCCESS
    } else {
        println!("== FAILED: {}", failed.join(", "));
        ExitCode::FAILURE
    }
}

/// The SDK is not listed, because mods bring it along.
fn clippy_mods(args: &[&str]) -> bool {
    let crates = match packages() {
        Ok((_, crates)) => crates,
        Err(error) => {
            println!("cannot read the workspace: {error}");
            return false;
        }
    };
    let mods = crates.iter().filter(|krate| krate.is_mod());
    let mods = mods.flat_map(|krate| ["--package", krate.name.as_str()]);
    clippy(&mods.chain(args.iter().copied()).collect::<Vec<_>>())
}

fn clippy(args: &[&str]) -> bool {
    let end = ["--locked", "--", "-D", "warnings"];
    cargo(&[&["clippy"], args, &end].concat())
}

fn cargo(args: &[&str]) -> bool {
    Command::new(env!("CARGO"))
        .args(args)
        .status()
        .is_ok_and(|status| status.success())
}

fn dependency_rules() -> bool {
    let crates = match packages() {
        Ok((_, crates)) => crates,
        Err(error) => {
            println!("cannot read the workspace: {error}");
            return false;
        }
    };
    let found = rules::violations(&crates);
    for line in &found {
        println!("{line}");
    }
    found.is_empty()
}
