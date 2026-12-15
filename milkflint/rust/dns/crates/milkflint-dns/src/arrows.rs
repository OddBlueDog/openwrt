//! The workspace's shape, held to the table of blocks below (`ROWS`).
//!
//! The blocks stay lego only while the arrows between them stay as drawn:
//! which crate may depend on which, which must build without `std` or
//! without an allocator, and that `unsafe`, the clock, the random source,
//! the environment and threads are reachable from `mfdns-sys` alone. The
//! compiler enforces each of those once it is declared; this test fails
//! when a declaration is changed or dropped.

#![expect(
    clippy::disallowed_methods,
    reason = "the test reads the workspace's own manifests and sources"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The most a crate may link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Links {
    /// `core` only: no allocator anywhere in the crate.
    Core,
    /// `core` and `alloc`.
    Alloc,
    /// The standard library.
    Std,
}

/// One row of the table.
struct Row {
    name: &'static str,
    links: Links,
    /// Everything the crate may name under `[dependencies]`.
    may_depend_on: &'static [&'static str],
}

/// The only crate that talks to the operating system.
const SYS: &str = "mfdns-sys";
/// The binary: it wires every other crate together.
const BINARY: &str = "milkflint-dns";

const ROWS: &[Row] = &[
    Row {
        name: "mfdns-types",
        links: Links::Core,
        may_depend_on: &[],
    },
    Row {
        name: "mfdns-wire",
        links: Links::Core,
        may_depend_on: &[],
    },
    Row {
        name: "mfdns-index",
        links: Links::Core,
        may_depend_on: &["mfdns-types"],
    },
    Row {
        name: "mfdns-rules",
        links: Links::Alloc,
        may_depend_on: &["mfdns-types"],
    },
    Row {
        name: "mfdns-policy",
        links: Links::Core,
        may_depend_on: &["mfdns-wire", "mfdns-index"],
    },
    Row {
        name: "mfdns-stats",
        links: Links::Alloc,
        may_depend_on: &[],
    },
    Row {
        name: "mfdns-ctl",
        links: Links::Alloc,
        may_depend_on: &[],
    },
    Row {
        name: "mfdns-front",
        links: Links::Alloc,
        may_depend_on: &["mfdns-wire", "mfdns-policy", "mfdns-stats", "mfdns-ctl"],
    },
    Row {
        name: "mfdns-build",
        links: Links::Std,
        may_depend_on: &["mfdns-rules", "mfdns-index", "thiserror"],
    },
    Row {
        name: "mfdns-fetch",
        links: Links::Std,
        may_depend_on: &["miniz_oxide"],
    },
    Row {
        name: SYS,
        links: Links::Std,
        may_depend_on: &["nix", "getrandom", "thiserror"],
    },
];

/// `rust/dns/crates`.
fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

/// The names of the crates that exist today, sorted.
fn present() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(crates_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| crates_dir().join(name).join("Cargo.toml").is_file())
        .collect();
    names.sort();
    names
}

/// What `manifest` names in every dependency table that reaches the shipped
/// crate: `[dependencies]`, `[build-dependencies]` and their per-target
/// forms. `[dev-dependencies]` are for tests and are not arrows.
fn dependencies(manifest: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    // true inside a table whose keys are dependency names
    let mut names = false;
    for line in manifest.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            let header = header.trim_end_matches(']');
            let table = header
                .rsplit_once("dependencies")
                .filter(|_| !header.contains("dev-dependencies"));
            // `[dependencies.name]` names one in the header; its keys are
            // that dependency's own fields
            names = table.is_some_and(|(_, after)| after.is_empty());
            if let Some(name) = table.and_then(|(_, after)| after.strip_prefix('.')) {
                let _: bool = found.insert(name.trim_matches('"').to_owned());
            }
        } else if names
            && !line.starts_with('#')
            && let Some((key, _)) = line.split_once('=')
        {
            // `name = ...` or `name.workspace = true`
            let name = key.split('.').next().unwrap().trim().trim_matches('"');
            let _: bool = found.insert(name.to_owned());
        }
    }
    found
}

/// Every `.rs` file under `dir`, with its text.
fn sources(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = fs::read_to_string(&path).unwrap();
                out.push((path, text));
            }
        }
    }
    out
}

/// The crate's root file: `src/lib.rs`, or `src/main.rs` for the binary.
fn root_file(name: &str) -> String {
    let src = crates_dir().join(name).join("src");
    fs::read_to_string(src.join("lib.rs"))
        .or_else(|_| fs::read_to_string(src.join("main.rs")))
        .unwrap()
}

#[test]
fn the_dependency_parser_reads_every_table_that_ships() {
    let manifest = "
        [package]
        name = \"x\"
        [dependencies]
        mfdns-wire.workspace = true
        nix = { version = \"1\" }
        # thiserror = \"2\"
        [dependencies.getrandom]
        version = \"0.4\"
        [target.'cfg(unix)'.dependencies]
        libc = \"0.2\"
        [build-dependencies]
        cc = \"1\"
        [dev-dependencies]
        proptest.workspace = true
        [lints]
        workspace = true
    ";
    let found: Vec<String> = dependencies(manifest).into_iter().collect();
    assert_eq!(found, ["cc", "getrandom", "libc", "mfdns-wire", "nix"]);
}

#[test]
fn every_crate_has_a_row_in_the_plan() {
    for name in present() {
        assert!(
            name == BINARY || ROWS.iter().any(|row| row.name == name),
            "{name} is not in the table of blocks (ROWS)"
        );
    }
}

#[test]
fn no_crate_depends_on_more_than_its_row_allows() {
    let present = present();
    for name in &present {
        let manifest = fs::read_to_string(crates_dir().join(name).join("Cargo.toml")).unwrap();
        let allowed: BTreeSet<String> = if name == BINARY {
            // the binary wires all of them, and nothing from outside
            present
                .iter()
                .filter(|other| *other != BINARY)
                .cloned()
                .collect()
        } else {
            let row = ROWS.iter().find(|row| row.name == name).unwrap();
            row.may_depend_on
                .iter()
                .map(|dep| (*dep).to_owned())
                .collect()
        };
        let extra: Vec<String> = dependencies(&manifest)
            .difference(&allowed)
            .cloned()
            .collect();
        assert!(extra.is_empty(), "{name} may not depend on {extra:?}");
    }
}

#[test]
fn the_pure_crates_are_no_std_and_only_some_may_allocate() {
    for row in ROWS
        .iter()
        .filter(|row| present().iter().any(|name| name == row.name))
    {
        let dir = crates_dir().join(row.name).join("src");
        if row.links != Links::Std {
            assert!(
                root_file(row.name).contains("#![no_std]"),
                "{} must be #![no_std]",
                row.name
            );
        }
        if row.links == Links::Core {
            for (path, text) in sources(&dir) {
                assert!(
                    !text.contains("extern crate alloc"),
                    "{} may not allocate ({})",
                    row.name,
                    path.display()
                );
            }
        }
    }
}

#[test]
fn unsafe_and_the_outside_world_stay_inside_sys() {
    for name in present().iter().filter(|name| *name != SYS) {
        assert!(
            root_file(name).contains("#![forbid(unsafe_code)]"),
            "{name} must forbid unsafe code at its root"
        );
        for (path, text) in sources(&crates_dir().join(name).join("src")) {
            // this file names the lints in order to forbid them
            if path.ends_with("milkflint-dns/src/arrows.rs") {
                continue;
            }
            for lint in ["disallowed_methods", "disallowed_types"] {
                assert!(
                    !text.contains(lint),
                    "{} lifts clippy::{lint}: only {SYS} may reach what clippy.toml disallows",
                    path.display()
                );
            }
        }
    }
}
