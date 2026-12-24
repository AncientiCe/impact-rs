//! Which module each name of a file comes from.

use impact_core::{EdgeKind, FileScope, RefDecl, RefTarget, MODULE_SCOPE};
use tree_sitter::Node;

use crate::names::{Imported, Names};
use crate::tsconfig::{resolve_alias, PathAlias};
use crate::{field_text, find_child_of_kind, join_path, module_prefix, ts_string_text};

/// Joins a `/`-separated relative spec (`./x`, `../y/z`, or an alias target like
/// `./src/packages/foo`) onto a starting segment list, the same way a filesystem `cd`
/// would: `.` is a no-op, `..` pops, anything else pushes. Shared by the relative-import
/// case (starting from the importer's own directory) and alias-target resolution
/// (starting from `baseUrl`).
pub(crate) fn join_relative<'a>(base: &[&'a str], spec: &'a str) -> String {
    let mut segments: Vec<&str> = base.to_vec();
    for part in spec.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let joined = segments.join("/");
    [".tsx", ".ts", ".jsx", ".mjs", ".js"]
        .iter()
        .find_map(|ext| joined.strip_suffix(ext))
        .unwrap_or(&joined)
        .to_string()
}

/// Resolves an import specifier against the file doing the importing, producing the
/// module path the imported symbols are indexed under — `'./utils'` in
/// `src/store/sync/actions.js` becomes `store::sync::utils`.
///
/// A relative specifier resolves against the importing file's own directory. A bare one
/// (`'react'`, `'@newstore/foo'`, or a catch-all-aliased plain name) is tried against
/// `aliases` (from `tsconfig.json`'s `compilerOptions.paths`, see the `tsconfig` module)
/// next; a real package name simply won't match any configured pattern and stays
/// unresolved rather than being pinned to a guess.
///
/// Extensions are dropped rather than checked against disk, which also makes this
/// indifferent to whether `./utils` is `utils.ts`, `utils.js` or `utils/index.ts` — the
/// linker matches on module segments, and `utils/index.ts` is indexed under a path that
/// still contains `utils` (see `Resolver::in_module`).
pub(crate) fn resolve_specifier(
    importer_path: &str,
    specifier: &str,
    aliases: &[PathAlias],
) -> Option<String> {
    let joined = if specifier.starts_with('.') {
        let importer = importer_path.replace('\\', "/");
        let mut base: Vec<&str> = importer.split('/').collect();
        base.pop();
        join_relative(&base, specifier)
    } else {
        resolve_alias(specifier, aliases)?
    };
    Some(match joined.as_str() {
        // The directory itself, whose name no path has.
        "src" => module_prefix("src/index"),
        joined => module_prefix(joined),
    })
}

/// Reads this file's imports and its own top-level declarations into a `FileScope`.
///
/// Covers the shapes real TypeScript and JavaScript actually use: named, default and
/// namespace `import`s, `export ... from` re-exports, and `require()` bound to a `const`
/// (destructured or whole). A name that none of them introduce, and that this file
/// doesn't declare, is `Opaque` — in a module system where cross-file access requires an
/// import, its absence is real information.
pub(crate) fn build_scope(
    root: Node,
    source: &[u8],
    file_path: &str,
    prefix: &str,
    aliases: &[PathAlias],
) -> FileScope {
    let mut scope = FileScope::new(prefix, RefTarget::Opaque);
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "import_statement" | "export_statement" => {
                collect_import(child, source, file_path, aliases, &mut scope);
                // `export function foo() {}` declares `foo` here as much as a bare
                // declaration does.
                declare_locals(child, source, &mut scope);
            }
            "lexical_declaration" | "variable_declaration" => {
                collect_require(child, source, file_path, aliases, &mut scope);
                declare_locals(child, source, &mut scope);
            }
            _ => declare_locals(child, source, &mut scope),
        }
    }
    scope
}

/// One `Imports` reference per top-level `import ... from './x'`, `import './x'` and
/// `export ... from './x'` in this file, from this file's module scope to `./x`'s — loading
/// this file loads `./x`, and runs whatever `./x` does on load (see `MODULE_SCOPE`).
///
/// `import type` is skipped: it's erased at compile time, so nothing is loaded; of
/// `export type .. from` only the names count. A
/// specifier that doesn't resolve to this project (a package) has no module scope here
/// to point at, so it's skipped the same way `collect_import` skips it.
pub(crate) fn module_imports(
    root: Node,
    source: &[u8],
    file_path: &str,
    prefix: &str,
    aliases: &[PathAlias],
    names: &Names,
) -> Vec<RefDecl> {
    let from = join_path(prefix, MODULE_SCOPE);
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for statement in root.children(&mut cursor) {
        if !matches!(statement.kind(), "import_statement" | "export_statement") {
            continue;
        }
        let mut inner = statement.walk();
        let is_type = statement.children(&mut inner).any(|c| c.kind() == "type");
        if is_type && statement.kind() == "import_statement" {
            continue;
        }
        let Some(specifier) = statement.child_by_field_name("source") else {
            // `export { scheduled as inner }`: this file re-exports its own `scheduled`
            // under the name `inner`, so it is a barrel of itself for that name. Only a
            // renamed specifier needs this; `export { foo }` is found under its own name.
            //
            // `import { z } from './external'; export { z }` passes on what it imports,
            // exactly as `export { z } from './external'` does.
            if statement.kind() == "export_statement" {
                for name in reexported_names(statement, source) {
                    let (local, exported) = name.split_once(" as ").unwrap_or((&name, &name));
                    let (module, to_name) = match names.imported(local) {
                        Some(Imported::Module(module)) => (module, format!("* as {exported}")),
                        Some(Imported::Name(module, name)) if name == exported => (module, name),
                        Some(Imported::Name(module, name)) => {
                            (module, format!("{name} as {exported}"))
                        }
                        None if name.contains(" as ") => (prefix.to_string(), name),
                        _ => continue,
                    };
                    out.push(RefDecl {
                        from_qualified_path: from.clone(),
                        to_name,
                        kind: EdgeKind::Imports,
                        to_target: RefTarget::Module(module),
                    });
                }
            }
            continue;
        };
        let Some(module) = ts_string_text(specifier, source)
            .and_then(|specifier| resolve_specifier(file_path, &specifier, aliases))
        else {
            continue;
        };
        if statement.kind() == "export_statement" {
            for name in reexported_names(statement, source) {
                out.push(RefDecl {
                    from_qualified_path: from.clone(),
                    to_name: name,
                    kind: EdgeKind::Imports,
                    to_target: RefTarget::Module(module.clone()),
                });
            }
        }
        // Types are gone before anything is loaded.
        if !is_type {
            out.push(RefDecl {
                from_qualified_path: from.clone(),
                to_name: MODULE_SCOPE.to_string(),
                kind: EdgeKind::Imports,
                to_target: RefTarget::Module(module),
            });
        }
    }
    out
}

/// The names an `export ... from './x'` statement passes through from `./x`: each name in
/// `export { a, b } from`, `*` for `export * from`, or `* as ns` for `export * as ns from`,
/// which exports `./x` itself under the name `ns` and none of its names directly.
///
/// A renamed specifier (`export { a as b } from`) is reported as `a as b`, since the ref
/// carries one name and the linker needs both: the barrel's `b` is what a caller writes,
/// `a` is what `./x` exports. A bare `default` is reported as `default`: a default import
/// of the barrel is resolved through it (`export *` never carries a default).
pub(crate) fn reexported_names(statement: Node, source: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    let mut cursor = statement.walk();
    for child in statement.children(&mut cursor) {
        match child.kind() {
            "*" => names.push("*".to_string()),
            "namespace_export" => {
                let namespace = child.named_child(0).and_then(|n| n.utf8_text(source).ok());
                names.extend(namespace.map(|n| format!("* as {n}")));
            }
            "export_clause" => {
                let mut inner = child.walk();
                for specifier in child.children(&mut inner) {
                    if specifier.kind() != "export_specifier" {
                        continue;
                    }
                    let Some(name) = field_text(specifier, "name", source) else {
                        continue;
                    };
                    match field_text(specifier, "alias", source) {
                        Some(alias) => names.push(format!("{name} as {alias}")),
                        None => names.push(name.to_string()),
                    }
                }
            }
            _ => {}
        }
    }
    names
}

/// Records every name an `import`/`export ... from` statement binds, against the module
/// its specifier resolves to.
pub(crate) fn collect_import(
    statement: Node,
    source: &[u8],
    file_path: &str,
    aliases: &[PathAlias],
    scope: &mut FileScope,
) {
    let Some(specifier) = statement
        .child_by_field_name("source")
        .and_then(|s| ts_string_text(s, source))
    else {
        return;
    };
    let Some(module) = resolve_specifier(file_path, &specifier, aliases) else {
        return;
    };

    let mut cursor = statement.walk();
    for child in statement.children(&mut cursor) {
        match child.kind() {
            // `import Default from './x'` — see `bind_import_clause`'s "identifier" arm
            // for why this binds via `add_default_import`, not `add_import`.
            "import_clause" => bind_import_clause(child, source, &module, scope),
            // `export { a, b } from './x'` — the re-exporting file is a path to those
            // symbols too, so a caller importing them from here still lands in `./x`.
            "export_clause" => bind_named_imports(child, source, &module, scope),
            _ => {}
        }
    }
}

pub(crate) fn bind_import_clause(clause: Node, source: &[u8], module: &str, scope: &mut FileScope) {
    let mut cursor = clause.walk();
    for child in clause.children(&mut cursor) {
        match child.kind() {
            // `import Foo from './x'` — a *default* import. The local name (`Foo`) is
            // chosen by this file, not by whatever `./x` actually calls its own default
            // export (see `is_default_export`/`mark_default_exports`), so binding it via
            // `add_default_import` matters: it's the difference between a reference
            // resolving only when the importer happens to reuse the export's own name,
            // and resolving whenever the target module has exactly one default export at
            // all, the same way `export default XScreen` imported as `import Foo from
            // './XScreen'` actually works in real code.
            "identifier" => {
                if let Ok(name) = child.utf8_text(source) {
                    scope.add_default_import(name, module);
                }
            }
            "named_imports" => bind_named_imports(child, source, module, scope),
            "namespace_import" => {
                // `import * as helpers from './x'` — `helpers.foo()` is a call into `./x`.
                let mut inner = child.walk();
                for namespace in child.children(&mut inner) {
                    if namespace.kind() == "identifier" {
                        if let Ok(name) = namespace.utf8_text(source) {
                            scope.add_import(name, module);
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Binds each specifier in a `{ a, b as c }` list, keying on the local name (`c`), since
/// that's what call sites in this file write.
pub(crate) fn bind_named_imports(list: Node, source: &[u8], module: &str, scope: &mut FileScope) {
    let mut cursor = list.walk();
    for child in list.children(&mut cursor) {
        if !matches!(child.kind(), "import_specifier" | "export_specifier") {
            continue;
        }
        let name = child
            .child_by_field_name("name")
            .and_then(|n| n.utf8_text(source).ok());
        let alias = child
            .child_by_field_name("alias")
            .and_then(|n| n.utf8_text(source).ok());
        match (name, alias) {
            // `import { default as run }` is a default import spelled as a named one.
            (Some("default"), Some(local)) if child.kind() == "import_specifier" => {
                scope.add_default_import(local, module)
            }
            (Some(original), Some(local)) => scope.add_aliased_import(local, original, module),
            (Some(name), None) => scope.add_import(name, module),
            _ => {}
        }
    }
}

/// `const { a, b } = require('./x')` and `const x = require('./x')` — CommonJS, still the
/// shape a lot of real JavaScript uses.
pub(crate) fn collect_require(
    declaration: Node,
    source: &[u8],
    file_path: &str,
    aliases: &[PathAlias],
    scope: &mut FileScope,
) {
    let mut cursor = declaration.walk();
    for declarator in declaration.children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let Some(module) = declarator
            .child_by_field_name("value")
            .and_then(|value| require_specifier(value, source))
            .and_then(|specifier| resolve_specifier(file_path, &specifier, aliases))
        else {
            continue;
        };
        let Some(pattern) = declarator.child_by_field_name("name") else {
            continue;
        };
        match pattern.kind() {
            "identifier" => {
                if let Ok(name) = pattern.utf8_text(source) {
                    scope.add_import(name, &module);
                }
            }
            "object_pattern" => {
                let mut inner = pattern.walk();
                for element in pattern.children(&mut inner) {
                    match element.kind() {
                        "shorthand_property_identifier_pattern" => {
                            if let Ok(name) = element.utf8_text(source) {
                                scope.add_import(name, &module);
                            }
                        }
                        // `{ print: emit }` — `emit` is the local name, `print` what the
                        // module exports.
                        "pair_pattern" => {
                            let original = element
                                .child_by_field_name("key")
                                .and_then(|k| k.utf8_text(source).ok());
                            let local = element
                                .child_by_field_name("value")
                                .filter(|v| v.kind() == "identifier")
                                .and_then(|v| v.utf8_text(source).ok());
                            match (original, local) {
                                (Some(original), Some(local)) => {
                                    scope.add_aliased_import(local, original, &module)
                                }
                                (None, Some(local)) => scope.add_import(local, &module),
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// The string argument of a `require(...)` call, or `None` if this isn't one.
pub(crate) fn require_specifier(value: Node, source: &[u8]) -> Option<String> {
    if value.kind() != "call_expression" {
        return None;
    }
    let callee = value.child_by_field_name("function")?;
    if callee.utf8_text(source).ok()? != "require" {
        return None;
    }
    let arguments = value.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let mut found = None;
    for argument in arguments.children(&mut cursor) {
        if let Some(text) = ts_string_text(argument, source) {
            found = Some(text);
            break;
        }
    }
    found
}

/// Records the names a top-level declaration introduces, so a call to one of them can be
/// tied to this file rather than to a same-named symbol elsewhere.
pub(crate) fn declare_locals(node: Node, source: &[u8], scope: &mut FileScope) {
    match node.kind() {
        "function_declaration"
        | "generator_function_declaration"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration" => {
            if let Some(name) = field_text(node, "name", source) {
                scope.declare_local(name);
            }
        }
        "lexical_declaration" | "variable_declaration" => {
            let mut cursor = node.walk();
            for declarator in node.children(&mut cursor) {
                if declarator.kind() != "variable_declarator" {
                    continue;
                }
                if let Some(name) = field_text(declarator, "name", source) {
                    scope.declare_local(name);
                }
            }
        }
        "export_statement" => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                declare_locals(child, source, scope);
            }
        }
        _ => {}
    }
}

/// The local name and specifier of every `import * as ns from './x'` in this file.
pub(crate) fn namespace_imports(root: Node, source: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for statement in root
        .children(&mut cursor)
        .filter(|c| c.kind() == "import_statement")
    {
        let Some(specifier) = statement
            .child_by_field_name("source")
            .and_then(|s| ts_string_text(s, source))
        else {
            continue;
        };
        let local = find_child_of_kind(statement, "import_clause")
            .and_then(|clause| find_child_of_kind(clause, "namespace_import"))
            .and_then(|namespace| namespace.named_child(0))
            .and_then(|name| name.utf8_text(source).ok());
        out.extend(local.map(|name| (name.to_string(), specifier)));
    }
    out
}
