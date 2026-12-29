//! Everything that a generator must not do has to be found, and called what it is.

use std::thread;

use hs_core::rng::Seed;
use hs_mod::worldgen::{Limits, Settings};
use world_tool::check::{Cause, Extent, Findings, check};

mod common;

fn found(trouble: &str) -> Findings {
    let settings = Settings {
        limits: Limits {
            chunk: 200_000_000,
            ..Settings::default().limits
        },
        ..Settings::default()
    };
    let extent = Extent {
        places: 0,
        threads: 4,
    };
    check(&common::lands(trouble), Seed(4), settings, extent).unwrap()
}

#[test]
fn nothing_is_wrong_with_a_good_generator() {
    let findings = found("nothing");
    let text = findings.to_string();
    assert!(findings.is_good(), "{text}");
    assert!(findings.chunks > 200, "{text}");
    let names = ["region", "paths", "ground", "trees", "lumps", "beginning"];
    for name in names {
        let name = format!("mods/lands/world: `Lands::{name}`");
        let lines: Vec<_> = text.lines().filter(|line| line.contains(&name)).collect();
        assert_eq!(lines.len(), 1, "{text}");
        assert!(lines[0].contains(" % "), "{text}");
    }
    assert!(
        !text.contains("WRONG") && !text.contains("MISSING"),
        "{text}"
    );
}

#[test]
fn every_mistake_is_found_and_named() {
    let cases = [
        ("terrain: remember", Cause::Memory, "the terrain"),
        ("terrain: remember for long", Cause::Memory, "the terrain"),
        ("terrain: seam", Cause::Seams, "the terrain"),
        ("features: seam", Cause::Seams, "a feature"),
        #[cfg(target_arch = "x86_64")]
        ("terrain: nan", Cause::Numbers, "the terrain"),
    ];
    // One takes a few seconds.
    thread::scope(|scope| {
        for (trouble, cause, what) in cases {
            scope.spawn(move || {
                let findings = found(trouble);
                let text = findings.to_string();
                assert!(!findings.is_good(), "{trouble}: {text}");
                let causes: Vec<_> = findings.differences.keys().copied().collect();
                assert_eq!(causes, [cause], "{trouble}: {text}");
                assert!(text.contains(&cause.to_string()), "{trouble}: {text}");
                let place = format!("{what} at ");
                assert!(text.contains(&place), "{trouble}: {text}");
                assert!(text.contains("lands:rock"), "{trouble}: {text}");
                assert!(findings.missing.is_empty(), "{trouble}: {text}");
            });
        }
    });
}

#[test]
fn whatever_is_missing_is_listed_with_the_reason() {
    for (trouble, function) in [
        ("plan: refuse", "region"),
        ("terrain: refuse", "ground"),
        ("features: refuse", "trees"),
    ] {
        let findings = found(trouble);
        let text = findings.to_string();
        assert!(!findings.is_good(), "{trouble}: {text}");
        // Everybody who needs something that is missing says the same.
        let whys: Vec<_> = findings.missing.keys().map(|why| &why[..]).collect();
        let why = format!("mods/lands/world: `Lands::{function}`: I would rather not");
        assert_eq!(whys, [why.as_str()], "{trouble}");
        assert_eq!(findings.missing[why.as_str()].len(), findings.chunks);
        assert!(text.contains(&why), "{trouble}: {text}");
        assert!(findings.differences.is_empty(), "{trouble}: {text}");
    }
}

/// Chunks can also be missing in only one of the ways.
#[test]
fn whatever_is_missing_sometimes_is_listed_too() {
    let findings = found("terrain: large");
    let text = findings.to_string();
    assert!(!findings.is_good(), "{text}");
    let (why, missing) = findings.missing.first_key_value().unwrap();
    assert!(why.contains("this is too much"), "{text}");
    assert_eq!(
        (findings.missing.len(), missing.len()),
        (1, findings.chunks)
    );
}

#[test]
fn a_world_without_a_beginning_is_not_good() {
    for trouble in ["beginning: refuse", "beginning: far"] {
        let findings = found(trouble);
        let text = findings.to_string();
        assert!(!findings.is_good(), "{trouble}: {text}");
        assert!(text.contains("`Lands::beginning`"), "{trouble}: {text}");
        assert!(findings.missing.is_empty(), "{trouble}: {text}");
    }
}
