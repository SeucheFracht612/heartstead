//! Builds the code of mods. The game never does that itself, or whoever installs a mod would run
//! whatever its build script wants, long before any sandbox.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::atomic::{AtomicU64, Ordering},
};

use wit_component::ComponentEncoder;

use crate::workspace::{Package, packages};

/// What the code of mods is compiled for.
pub const MOD_TARGET: &str = "wasm32-unknown-unknown";
const PROFILE: &str = "mods";
/// The folders of a mod that can have code, and the file that is made of each.
pub(crate) const PARTS: [(&str, &str); 2] = [("code", "server.wasm"), ("world", "world.wasm")];

/// Builds the code of all mods in this folder, and puts a `server.wasm` or `world.wasm` next to
/// it. A file that would not change is left alone. Mods without code are skipped.
///
/// Cargo writes its messages where they always go.
pub fn build_mods(folder: &Path) -> Result<(), String> {
    let (root, packages) = packages().map_err(|error| error.to_string())?;
    let folder = clean(folder)?;
    // Which file belongs to a package, if it is the code of one of these mods.
    let file = |package: &Package| {
        let code = clean(package.manifest.parent()?).ok()?;
        let (_, built) = PARTS.iter().find(|(name, _)| code.ends_with(name))?;
        let one = code.parent()?;
        (one.parent()? == folder).then(|| one.join(built))
    };
    let mods: Vec<_> = (packages.iter())
        .filter_map(|package| Some((package, file(package)?)))
        .collect();
    if mods.is_empty() {
        return Ok(());
    }

    // Not in the usual place, because everything else would then be built again after this.
    let target = root.join("target/mods");
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .current_dir(&root)
        .args([
            "build", "--lib", "--locked", "--quiet", "--target", MOD_TARGET,
        ])
        .args(["--profile", PROFILE, "--target-dir"])
        .arg(&target)
        // Nobody who gets the mod has to know where it was built. It also makes messages short.
        .env("CARGO_ENCODED_RUSTFLAGS", compiler_flags(&root));
    for (one, _) in &mods {
        cargo.args(["--package", &one.name]);
    }
    let status = cargo.status();
    match status {
        Ok(status) if status.success() => {}
        Ok(_) => return Err("the code of the mods does not compile".to_owned()),
        Err(error) => return Err(format!("cannot start Cargo: {error}")),
    }

    let built = target.join(MOD_TARGET).join(PROFILE);
    for (one, file) in mods {
        let library = one.library.as_deref();
        let library = library.ok_or_else(|| format!("{} is not a library", one.name))?;
        let module = built.join(format!("{library}.wasm"));
        pack(&module, &file).map_err(|error| format!("{}: {error}", one.dir))?;
    }
    Ok(())
}

/// Paths in this repository begin at its root, and those of other crates with `cargo`. SIMD makes
/// rows of voxels much faster, and has the same results everywhere.
fn compiler_flags(root: &Path) -> String {
    let separator = std::path::MAIN_SEPARATOR;
    let cargo = env::var_os("CARGO_HOME").map(PathBuf::from);
    let cargo = cargo.or_else(|| Some(env::home_dir()?.join(".cargo")));
    let mut flags = vec![format!(
        "--remap-path-prefix={}{separator}=",
        root.display()
    )];
    flags.extend(cargo.map(|cargo| format!("--remap-path-prefix={}=cargo", cargo.display())));
    flags.push("-Ctarget-feature=+simd128".to_owned());
    flags.join("\x1f")
}

/// The same path for the same folder, however it is written.
fn clean(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize()
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// Turns what the compiler made into what the game reads.
fn pack(module: &Path, to: &Path) -> Result<(), String> {
    let module = fs::read(module).map_err(|error| {
        let hint = "is `crate-type = [\"cdylib\", \"rlib\"]` in its Cargo.toml?";
        format!("there is no {}: {error}; {hint}", module.display())
    })?;
    let mut encoder = ComponentEncoder::default();
    let packed = encoder.validate(true).module(&module);
    let packed = packed.and_then(|encoder| encoder.encode());
    let packed = packed.map_err(|error| {
        format!("does it use `heartstead::register!` or `register_world!`? {error:#}")
    })?;
    if fs::read(to).is_ok_and(|old| old == packed) {
        return Ok(());
    }
    replace(to, &packed).map_err(|error| format!("cannot write {}: {error}", to.display()))
}

/// Nobody ever sees a file that is only half there, even if several programs, or several threads of
/// one, do this at once.
fn replace(to: &Path, content: &[u8]) -> io::Result<()> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let new = to.with_extension(format!("wasm.{}.{count}", process::id()));
    fs::write(&new, content)?;
    fs::rename(new, to)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn many_can_replace_the_same_file_at_once() {
        let folder = env::temp_dir().join(format!("heartstead-replace-{}", process::id()));
        // An older process with the same number may have crashed.
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        let file = folder.join("world.wasm");
        let content = vec![7; 100_000];
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        replace(&file, &content).unwrap();
                        assert!(fs::read(&file).unwrap() == content);
                    }
                });
            }
        });
        let left = fs::read_dir(&folder).unwrap().count();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(left, 1, "something else was left behind");
    }
}
