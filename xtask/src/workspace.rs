//! Reads which crates there are.

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::Value;

/// A crate of the workspace.
#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    /// Absolute.
    pub manifest: PathBuf,
    /// Its directory, seen from the root of the workspace, with forward slashes.
    pub dir: String,
    /// What the compiler calls its library.
    pub library: Option<String>,
    pub deps: Vec<Dep>,
    pub uses_workspace_lints: bool,
}

impl Package {
    /// Whether it is the code of a mod. Some mods only exist for tests of the SDK.
    pub fn is_mod(&self) -> bool {
        let folders = ["mods/", "sdk/tests/mods/"];
        folders.iter().any(|folder| self.dir.starts_with(folder))
    }
}

/// A direct dependency on another crate of the workspace.
#[derive(Debug, Clone)]
pub struct Dep {
    pub name: String,
    pub test_only: bool,
}

/// All crates of the workspace, and its root.
pub fn packages() -> Result<(PathBuf, Vec<Package>), Box<dyn Error>> {
    // Otherwise, tests would get the workspace of whoever has started them.
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version=1", "--no-deps"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into());
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let root = Path::new(text(&metadata, "workspace_root")?);
    let list = metadata["packages"].as_array().ok_or("no packages")?;

    let mut packages = Vec::new();
    for package in list {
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
        let targets = package["targets"].as_array().ok_or("no targets")?;
        let is_library = |target: &&Value| {
            let kinds = target["kind"].as_array();
            kinds.is_some_and(|kinds| kinds.iter().any(|kind| kind == "cdylib" || kind == "lib"))
        };
        let library = targets.iter().find(is_library);
        packages.push(Package {
            name: text(package, "name")?.to_owned(),
            manifest: manifest.to_owned(),
            dir: dir.to_string_lossy().replace('\\', "/"),
            library: library
                .map(|library| text(library, "name").map(str::to_owned))
                .transpose()?,
            deps,
            uses_workspace_lints: uses_workspace_lints(&fs::read_to_string(manifest)?),
        });
    }
    Ok((root.to_owned(), packages))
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
        let (root, packages) = packages().unwrap();
        let core = packages.iter().find(|one| one.name == "hs_core").unwrap();
        assert_eq!(core.dir, "engine/hs_core");
        assert_eq!(core.library.as_deref(), Some("hs_core"));
        assert!(core.uses_workspace_lints);
        assert!(root.join("CLAUDE.md").is_file());
    }
}
