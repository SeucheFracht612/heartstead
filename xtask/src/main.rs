//! Project commands. Run `cargo xtask check` before every push; CI runs the same thing.

mod rules;

use std::{
    path::Path,
    process::{Command, ExitCode},
};

use rules::{Crate, Dep};
use serde_json::Value;

/// A check's name, and the function that says whether it passed.
type Step = (&'static str, fn() -> bool);

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("check") => check(),
        _ => {
            eprintln!("usage: cargo xtask check");
            ExitCode::FAILURE
        }
    }
}

/// Runs every check, even after one fails, so a single run shows all problems.
fn check() -> ExitCode {
    let steps: [Step; 4] = [
        ("dependency rules", dependency_rules),
        ("formatting", || cargo(&["fmt", "--all", "--check"])),
        ("lints", || {
            cargo(&[
                "clippy",
                "--workspace",
                "--all-targets",
                "--locked",
                "--",
                "-D",
                "warnings",
            ])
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

fn cargo(args: &[&str]) -> bool {
    Command::new(env!("CARGO"))
        .args(args)
        .status()
        .is_ok_and(|status| status.success())
}

fn dependency_rules() -> bool {
    let crates = match workspace_crates() {
        Ok(crates) => crates,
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

fn workspace_crates() -> Result<Vec<Crate>, Box<dyn std::error::Error>> {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version=1", "--no-deps"])
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into());
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let root = Path::new(text(&metadata, "workspace_root")?);
    let packages = metadata["packages"].as_array().ok_or("no packages")?;

    let mut crates = Vec::new();
    for package in packages {
        let manifest = Path::new(text(package, "manifest_path")?);
        let dir = manifest
            .parent()
            .ok_or("manifest without a directory")?
            .strip_prefix(root)?;
        let mut deps = Vec::new();
        for dep in package["dependencies"]
            .as_array()
            .ok_or("no dependencies")?
        {
            // Only dependencies on other crates in this repository have a path.
            if dep["path"].is_string() {
                deps.push(Dep {
                    name: text(dep, "name")?.to_owned(),
                    test_only: dep["kind"] == "dev",
                });
            }
        }
        crates.push(Crate {
            name: text(package, "name")?.to_owned(),
            dir: dir.to_string_lossy().replace('\\', "/"),
            deps,
            uses_workspace_lints: uses_workspace_lints(&std::fs::read_to_string(manifest)?),
        });
    }
    Ok(crates)
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("`{key}` is missing from cargo metadata"))
}

/// Cargo does not report this in its metadata, so it is read from the manifest.
fn uses_workspace_lints(manifest: &str) -> bool {
    let mut in_lints = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_lints = line == "[lints]";
        } else if in_lints && line.replace(' ', "") == "workspace=true" {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_lints_setting_only_in_its_own_section() {
        assert!(uses_workspace_lints(
            "[package]\nname = \"a\"\n\n[lints]\nworkspace = true\n"
        ));
        assert!(!uses_workspace_lints("[lints.rust]\nworkspace = true\n"));
        assert!(!uses_workspace_lints(
            "[package]\nversion.workspace = true\nworkspace = true\n"
        ));
    }

    #[test]
    fn reads_this_workspace() {
        let crates = workspace_crates().unwrap();
        let core = crates.iter().find(|c| c.name == "hs_core").unwrap();
        assert_eq!(core.dir, "engine/hs_core");
        assert!(core.uses_workspace_lints);
    }
}
