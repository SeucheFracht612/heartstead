//! Which crates may depend on which. See section 7 of the architecture overview.

use std::collections::{HashSet, VecDeque};

use xtask::Package;

/// Crates that may set their own lints. The workspace lints forbid `unsafe`, which every call to
/// Vulkan needs. The SDK contains generated code that connects a mod to the engine.
const OWN_LINTS: &[&str] = &["hs_render_vk", "heartstead"];

/// Describes every broken rule in one line each.
pub fn violations(crates: &[Package]) -> Vec<String> {
    let mut found = Vec::new();
    for krate in crates {
        let name = &krate.name;

        if name == "hs_core" {
            for dep in &krate.deps {
                found.push(format!(
                    "hs_core must not depend on workspace crates, but uses {}",
                    dep.name
                ));
            }
        }

        if krate.dir.starts_with("engine/") || krate.dir == "apps/server" {
            for path in paths_to(crates, krate, true, Package::is_mod) {
                found.push(format!("the engine must not depend on mods: {path}"));
            }
        }

        if krate.dir == "apps/server" {
            for path in paths_to(crates, krate, false, is_client_only) {
                found.push(format!(
                    "the dedicated server must not contain client code: {path}"
                ));
            }
        }

        if krate.is_mod() {
            for dep in &krate.deps {
                if dir_of(crates, &dep.name) != Some("sdk") {
                    found.push(format!(
                        "mods may only use the sdk, but {name} uses {}",
                        dep.name
                    ));
                }
            }
        }

        if !krate.uses_workspace_lints && !OWN_LINTS.contains(&name.as_str()) {
            found.push(format!(
                "{name} does not use the workspace lints; add `[lints] workspace = true`"
            ));
        }
    }
    found
}

fn is_client_only(krate: &Package) -> bool {
    matches!(krate.name.as_str(), "hs_client" | "hs_ui" | "hs_audio")
        || krate.name.starts_with("hs_render")
}

fn dir_of<'a>(crates: &'a [Package], name: &str) -> Option<&'a str> {
    crates
        .iter()
        .find(|c| c.name == name)
        .map(|c| c.dir.as_str())
}

/// One readable path, like `a -> b -> c`, to each crate matching `forbidden`.
///
/// Test-only dependencies of `from` itself count if `own_tests` is set. Those of crates further
/// along never do, because Cargo does not build them for a dependent.
fn paths_to(
    crates: &[Package],
    from: &Package,
    own_tests: bool,
    forbidden: impl Fn(&Package) -> bool,
) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = HashSet::from([from.name.as_str()]);
    let mut open = VecDeque::from([(from, from.name.clone())]);
    while let Some((krate, path)) = open.pop_front() {
        for dep in &krate.deps {
            let counts = !dep.test_only || (own_tests && krate.name == from.name);
            if !counts || !seen.insert(&dep.name) {
                continue;
            }
            let Some(next) = crates.iter().find(|c| c.name == dep.name) else {
                continue;
            };
            let path = format!("{path} -> {}", next.name);
            if forbidden(next) {
                found.push(path);
            } else {
                open.push_back((next, path));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use xtask::Dep;

    use super::*;

    fn krate(dir: &str, deps: &[&str]) -> Package {
        Package {
            name: dir.rsplit('/').next().unwrap().to_owned(),
            manifest: PathBuf::new(),
            dir: dir.to_owned(),
            library: None,
            deps: deps
                .iter()
                .map(|name| Dep {
                    name: name.trim_start_matches("test:").to_owned(),
                    test_only: name.starts_with("test:"),
                })
                .collect(),
            uses_workspace_lints: true,
        }
    }

    #[track_caller]
    fn assert_one(crates: &[Package], mentions: &[&str]) {
        let found = violations(crates);
        assert_eq!(found.len(), 1, "{found:?}");
        for word in mentions {
            assert!(found[0].contains(word), "{word:?} missing in {found:?}");
        }
    }

    #[test]
    fn a_legal_workspace_passes() {
        let crates = [
            krate("engine/hs_core", &[]),
            krate("engine/hs_render", &["hs_core"]),
            krate("engine/hs_server", &["hs_core"]),
            krate("engine/hs_client", &["hs_core", "hs_render"]),
            krate("apps/server", &["hs_server"]),
            krate("apps/client", &["hs_client", "hs_server"]),
            krate("sdk", &[]),
            krate("mods/sandbox", &["sdk"]),
            krate("xtask", &[]),
        ];
        assert_eq!(violations(&crates), Vec::<String>::new());
    }

    #[test]
    fn core_depends_on_no_other_crate() {
        let crates = [
            krate("engine/hs_core", &["hs_world"]),
            krate("engine/hs_world", &[]),
        ];
        assert_one(&crates, &["hs_core", "hs_world"]);
    }

    #[test]
    fn engine_never_depends_on_a_mod_even_in_tests() {
        let crates = [
            krate("engine/hs_sim", &["test:sandbox"]),
            krate("mods/sandbox", &[]),
        ];
        assert_one(&crates, &["hs_sim", "sandbox"]);
    }

    #[test]
    fn dedicated_server_does_not_reach_rendering_through_another_crate() {
        let crates = [
            krate("engine/hs_render_vk", &[]),
            krate("engine/hs_sim", &["hs_render_vk"]),
            krate("apps/server", &["hs_sim"]),
        ];
        assert_one(&crates, &["server -> hs_sim -> hs_render_vk"]);
    }

    #[test]
    fn dedicated_server_stays_clear_of_client_ui_and_audio() {
        for name in ["hs_client", "hs_ui", "hs_audio", "hs_render"] {
            let crates = [
                krate(&format!("engine/{name}"), &[]),
                krate("apps/server", &[name]),
            ];
            assert_one(&crates, &["server", name]);
        }
    }

    #[test]
    fn test_only_dependencies_do_not_reach_the_server_binary() {
        let crates = [
            krate("engine/hs_client", &[]),
            krate("engine/hs_net", &["test:hs_client"]),
            krate("apps/server", &["hs_net"]),
        ];
        assert_eq!(violations(&crates), Vec::<String>::new());
    }

    #[test]
    fn mods_use_only_the_sdk() {
        let crates = [
            krate("engine/hs_world", &[]),
            krate("sdk", &[]),
            krate("mods/sandbox", &["sdk", "hs_world"]),
        ];
        assert_one(&crates, &["sandbox", "hs_world"]);
        // Test mods follow the same rules as real ones.
        let crates = [
            krate("sdk", &["test:actions"]),
            krate("sdk/tests/mods/actions", &["sdk", "trouble"]),
            krate("sdk/tests/mods/trouble", &["sdk"]),
        ];
        assert_one(&crates, &["actions", "trouble"]);
        let crates = [
            krate("engine/hs_mod", &["test:actions"]),
            krate("sdk/tests/mods/actions", &[]),
        ];
        assert_one(&crates, &["hs_mod", "actions"]);
    }

    #[test]
    fn every_crate_uses_the_workspace_lints() {
        let mut plain = krate("engine/hs_net", &[]);
        plain.uses_workspace_lints = false;
        assert_one(&[plain], &["hs_net", "lints"]);
    }

    #[test]
    fn only_the_vulkan_crate_may_use_unsafe_code() {
        let mut vulkan = krate("engine/hs_render_vk", &[]);
        vulkan.uses_workspace_lints = false;
        assert_eq!(violations(&[vulkan]), Vec::<String>::new());
        // Not even one with a similar name.
        let mut other = krate("engine/hs_render", &[]);
        other.uses_workspace_lints = false;
        assert_one(&[other], &["hs_render ", "lints"]);
    }

    #[test]
    fn a_dependency_cycle_through_tests_does_not_hang() {
        let crates = [
            krate("engine/hs_a", &["hs_b"]),
            krate("engine/hs_b", &["test:hs_a"]),
        ];
        assert_eq!(violations(&crates), Vec::<String>::new());
    }
}
