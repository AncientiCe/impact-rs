//! What a `Cargo.toml` says about its crate.

use impact_core::{PackageDecl, PackageDependency};

use crate::module_prefix;

/// The package a `Cargo.toml` declares, or `None` for a virtual workspace manifest (no
/// `[package]`) or one that doesn't parse. `[dependencies]`, `[build-dependencies]` and
/// `[dev-dependencies]` all count, including their `[target.'cfg(..)'.*]` forms.
pub(crate) fn parse_cargo_manifest(rel_path: &str, source: &str) -> Option<PackageDecl> {
    let manifest: toml::Table = source.parse().ok()?;
    let name = manifest.get("package")?.get("name")?.as_str()?.to_string();
    let root = rel_path
        .rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default();

    let lib = manifest.get("lib");
    let import_name = lib
        .and_then(|l| l.get("name"))
        .and_then(toml::Value::as_str)
        .unwrap_or(&name)
        .replace('-', "_");
    let lib_path = lib
        .and_then(|l| l.get("path"))
        .and_then(toml::Value::as_str)
        .unwrap_or("src/lib.rs");
    let module_root = module_prefix(&join_dir(&root, lib_path));

    let source_root = join_dir(&root, "src");
    let mut dependencies = Vec::new();
    collect_dependencies(&manifest, &mut dependencies);
    if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
        for target in targets.values().filter_map(toml::Value::as_table) {
            collect_dependencies(target, &mut dependencies);
        }
    }

    Some(PackageDecl {
        root,
        name,
        import_name,
        module_root,
        source_root,
        dependencies,
    })
}

/// A dependency's key is what code calls it (with `-` spelled `_`), unless the entry
/// renames it with `package = "..."`, in which case the key is only the local name.
pub(crate) fn collect_dependencies(table: &toml::Table, out: &mut Vec<PackageDependency>) {
    for (section, dev_only) in [
        ("dependencies", false),
        ("build-dependencies", false),
        ("dev-dependencies", true),
    ] {
        let Some(entries) = table.get(section).and_then(toml::Value::as_table) else {
            continue;
        };
        for (key, entry) in entries {
            let package = entry
                .get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(key);
            out.push(PackageDependency {
                package: package.to_string(),
                import_name: key.replace('-', "_"),
                dev_only,
            });
        }
    }
}

pub(crate) fn join_dir(dir: &str, path: &str) -> String {
    let path = path.trim_start_matches("./");
    if dir.is_empty() {
        path.to_string()
    } else {
        format!("{dir}/{path}")
    }
}
