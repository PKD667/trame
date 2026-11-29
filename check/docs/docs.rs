//! The documents agree with the tree: every public name at the crate root is listed in INTERFACE.md's
//! surface table, and no file cites the removed specification by its old name. Not a test of the
//! crate: it reads the whole tracked tree (the `docs` check of nix/checks.nix compiles it with plain
//! `rustc --test` over that tree), which the crate's sandboxed source does not contain.

use std::path::Path;

/// Every `pub fn` and `pub use` exported by the math modules, from the source text.
fn math_exports(file: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in std::fs::read_to_string(file).expect("a math module is readable").lines() {
        if let Some(rest) = line.strip_prefix("pub use ") {
            let tail = rest.trim_end_matches(';').rsplit("::").next().unwrap_or("");
            for n in tail.trim_start_matches('{').trim_end_matches('}').split(',') {
                let n = n.trim();
                if !n.is_empty() && n != "*" && !n.starts_with("__") {
                    names.push(n.to_string());
                }
            }
        } else if let Some(rest) = line.strip_prefix("pub fn ") {
            let name = rest.split(['(', '<', ' ']).next().unwrap_or("").trim().to_string();
            if !name.is_empty() && !name.starts_with("__") {
                names.push(name);
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

/// The names `lib.rs` exports at the crate root, from its `pub use` lines. Hidden names (`__`) and
/// `bytemuck` are internal; `math` is checked by its functions' rows.
fn exported() -> Vec<String> {
    let root = env!("CARGO_MANIFEST_DIR");
    let lib = std::fs::read_to_string(format!("{root}/src/lib.rs")).expect("lib.rs is readable");
    let mut names = Vec::new();
    // Root-level lines only: an indented `pub use` is inside a hidden module.
    for line in lib.lines() {
        let Some(rest) = line.strip_prefix("pub use ") else { continue };
        let rest = rest.trim_end_matches(';');
        // Hidden items (`__` names, #[doc(hidden)]) are not surface.
        if rest.contains(" as __") {
            continue;
        }
        let tail = rest.rsplit("::").next().unwrap_or(rest);
        let inner = tail.trim_start_matches('{').trim_end_matches('}');
        names.extend(inner.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty() && !n.starts_with("__")));
    }
    names.sort();
    names.dedup();
    names
}

#[test]
fn interface_lists_every_export() {
    let root = env!("CARGO_MANIFEST_DIR");
    let doc = std::fs::read_to_string(format!("{root}/INTERFACE.md")).expect("INTERFACE.md is readable");
    let table: Vec<&str> = doc.lines().filter(|l| l.starts_with("| `")).collect();
    let names = exported();
    assert!(names.len() > 20, "lib.rs exports were not found: {names:?}");
    let missing: Vec<&String> = names
        .iter()
        .filter(|n| {
            let first_cell = |l: &&str| l.split('|').nth(1).unwrap_or("").to_string();
            !table.iter().any(|l| {
                let cell = first_cell(l);
                cell.contains(&format!("`{n}`"))
                    || cell.contains(&format!("`{n}("))
                    || cell.contains(&format!("`{n}!("))
                    || cell.contains(&format!("`{n}::"))
                    || cell.contains(&format!("`{n}<"))
                    || cell.contains(&format!("::{n}]"))
                    || cell.contains(&format!("::{n}("))
                    || cell.contains(&format!("trame::{n}"))
            })
        })
        .collect();
    assert!(missing.is_empty(), "INTERFACE.md's surface table lacks {missing:?}");
}

fn scan(dir: &Path, needle: &str, hits: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).expect("a directory of the tree is readable") {
        let e = e.expect("a directory entry is readable");
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "target" || name.starts_with('.') || name == "result" {
            continue;
        }
        if p.is_dir() {
            scan(&p, needle, hits);
        } else if let Ok(text) = std::fs::read_to_string(&p) {
            for (i, line) in text.lines().enumerate() {
                if line.contains(needle) {
                    hits.push(format!("{}:{}", p.display(), i + 1));
                }
            }
        }
    }
}

#[test]
fn no_file_cites_the_old_spec() {
    let root = env!("CARGO_MANIFEST_DIR");
    let needle = ["spec", ".md"].concat();
    let mut hits = Vec::new();
    scan(Path::new(root), &needle, &mut hits);
    assert!(hits.is_empty(), "these lines cite {needle}, which is now INTERFACE.md: {hits:?}");
}

/// Whether INTERFACE.md names `name` as a math function: a cell like `` `math::f64::exp` `` or a group
/// like `` `math::f64::{exp, ln, ...}` `` or `` `math::f32::{sqrt, ..., round_ties_even}` ``.
fn math_named(doc: &str, prefix: &str, name: &str) -> bool {
    let wanted = format!("{prefix}{name}");
    for line in doc.lines() {
        if !line.contains("| `math::") {
            continue;
        }
        // A row's first cell holds one or more `` `math::fxx::{...}` `` groups; take each backticked span.
        for span in line.split('`').skip(1).step_by(2) {
            if let Some(braces) = span.strip_prefix(prefix).and_then(|rest| rest.strip_prefix('{')) {
                // A group: every name in the braces is documented.
                let list = braces.trim_end_matches('}');
                if list.split(',').any(|n| n.trim() == name) {
                    return true;
                }
            } else if span == wanted {
                // A single name: `` `math::f64::exp` ``.
                return true;
            }
        }
    }
    false
}

#[test]
fn interface_lists_every_math_function() {
    let root = env!("CARGO_MANIFEST_DIR");
    let doc = std::fs::read_to_string(format!("{root}/INTERFACE.md")).expect("INTERFACE.md is readable");
    // mod.rs plus every module it re-exports wholesale: a name defined in such a module (wide.rs, and
    // slice.rs once the SIMD slice functions land) never appears in mod.rs's own text, so its file is
    // scanned too, when it exists.
    const MATH_FILES: [&str; 5] = [
        "src/math/f64/mod.rs",
        "src/math/f64/slice.rs",
        "src/math/f32/mod.rs",
        "src/math/f32/slice.rs",
        "src/math/f32/wide.rs",
    ];
    let missing: Vec<String> = MATH_FILES
        .iter()
        .filter(|f| Path::new(&format!("{root}/{f}")).is_file())
        .flat_map(|f| math_exports(&format!("{root}/{f}")))
        .filter(|n| n != "*" && !math_named(&doc, "math::f64::", n) && !math_named(&doc, "math::f32::", n))
        .collect();
    assert!(missing.is_empty(), "INTERFACE.md's math rows lack {missing:?}");
}

#[test]
fn interface_lists_every_public_system_item() {
    let root = env!("CARGO_MANIFEST_DIR");
    let doc = std::fs::read_to_string(format!("{root}/INTERFACE.md")).expect("INTERFACE.md is readable");
    let src = std::fs::read_to_string(format!("{root}/src/system.rs")).expect("system.rs is readable");
    let items: Vec<String> = src
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("pub fn ").or_else(|| l.strip_prefix("pub struct "))?;
            let name = rest.split(['(', '<', ' ']).next()?.trim();
            (!name.starts_with("__")).then(|| name.to_string())
        })
        .collect();
    assert!(!items.is_empty(), "system.rs's public items were not found");
    let missing: Vec<&String> = items.iter().filter(|n| !doc.contains(&format!("system::{n}"))).collect();
    assert!(missing.is_empty(), "INTERFACE.md's surface table lacks system::{missing:?}");
}

#[test]
fn readme_documents_every_cli_subcommand() {
    let root = env!("CARGO_MANIFEST_DIR");
    let cli = std::fs::read_to_string(format!("{root}/crates/cli/trame")).expect("the CLI is readable");
    let readme = std::fs::read_to_string(format!("{root}/README.md")).expect("README.md is readable");
    // The subcommands the CLI dispatches on: the line `not in ("build", ...)`.
    let dispatch = cli.lines().find(|l| l.contains("not in (")).expect("the CLI's dispatch line is there");
    let subs: Vec<&str> = dispatch
        .rsplit('(')
        .next()
        .and_then(|s| s.split(')').next())
        .unwrap_or("")
        .split(',')
        .map(|s| s.trim().trim_matches('"'))
        .filter(|s| !s.is_empty())
        .collect();
    assert!(subs.len() >= 4, "the CLI's subcommands were not found: {subs:?}");
    let missing: Vec<&str> = subs
        .into_iter()
        // The README's CLI block writes `nix run .#trame -- build`; the prose writes `trame backends`.
        .filter(|s| !readme.contains(&format!("trame {s}")) && !readme.contains(&format!("trame -- {s}")))
        .collect();
    assert!(missing.is_empty(), "README.md does not document the CLI subcommands {missing:?}");
}

#[test]
fn readme_links_importing_and_debug_docs() {
    let root = env!("CARGO_MANIFEST_DIR");
    let readme = std::fs::read_to_string(format!("{root}/README.md")).expect("README.md is readable");
    for doc in ["importing", "debug"] {
        let path = format!("{root}/docs/{doc}.md");
        assert!(Path::new(&path).is_file(), "docs/{doc}.md does not exist");
        assert!(readme.contains(&format!("docs/{doc}.md")), "README.md does not link docs/{doc}.md");
    }
}
