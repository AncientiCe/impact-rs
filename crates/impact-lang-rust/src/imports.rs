//! What the names in a file stand for, as its `use` declarations say.

use std::collections::HashSet;

use impact_core::{EdgeKind, FileScope, RefDecl, RefTarget, MODULE_SCOPE};
use tree_sitter::Node;

use crate::references::{prepend_module, rightmost_identifier};
use crate::{field_text, join_path};

/// One reference per name a `use` (or `extern crate .. as ..`) at this file's top level
/// brings in, in the form the linker follows an import through (see `Reexports` in
/// `impact_core::linker`). Private ones count too: a child module sees them through
/// `super::`, which is how most test modules reach what they test. A Rust file has no
/// module scope to be called from, so none of them becomes an edge of its own.
pub(crate) fn module_reexports(
    root: Node,
    source: &[u8],
    prefix: &str,
    crate_root: &str,
) -> Vec<RefDecl> {
    let mut names = Vec::new();
    let modules = declared_modules(root, source);
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "use_declaration" => {
                if let Some(argument) = child.child_by_field_name("argument") {
                    let module = UseModule {
                        prefix,
                        crate_root,
                        modules: &modules,
                    };
                    let mut imported = Vec::new();
                    collect_use(argument, source, &module, &[], &mut imported);
                    names.extend(imported);
                }
            }
            "extern_crate_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    names.push(Imported {
                        local: field_text(child, "alias", source).unwrap_or(name).into(),
                        original: name.into(),
                        module: String::new(),
                    });
                }
            }
            _ => {}
        }
    }

    let from = join_path(prefix, MODULE_SCOPE);
    let reexport = |to_name: String, module: String| RefDecl {
        from_qualified_path: from.clone(),
        to_name,
        kind: EdgeKind::Imports,
        to_target: RefTarget::Module(module),
    };
    let mut out = Vec::new();
    for name in names {
        if name.local == "*" {
            out.push(reexport("*".to_string(), name.module));
            continue;
        }
        // Whether the path names an item or a module isn't visible from here, so it is
        // reported as both; only the one that exists resolves to anything.
        let as_module = prepend_module(&name.module, &name.original);
        out.push(reexport(format!("* as {}", name.local), as_module));
        out.push(reexport(
            format!("{} as {}", name.original, name.local),
            name.module,
        ));
    }
    out
}

/// The modules this file declares (`mod store;`), which a path starting with one of them
/// means before it means any crate.
pub(crate) fn declared_modules(root: Node, source: &[u8]) -> HashSet<String> {
    let mut cursor = root.walk();
    root.children(&mut cursor)
        .filter(|c| c.kind() == "mod_item")
        .filter_map(|c| field_text(c, "name", source))
        .map(str::to_string)
        .collect()
}

/// Collects this file's `use` declarations and top-level item names into a `FileScope`.
///
/// A name with neither a `use` nor a declaration here is `Opaque`: in Rust it's a macro,
/// a prelude item, or something in another module that this file never named, and none of
/// those are evidence that a same-named symbol elsewhere in the project is the target.
///
/// A `use` further down, in an inline module (`mod tests { use crate::Store; }`) or a
/// function body, counts for the whole file as well, unless the top level already binds the
/// name. A glob there doesn't: `use super::*` in a test module only repeats this file.
pub(crate) fn build_scope(root: Node, source: &[u8], prefix: &str, crate_root: &str) -> FileScope {
    let mut scope = FileScope::new(prefix, RefTarget::Opaque);
    let modules = declared_modules(root, source);
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "use_declaration" => {
                if let Some(argument) = child.child_by_field_name("argument") {
                    let module = UseModule {
                        prefix,
                        crate_root,
                        modules: &modules,
                    };
                    let mut imported = Vec::new();
                    collect_use(argument, source, &module, &[], &mut imported);
                    for name in imported {
                        bind_import(name, &mut scope);
                    }
                }
            }
            "function_item" | "struct_item" | "enum_item" | "trait_item" | "type_item"
            | "union_item" | "const_item" | "static_item" | "mod_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    scope.declare_local(name);
                }
            }
            _ => {}
        }
    }
    let mut inner_fns = Vec::new();
    collect_inner_fns(root, source, &mut inner_fns);
    for name in inner_fns {
        if !scope.knows(&name) {
            scope.declare_local(name);
        }
    }
    let mut nested = Vec::new();
    collect_nested_uses(root, source, prefix, crate_root, false, &mut nested);
    for name in nested {
        if name.local != "*" && !scope.knows(&name.local) {
            bind_import(name, &mut scope);
        }
    }
    scope
}

pub(crate) fn bind_import(name: Imported, scope: &mut FileScope) {
    if name.local == "*" {
        scope.add_wildcard(name.module);
    } else if name.local == name.original {
        scope.add_import(name.local, name.module);
    } else {
        scope.add_aliased_import(name.local, name.original, name.module);
    }
}

/// The free functions of this file's inline modules (`mod tests { fn check() {} }`), which
/// the code beside them calls by bare name.
pub(crate) fn collect_inner_fns(node: Node, source: &[u8], out: &mut Vec<String>) {
    let mut cursor = node.walk();
    for module in node
        .children(&mut cursor)
        .filter(|c| c.kind() == "mod_item")
        .filter_map(|c| c.child_by_field_name("body"))
    {
        let mut inner = module.walk();
        out.extend(
            module
                .children(&mut inner)
                .filter(|c| c.kind() == "function_item")
                .filter_map(|c| field_text(c, "name", source))
                .map(str::to_string),
        );
        collect_inner_fns(module, source, out);
    }
}

/// Every name a `use` below the top level brings in, read from the module it stands in.
pub(crate) fn collect_nested_uses(
    node: Node,
    source: &[u8],
    prefix: &str,
    crate_root: &str,
    nested: bool,
    out: &mut Vec<Imported>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "use_declaration" if nested => {
                if let Some(argument) = child.child_by_field_name("argument") {
                    let module = UseModule {
                        prefix,
                        crate_root,
                        modules: &HashSet::new(),
                    };
                    collect_use(argument, source, &module, &[], out);
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let inner = join_path(prefix, name);
                    collect_nested_uses(body, source, &inner, crate_root, true, out);
                }
            }
            "function_item" => {
                collect_nested_uses(child, source, prefix, crate_root, true, out);
            }
            _ => collect_nested_uses(child, source, prefix, crate_root, nested, out),
        }
    }
}

/// One name a `use` tree brings in: what this file calls it, what `module` calls it, and
/// the module it comes from. A glob is `*` under both names.
pub(crate) struct Imported {
    pub(crate) local: String,
    pub(crate) original: String,
    pub(crate) module: String,
}

/// Walks one `use` tree, accumulating the module path in `path` and recording each leaf
/// (a plain name, an `as` alias, or a `*`) against the module it came from.
///
/// `crate::` becomes the file's crate root and `self::` its own module, so neither can be
/// mistaken for a dependency of the same name (see `PackageDecl`). `super::` climbs one
/// segment out of the current module, which is as far as a purely structural reading can
/// honestly go. `use store::{self}` brings in the module itself, under its own name.
pub(crate) fn collect_use(
    node: Node,
    source: &[u8],
    module: &UseModule,
    path: &[String],
    out: &mut Vec<Imported>,
) {
    let mut record = |local: &str, original: &str, path: &[String]| {
        out.push(Imported {
            local: local.to_string(),
            original: original.to_string(),
            module: path.join("::"),
        })
    };
    match node.kind() {
        "scoped_identifier" | "scoped_use_list" | "use_wildcard" => {
            // A wildcard's path is its only named child; the grammar gives it no field.
            let qualifier_path = node.child_by_field_name("path").or_else(|| {
                node.named_child(0)
                    .filter(|_| node.kind() == "use_wildcard")
            });
            let mut path = path.to_vec();
            if let Some(qualifier) = qualifier_path {
                extend_use_path(qualifier, source, module, &mut path);
            }
            match node.kind() {
                "use_wildcard" => record("*", "*", &path),
                "scoped_use_list" => {
                    if let Some(list) = node.child_by_field_name("list") {
                        collect_use(list, source, module, &path, out);
                    }
                }
                _ => {
                    if let Some(name) = field_text(node, "name", source) {
                        record(name, name, &path);
                    }
                }
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if !matches!(child.kind(), "," | "{" | "}") {
                    collect_use(child, source, module, path, out);
                }
            }
        }
        "use_as_clause" => {
            // `use a::b::C as D` — D is what call sites here write, a::b is where it lives.
            let mut path = path.to_vec();
            let Some(original) = node.child_by_field_name("path") else {
                return;
            };
            if original.kind() == "scoped_identifier" {
                if let Some(qualifier) = original.child_by_field_name("path") {
                    extend_use_path(qualifier, source, module, &mut path);
                }
            }
            let name = rightmost_identifier(original, source);
            if let (Some(alias), Some(name)) = (field_text(node, "alias", source), name) {
                record(alias, name, &path);
            }
        }
        "self" => {
            if let Some((name, parent)) = path.split_last() {
                record(name, name, parent);
            }
        }
        "identifier" => {
            if let Ok(name) = node.utf8_text(source) {
                record(name, name, path);
            }
        }
        _ => {}
    }
}

/// The two module paths a `use` tree's leading keyword can stand for.
pub(crate) struct UseModule<'a> {
    /// This file's own module (`self::`, and the parent of `super::`).
    pub(crate) prefix: &'a str,
    /// This file's crate root (`crate::`).
    pub(crate) crate_root: &'a str,
    /// The modules declared beside the `use` (see `declared_modules`).
    pub(crate) modules: &'a HashSet<String>,
}

pub(crate) fn push_segments(path: &mut Vec<String>, module: &str) {
    path.extend(
        module
            .split("::")
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    );
}

/// Appends a `use` path's segments to `path`, replacing a leading `crate`, `self` or
/// `super` with the module it stands for.
pub(crate) fn extend_use_path(
    node: Node,
    source: &[u8],
    module: &UseModule,
    path: &mut Vec<String>,
) {
    match node.kind() {
        "scoped_identifier" => {
            if let Some(inner) = node.child_by_field_name("path") {
                extend_use_path(inner, source, module, path);
            }
            if let Some(name) = node.child_by_field_name("name") {
                extend_use_path(name, source, module, path);
            }
        }
        "crate" => {
            if path.is_empty() {
                push_segments(path, module.crate_root);
            }
        }
        "self" => {
            if path.is_empty() {
                push_segments(path, module.prefix);
            }
        }
        "super" => {
            // One module out from this file's own module — and one further for each
            // `super` after it (`super::super::format`), which arrives here with `path`
            // already holding the first climb's result.
            if path.is_empty() {
                let mut segments: Vec<&str> = module
                    .prefix
                    .split("::")
                    .filter(|s| !s.is_empty())
                    .collect();
                segments.pop();
                path.extend(segments.into_iter().map(str::to_string));
            } else {
                path.pop();
            }
        }
        _ => {
            if let Ok(text) = node.utf8_text(source) {
                if path.is_empty() && module.modules.contains(text) {
                    push_segments(path, module.prefix);
                }
                path.push(text.to_string());
            }
        }
    }
}
