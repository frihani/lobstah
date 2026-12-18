//! Crate layer rules: which workspace crates each crate may depend on, and that `lobstah-core` stays `no_std`.

mod common;

use std::collections::BTreeMap;

/// Each workspace crate and the workspace crates it may depend on. The binary, `lobstah`, may use all.
const RULES: &[(&str, &[&str])] = &[
    ("lobstah-core", &[]),
    ("lobstah-delivery", &["lobstah-core"]),
    ("lobstah-tasks", &["lobstah-core"]),
    ("lobstah-telegram", &["lobstah-core", "lobstah-delivery"]),
    ("lobstah-chat", &["lobstah-core", "lobstah-tasks", "lobstah-delivery"]),
    ("lobstah-database", &["lobstah-core", "lobstah-tasks"]),
    ("lobstah-tmux", &["lobstah-core", "lobstah-tasks"]),
    ("lobstah-claude", &["lobstah-rpc"]),
    ("lobstah-rpc", &[]),
    ("lobstah-e2e", &[]),
    ("lobstah-tidy", &[]),
];

const BIN: &str = "lobstah";

/// Package name to the names of its normal and build dependencies (not dev-dependencies).
type Deps = BTreeMap<String, Vec<String>>;

/// One line per broken rule. Empty when the map is clean.
fn check(deps: &Deps) -> Vec<String> {
    let rule = |pkg: &str| RULES.iter().find(|(p, _)| *p == pkg).map(|(_, a)| *a);
    let named = |pkg: &str| deps.get(pkg).cloned().unwrap_or_default();
    let edges = deps.iter().filter(|(pkg, _)| pkg.as_str() != BIN).flat_map(|(pkg, list)| {
        let allowed = rule(pkg).unwrap_or(&[]);
        list.iter().filter(|d| d.starts_with("lobstah") && !allowed.contains(&d.as_str())).map(move |d| {
            let shown = if allowed.is_empty() { "none".to_owned() } else { allowed.join(" ") };
            format!("{pkg} must not depend on {d} (allowed: {shown}).")
        })
    });
    let core = named("lobstah-core");
    let core_line =
        (!core.is_empty()).then(|| format!("lobstah-core must have no dependencies, found: {}", core.join(" ")));
    let tasks = named("lobstah-tasks");
    let tasks_line = (deps.contains_key("lobstah-tasks") && tasks != ["lobstah-core"])
        .then(|| format!("lobstah-tasks must depend on lobstah-core only, found: {}", tasks.join(" ")));
    let unknown = deps
        .keys()
        .filter(|p| p.as_str() != BIN && rule(p).is_none())
        .map(|p| format!("{p} is a workspace package with no row in the layers table."));
    edges.chain(core_line).chain(tasks_line).chain(unknown).collect()
}

/// The workspace map from `cargo metadata`.
fn workspace() -> Result<Deps, String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let out = std::process::Command::new(cargo)
        .args(["metadata", "--no-deps", "--format-version", "1", "--offline"])
        .current_dir(common::root())
        .output()
        .map_err(|e| format!("run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let name = |v: &serde_json::Value| v["name"].as_str().map(str::to_owned).ok_or("a name is missing");
    meta["packages"]
        .as_array()
        .ok_or("no packages")?
        .iter()
        .map(|p| {
            let deps = p["dependencies"].as_array().ok_or("no dependencies list")?;
            let names = deps.iter().filter(|d| d["kind"] != "dev").map(name).collect::<Result<_, _>>()?;
            Ok((name(p)?, names))
        })
        .collect()
}

#[test]
fn the_workspace_keeps_its_layers() {
    let broken = check(&workspace().unwrap());
    assert!(broken.is_empty(), "{}", broken.join("\n"));
}

/// A clean map, with `extra` added to it.
fn map(extra: &[(&str, &str)]) -> Deps {
    let base = RULES.iter().map(|(p, a)| ((*p).to_owned(), a.iter().map(|d| (*d).to_owned()).collect()));
    let mut deps: Deps = base.collect(); // no-mut: the extra edges are added in place
    for (pkg, dep) in extra {
        deps.entry((*pkg).to_owned()).or_default().push((*dep).to_owned());
    }
    deps
}

#[test]
fn a_clean_map_passes_and_each_forbidden_edge_fails() {
    assert_eq!(check(&map(&[])), Vec::<String>::new());
    for (pkg, dep) in [
        ("lobstah-delivery", "lobstah-tasks"),
        ("lobstah-tasks", "lobstah-delivery"),
        ("lobstah-telegram", "lobstah-database"),
        ("lobstah-telegram", "lobstah-tasks"),
        ("lobstah-chat", "lobstah-telegram"),
        ("lobstah-chat", "lobstah-database"),
        ("lobstah-chat", "lobstah-tmux"),
        ("lobstah-database", "lobstah-delivery"),
        ("lobstah-tmux", "lobstah-database"),
        ("lobstah-claude", "lobstah-tasks"),
        ("lobstah-rpc", "lobstah-core"),
        ("lobstah-core", "lobstah-delivery"),
        ("lobstah-tidy", BIN),
        ("lobstah-chat", BIN),
    ] {
        let lines = check(&map(&[(pkg, dep)]));
        assert!(lines[0].starts_with(&format!("{pkg} must not depend on {dep} ")), "{pkg} -> {dep}: {lines:?}");
    }
}

#[test]
fn core_and_tasks_take_no_outside_crate_and_an_unknown_package_fails() {
    assert_eq!(check(&map(&[("lobstah-core", "serde")])), ["lobstah-core must have no dependencies, found: serde"]);
    assert_eq!(
        check(&map(&[("lobstah-tasks", "serde")])),
        ["lobstah-tasks must depend on lobstah-core only, found: lobstah-core serde"]
    );
    let mut deps = map(&[]); // no-mut: one package is added
    deps.insert("lobstah-mystery".to_owned(), Vec::new());
    assert_eq!(check(&deps), ["lobstah-mystery is a workspace package with no row in the layers table."]);
}

#[test]
fn core_is_no_std() {
    let src = common::root().join("crates/lobstah-core/src");
    let lib = std::fs::read_to_string(src.join("lib.rs")).unwrap();
    let attrs = syn::parse_file(&lib).unwrap().attrs;
    assert!(attrs.iter().any(|a| a.path().is_ident("no_std")), "crates/lobstah-core/src/lib.rs must carry #![no_std]");
    let std_back: Vec<String> = common::rust_files(&src)
        .into_iter()
        .flat_map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<String> = text.lines().map(str::to_owned).collect();
            let hits: Vec<String> = lines
                .iter()
                .enumerate()
                .filter(|(n, l)| l.contains("extern crate std") && (*n == 0 || lines[n - 1].trim() != "#[cfg(test)]"))
                .map(|(n, _)| format!("{}:{}", path.display(), n + 1))
                .collect();
            hits
        })
        .collect();
    assert!(std_back.is_empty(), "extern crate std is allowed only after #[cfg(test)]:\n{}", std_back.join("\n"));
}
