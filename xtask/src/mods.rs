//! Builds the code of mods. The game never does that itself, or whoever installs a mod would run
//! whatever its build script wants, long before any sandbox.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{self, Command},
};

use wit_component::ComponentEncoder;

use crate::workspace::{Package, packages};

/// What the code of mods is compiled for.
pub const MOD_TARGET: &str = "wasm32-unknown-unknown";
const PROFILE: &str = "mods";

/// Builds the code of all mods in this folder, and puts a `server.wasm` next to each. A file that
/// would not change is left alone. Mods without code are skipped.
///
/// Cargo writes its messages where they always go.
pub fn build_mods(folder: &Path) -> Result<(), String> {
    let (root, packages) = packages().map_err(|error| error.to_string())?;
    let folder = clean(folder)?;
    let is_inside = |package: &&Package| {
        let code = package.manifest.parent().and_then(|code| clean(code).ok());
        let is_code = |code: &PathBuf| code.file_name().is_some_and(|name| name == "code");
        let folder_of = |code: PathBuf| Some(code.parent()?.parent()?.to_owned());
        code.filter(is_code).and_then(folder_of) == Some(folder.clone())
    };
    let mods: Vec<_> = packages.iter().filter(is_inside).collect();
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
        .env("CARGO_ENCODED_RUSTFLAGS", short_paths(&root));
    for one in &mods {
        cargo.args(["--package", &one.name]);
    }
    let status = cargo.status();
    match status {
        Ok(status) if status.success() => {}
        Ok(_) => return Err("the code of the mods does not compile".to_owned()),
        Err(error) => return Err(format!("cannot start Cargo: {error}")),
    }

    let built = target.join(MOD_TARGET).join(PROFILE);
    for one in mods {
        let library = one.library.as_deref();
        let library = library.ok_or_else(|| format!("{} is not a library", one.name))?;
        let module = built.join(format!("{library}.wasm"));
        let folder = one.manifest.parent().and_then(Path::parent);
        let folder = folder.expect("the code is in the folder of a mod");
        pack(&module, &folder.join("server.wasm"))
            .map_err(|error| format!("{}: {error}", one.dir))?;
    }
    Ok(())
}

/// Paths in this repository begin at its root, and those of other crates with `cargo`.
fn short_paths(root: &Path) -> String {
    let separator = std::path::MAIN_SEPARATOR;
    let cargo = env::var_os("CARGO_HOME").map(PathBuf::from);
    let cargo = cargo.or_else(|| Some(env::home_dir()?.join(".cargo")));
    let mut flags = vec![format!(
        "--remap-path-prefix={}{separator}=",
        root.display()
    )];
    flags.extend(cargo.map(|cargo| format!("--remap-path-prefix={}=cargo", cargo.display())));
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
    let packed =
        packed.map_err(|error| format!("does it use `heartstead::register!`? {error:#}"))?;
    if fs::read(to).is_ok_and(|old| old == packed) {
        return Ok(());
    }
    replace(to, &packed).map_err(|error| format!("cannot write {}: {error}", to.display()))
}

/// Nobody ever sees a file that is only half there, even if several programs do this at once.
fn replace(to: &Path, content: &[u8]) -> io::Result<()> {
    let new = to.with_extension(format!("wasm.{}", process::id()));
    fs::write(&new, content)?;
    fs::rename(new, to)
}
