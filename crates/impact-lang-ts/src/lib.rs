//! A TypeScript/JavaScript `LanguageAdapter` — the second language adapter this project
//! ships, written specifically to prove `impact-core`'s adapter boundary actually holds:
//! nothing here required a single change to `impact-core`, `impact-cli`, the graph model,
//! the linker, the blast-radius engine, or the MCP surface. Register a `TsAdapter`
//! alongside `RustAdapter` in the same `Indexer` and both languages get indexed, queried,
//! and `--change`-resolved through the exact same machinery.
//!
//! Also covers React and React Native: both are TypeScript/JavaScript with JSX, not a
//! separate language, so `.tsx`/`.jsx`/`.js`/`.mjs` are handled by widening this same
//! adapter rather than writing a new one. Confirmed empirically before adding them:
//! `tree-sitter-typescript`'s TSX grammar parses plain JSX-containing JavaScript (no
//! TS-specific syntax at all) with zero parse errors, producing the exact same node kinds
//! (`function_declaration`, `call_expression` reachable inside a `jsx_element` via the
//! existing generic recursion below) this adapter already handles — so no new extraction
//! logic was needed, only `parse_file` choosing the right grammar per file. `.ts` files
//! still get the plain TypeScript grammar rather than TSX for all files uniformly,
//! because the two genuinely disagree on `<Foo>bar`: the TypeScript grammar accepts it as
//! a legacy type-assertion cast, while the TSX grammar must treat a leading `<` as the
//! start of a JSX element to support JSX at all — real syntax used in real `.ts` files
//! that predates `as Foo`, so `.ts` keeps the grammar that doesn't misparse it.
//!
//! Deliberately scoped down relative to `impact-lang-rust`: functions, classes, and
//! methods (`extract_symbols`), and calls including simple method calls
//! (`extract_references`). An `interface`'s callable members — shorthand `method_signature`
//! (`foo(x): T`) and a `property_signature` typed with a function type (`foo: (x) => T`,
//! detected by inspecting its type annotation; a plain data property like `name: string`
//! isn't a symbol) — are indexed the same way a class's methods are (nested under the
//! interface's own name), so a call on a value typed only by an interface — never
//! implemented as a class in this file, e.g. a hand-typed binding to code this adapter
//! can't see into — still resolves through the same module+name matching a class method
//! would. A named function-scope isn't only `function foo() {}` —
//! `const foo = () => {}` and `const foo = function () {}` count too (see
//! `push_fn_valued_declarators`/`collect_refs_fn_valued_declarators`), since that's the
//! dominant style for React/React Native components and hooks; an unnamed arrow/function
//! expression (e.g. passed inline as a callback argument) still isn't a symbol of its own,
//! same as it never was. Nor is a generator only `function foo() {}`'s non-generator
//! sibling: `function* foo() {}` parses as its own distinct node kind
//! (`generator_function_declaration`, `generator_function` for the expression form)
//! rather than a flag on `function_declaration`/`function_expression`, so it's matched
//! everywhere those are — this is the entire redux-saga convention (`function* mySaga()`),
//! previously invisible to this adapter in full: not indexed, not a scope, calls inside
//! its body never attributed, confirmed by a real 2800-file React Native app indexing
//! zero symbols for a file containing only one. Detects tests by file-naming convention
//! only (`is_test_file`)
//! — every JS/TS test framework's own *call*-based marker (`test()`/`it()`, `describe`
//! blocks) varies enough between Jest/Vitest/Mocha that guessing at one would be worse
//! than not detecting it, but `*.test.*`/`*.spec.*`/`__tests__/` is a naming convention
//! all three frameworks (and their default test-runner configs) actually share.
//!
//! Also detects one API contract shape (gated on `impact.toml`'s `api_frameworks`
//! containing `"express"` and/or `"fastify"`, both on by default): an
//! `app.get(path, handler)`-style route registration call — Express's own method-chaining
//! API and Fastify's shortcut methods share the exact same call shape (`app`/`fastify`/
//! `router`, any receiver name; `.get`/`.post`/`.put`/`.delete`/`.patch`; a string path
//! then a handler reference), confirmed via a real parse-tree dump before writing this.
//! Only a plain named-function or `object.method` handler reference is recognized — an
//! inline arrow/function-expression handler has no name to report, so no route is
//! emitted for it rather than guessing at one of its inner identifiers.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

use impact_core::{
    Bindings, ContractKind, ContractRef, ContractRole, DetectorConfig, EdgeKind, FileAst,
    FileScope, LanguageAdapter, NodeKind, RefDecl, RefTarget, SymbolDecl, MODULE_SCOPE,
};
use tree_sitter::Node;

mod tsconfig;
use tsconfig::PathAlias;

const HTTP_VERBS: &[&str] = &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

#[derive(Default)]
pub struct TsAdapter {
    config: DetectorConfig,
    path_aliases: Vec<PathAlias>,
}

impl TsAdapter {
    /// Reads `tsconfig.json` (falling back to `jsconfig.json`) at `project_root` for
    /// `compilerOptions.paths`/`baseUrl`, so imports written through a project's own
    /// module-alias convention (`@scope/*`, or a bare catch-all `"*"`) resolve the same
    /// way a relative import does. A missing or unparseable config file just means no
    /// aliases — never a hard error, since most projects have neither.
    pub fn new(config: DetectorConfig, project_root: &Path) -> Self {
        let mut path_aliases = tsconfig::load_path_aliases(project_root);
        path_aliases.extend(tsconfig::load_workspace_packages(project_root));
        Self {
            config,
            path_aliases,
        }
    }

    /// `.ts` gets the plain TypeScript grammar (see the module doc for why); every other
    /// extension this adapter claims (`.tsx`/`.jsx`/`.js`/`.mjs`) gets the TSX grammar,
    /// which is a strict enough superset to parse plain JS/JSX cleanly too.
    fn language_for(path: &Path) -> tree_sitter::Language {
        if path.extension().and_then(|e| e.to_str()) == Some("ts") {
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
        } else {
            tree_sitter_typescript::LANGUAGE_TSX.into()
        }
    }
}

impl LanguageAdapter for TsAdapter {
    fn language_id(&self) -> &'static str {
        "typescript"
    }

    fn file_globs(&self) -> &[&str] {
        &["**/*.ts", "**/*.tsx", "**/*.jsx", "**/*.js", "**/*.mjs"]
    }

    fn parse_file(&self, path: &Path, source: &str) -> anyhow::Result<FileAst> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&Self::language_for(path))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| anyhow::anyhow!("tree-sitter failed to parse {}", path.display()))?;
        Ok(FileAst {
            path: path.to_string_lossy().replace('\\', "/"),
            source: source.to_string(),
            tree,
        })
    }

    fn extract_symbols(&self, ast: &FileAst) -> Vec<SymbolDecl> {
        let prefix = module_prefix(&ast.path);
        let is_test_file = is_test_file(&ast.path);
        // The file's module scope: what top-level calls are attributed to and what an
        // import of this file points at (see `MODULE_SCOPE`). Every file has one, since
        // every file runs its own top level on load; it spans only line 1 so it stays out
        // of the way of `compute_diff_impact` matching a touched line to its symbol. A
        // test file's is test code — spec files do their setup at the top level.
        let mut out = vec![SymbolDecl {
            kind: NodeKind::Module,
            qualified_path: join_path(&prefix, MODULE_SCOPE),
            line: 1,
            end_line: 1,
            is_test: is_test_file,
            is_generated: false,
            is_default_export: false,
            is_abstract: false,
            method: None,
        }];
        walk(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &prefix,
            is_test_file,
            &mut out,
        );
        push_object_valued_top_level(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &prefix,
            is_test_file,
            &mut out,
        );
        // A spec registering a stub screen to render one in isolation is not a route of
        // the app; counting it would give every real route a second, ambiguous definition.
        if !is_test_file {
            push_route_registrations(
                ast.tree.root_node(),
                ast.source.as_bytes(),
                &prefix,
                &mut out,
            );
        }
        push_anonymous_default_export(ast.tree.root_node(), &prefix, is_test_file, &mut out);
        merge_interface_values(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &prefix,
            &mut out,
        );
        merge_same_named(&mut out);
        mark_default_export(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &prefix,
            &mut out,
        );
        out
    }

    fn extract_references(&self, ast: &FileAst) -> Vec<RefDecl> {
        let prefix = module_prefix(&ast.path);
        let source = ast.source.as_bytes();
        let scope = build_scope(
            ast.tree.root_node(),
            source,
            &ast.path,
            &prefix,
            &self.path_aliases,
        );
        let is_test_file = is_test_file(&ast.path);
        let root = ast.tree.root_node();
        let mut bindings = Bindings::default();
        collect_bindings(root, source, &root.byte_range(), &mut bindings);
        let mut fields = HashMap::new();
        collect_field_types(root, source, &mut fields);
        let file = FileContext {
            scope,
            namespaces: namespace_imports(root, source)
                .into_iter()
                .map(|(name, _)| name)
                .collect(),
            bindings,
            fields: fields
                .into_iter()
                .filter_map(|(name, declared)| Some((name, declared?)))
                .collect(),
        };
        let mut out = module_imports(
            ast.tree.root_node(),
            source,
            &ast.path,
            &prefix,
            &self.path_aliases,
        );
        collect_refs(
            ast.tree.root_node(),
            source,
            &prefix,
            None,
            is_test_file,
            &file,
            &mut out,
        );
        out
    }

    fn extract_contract_refs(&self, ast: &FileAst) -> Vec<ContractRef> {
        let mut out = Vec::new();
        collect_contracts(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &self.config,
            &mut out,
        );
        out
    }
}

/// Derives a module path from a file path relative to the project root, e.g.
/// `src/payment/service.ts` -> `payment::service`. Same approximation and same rationale
/// as `impact-lang-rust`'s `module_prefix`: good enough for structural blast-radius, not
/// a claim of real module-resolution correctness (doesn't follow `tsconfig.json` path
/// aliases or barrel-file re-exports).
fn module_prefix(rel_path: &str) -> String {
    let path = rel_path.replace('\\', "/");
    let path = path.strip_prefix("src/").unwrap_or(&path);
    let path = [".tsx", ".ts", ".jsx", ".mjs", ".js"]
        .iter()
        .find_map(|ext| path.strip_suffix(ext))
        .unwrap_or(path);
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    segments.join("::")
}

fn join_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}::{name}")
    }
}

fn field_text<'a>(node: Node, field: &str, source: &'a [u8]) -> Option<&'a str> {
    node.child_by_field_name(field)?.utf8_text(source).ok()
}

/// Whether an `interface_body` member is a callable worth indexing as a symbol: a
/// shorthand `method_signature` (`greet(x): T`) always is; a `property_signature` only is
/// when its own type annotation is itself a `function_type` (`farewell: (x) => T`) — a
/// plain data property (`name: string`) has no call-target to index and stays a non-event.
fn is_callable_interface_member(member: Node) -> bool {
    match member.kind() {
        "method_signature" => true,
        "property_signature" => member
            .child_by_field_name("type")
            .and_then(|annotation| annotation.named_child(0))
            .is_some_and(|inner| inner.kind() == "function_type"),
        _ => false,
    }
}

/// Finds this file's `export default ...` (there's at most one per module, by JS/TS's own
/// rules) and, if it names an identifier this file already declared as a symbol
/// (`export default XScreen` where `const XScreen = ...` or `function XScreen() {}` was
/// collected above), flags that one `SymbolDecl` with `is_default_export`. `export
/// default` is only valid at a file's top level, never nested, so this only needs to scan
/// `root`'s direct children rather than recursing — unlike `walk`, which already handles
/// an exported *declaration* (`export default function Foo() {}`, `export default class
/// Foo {}`) as an ordinary top-level declaration via its ordinary fallthrough, so by the
/// time this runs, the matching `SymbolDecl` already exists in `out` either way; this
/// pass only needs to find *which* one to flag. A higher-order-component wrapper
/// (`export default memo(List)`) flags the component it wraps. An anonymous default export
/// (`export default () => {}`, `export default someCall()`) introduces no name at all —
/// nothing to flag, same as it's never been a symbol of its own.
fn mark_default_export(root: Node, source: &[u8], prefix: &str, out: &mut [SymbolDecl]) {
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() != "export_statement" {
            continue;
        }
        let Some(target) = default_export_target(child, source, prefix) else {
            continue;
        };
        if let Some(symbol) = out.iter_mut().find(|s| s.qualified_path == target) {
            symbol.is_default_export = true;
        }
        return;
    }
}

/// The qualified name an anonymous default export gets: `export default` cannot be
/// followed by a name this file could also declare, so it can never collide with one.
const DEFAULT_EXPORT: &str = "default";

/// The function an `export default` statement exports when it has no name:
/// `export default (options) => async (dispatch) => { ... }`, `export default function () {}`.
fn anonymous_default_function(export_stmt: Node) -> Option<Node> {
    let mut cursor = export_stmt.walk();
    let is_default = export_stmt
        .children(&mut cursor)
        .any(|c| c.kind() == "default");
    if !is_default {
        return None;
    }
    let value = export_stmt.named_child(0)?;
    let is_function = match value.kind() {
        "arrow_function" | "function_expression" | "function" | "generator_function" => true,
        "function_declaration" | "generator_function_declaration" => {
            value.child_by_field_name("name").is_none()
        }
        _ => false,
    };
    is_function.then_some(value)
}

/// Registers a default-exported function with no name as a symbol of its own, `default`,
/// and flags it as the module's default export.
///
/// Without a symbol the calls inside it were attributed to the file's module scope, which
/// every file loading the module runs, so one call there made the whole chain of importers
/// a dependent. With one, the calls belong to the function, and a default import of the
/// module resolves to it.
fn push_anonymous_default_export(
    root: Node,
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() != "export_statement" {
            continue;
        }
        if let Some(function) = anonymous_default_function(child) {
            push(
                out,
                NodeKind::Function,
                prefix,
                DEFAULT_EXPORT,
                function,
                is_test_file,
            );
            if let Some(symbol) = out.last_mut() {
                symbol.is_default_export = true;
            }
            return;
        }
    }
}

/// The qualified path `export default ...` in `export_statement` names, if it names
/// anything a symbol could exist under: a bare identifier (`export default XScreen`), or
/// a named `function`/`class` declaration (`export default function XScreen() {}`) —
/// `export`/`default` are anonymous keyword tokens (confirmed via a real parse-tree
/// dump), so the exported value is always the statement's one named child. A value
/// wrapped in a higher-order component (`export default memo(List)`,
/// `export default withTheme('card', styles)(Card)`) names the component it wraps.
fn default_export_target(export_stmt: Node, source: &[u8], prefix: &str) -> Option<String> {
    let mut cursor = export_stmt.walk();
    let is_default = export_stmt
        .children(&mut cursor)
        .any(|c| c.kind() == "default");
    if !is_default {
        return None;
    }
    let value = export_stmt.named_child(0)?;
    let name = match value.kind() {
        "identifier" | "call_expression" => wrapped_identifier(value, source)?,
        "function_declaration" | "generator_function_declaration" | "class_declaration" => {
            field_text(value, "name", source)?
        }
        _ => return None,
    };
    Some(join_path(prefix, name))
}

/// The identifier a default-exported value wraps: the value itself when it is a bare
/// identifier, or, for a call, the first argument of the outermost call, unwrapped through
/// nested wrappers (`connect(mapState)(withTheme('x', s)(Card))` names `Card`). In a
/// curried HOC (`withTheme('card', styles)(Card)`) the outermost call is the one applied
/// to the component; its configuration lives in the inner call's arguments.
fn wrapped_identifier<'a>(value: Node, source: &'a [u8]) -> Option<&'a str> {
    match value.kind() {
        "identifier" => value.utf8_text(source).ok(),
        "call_expression" => {
            let first_arg = value.child_by_field_name("arguments")?.named_child(0)?;
            wrapped_identifier(first_arg, source)
        }
        _ => None,
    }
}

/// A JSX attribute's `{expr}` value, if `expr` is a bare identifier — `component={Foo}`,
/// not a string (`name="Foo"`), a call, or an inline arrow/function. `jsx_attribute` has
/// no named fields (confirmed via a real parse-tree dump), so the value is its second
/// named child when present at all (a boolean shorthand attribute like `<Foo disabled />`
/// has none).
fn jsx_attribute_value_identifier(attribute: Node) -> Option<Node> {
    let value = attribute.named_child(1)?;
    if value.kind() != "jsx_expression" {
        return None;
    }
    let inner = value.named_child(0)?;
    (inner.kind() == "identifier").then_some(inner)
}

/// The base identifier a JSX tag name resolves through — confirmed via a real parse-tree
/// dump: `jsx_opening_element`/`jsx_self_closing_element` expose it as a `name` field,
/// either a plain `identifier` (`<Screen>`) or a `member_expression` (`<Screen.Scrollable>`,
/// the shape a component exported via `Object.assign(Base, { Variant })` is reached
/// through). For the member-expression form, the imported binding is the left-most
/// `object` (`Screen`), not the `property` being accessed on it — recurses to reach it
/// through arbitrarily nested namespaced tags (`<A.B.C>`).
fn jsx_tag_name_identifier(name: Node) -> Option<Node> {
    match name.kind() {
        "identifier" => Some(name),
        "member_expression" => jsx_tag_name_identifier(name.child_by_field_name("object")?),
        _ => None,
    }
}

/// Whether every function/method declared in this file should be marked a test, by the
/// file-naming convention Jest, Vitest, and Mocha all share (unlike a call-based
/// convention like `test()`/`it()`, which varies enough between those frameworks that
/// this adapter otherwise avoids test detection entirely — see the module doc): the
/// filename itself contains a `.test.` or `.spec.` segment (`foo.test.ts`,
/// `foo.spec.tsx`), or the file lives under a `__tests__/` directory. A `test()` call
/// inside an otherwise-ordinarily-named file is deliberately not detected — that would
/// need call-site analysis this adapter doesn't do, not a path check.
fn is_test_file(rel_path: &str) -> bool {
    let path = rel_path.replace('\\', "/");
    if path.split('/').any(|segment| segment == "__tests__") {
        return true;
    }
    let Some(filename) = path.rsplit('/').next() else {
        return false;
    };
    filename.contains(".test.") || filename.contains(".spec.")
}

fn push(
    out: &mut Vec<SymbolDecl>,
    kind: NodeKind,
    prefix: &str,
    name: &str,
    node: Node,
    is_test: bool,
) {
    out.push(SymbolDecl {
        kind,
        qualified_path: join_path(prefix, name),
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_test,
        is_generated: false,
        is_default_export: false,
        is_abstract: false,
        method: None,
    });
}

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
fn resolve_specifier(
    importer_path: &str,
    specifier: &str,
    aliases: &[PathAlias],
) -> Option<String> {
    if specifier.starts_with('.') {
        let importer = importer_path.replace('\\', "/");
        let mut base: Vec<&str> = importer.split('/').collect();
        base.pop();
        return Some(module_prefix(&join_relative(&base, specifier)));
    }
    tsconfig::resolve_alias(specifier, aliases).map(|joined| module_prefix(&joined))
}

/// Reads this file's imports and its own top-level declarations into a `FileScope`.
///
/// Covers the shapes real TypeScript and JavaScript actually use: named, default and
/// namespace `import`s, `export ... from` re-exports, and `require()` bound to a `const`
/// (destructured or whole). A name that none of them introduce, and that this file
/// doesn't declare, is `Opaque` — in a module system where cross-file access requires an
/// import, its absence is real information.
fn build_scope(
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
/// `import type` is skipped: it's erased at compile time, so nothing is loaded. A
/// specifier that doesn't resolve to this project (a package) has no module scope here
/// to point at, so it's skipped the same way `collect_import` skips it.
fn module_imports(
    root: Node,
    source: &[u8],
    file_path: &str,
    prefix: &str,
    aliases: &[PathAlias],
) -> Vec<RefDecl> {
    let from = join_path(prefix, MODULE_SCOPE);
    let namespaces: Vec<(String, String)> = namespace_imports(root, source)
        .into_iter()
        .filter_map(|(name, specifier)| {
            Some((name, resolve_specifier(file_path, &specifier, aliases)?))
        })
        .collect();
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for statement in root.children(&mut cursor) {
        if !matches!(statement.kind(), "import_statement" | "export_statement") {
            continue;
        }
        let mut inner = statement.walk();
        if statement.children(&mut inner).any(|c| c.kind() == "type") {
            continue;
        }
        let Some(specifier) = statement.child_by_field_name("source") else {
            // `export { scheduled as inner }`: this file re-exports its own `scheduled`
            // under the name `inner`, so it is a barrel of itself for that name. Only a
            // renamed specifier needs this; `export { foo }` is found under its own name.
            //
            // `import * as z from './external'; export { z }` passes `./external` through
            // whole, exactly as `export * as z from './external'` does.
            if statement.kind() == "export_statement" {
                for name in reexported_names(statement, source) {
                    let (local, exported) = name.split_once(" as ").unwrap_or((&name, &name));
                    if let Some((_, module)) = namespaces.iter().find(|(n, _)| n == local) {
                        out.push(RefDecl {
                            from_qualified_path: from.clone(),
                            to_name: format!("* as {exported}"),
                            kind: EdgeKind::Imports,
                            to_target: RefTarget::Module(module.clone()),
                        });
                    } else if name.contains(" as ") {
                        out.push(RefDecl {
                            from_qualified_path: from.clone(),
                            to_name: name,
                            kind: EdgeKind::Imports,
                            to_target: RefTarget::Module(prefix.to_string()),
                        });
                    }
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
        out.push(RefDecl {
            from_qualified_path: from.clone(),
            to_name: MODULE_SCOPE.to_string(),
            kind: EdgeKind::Imports,
            to_target: RefTarget::Module(module),
        });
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
fn reexported_names(statement: Node, source: &[u8]) -> Vec<String> {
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
fn collect_import(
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

fn bind_import_clause(clause: Node, source: &[u8], module: &str, scope: &mut FileScope) {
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
fn bind_named_imports(list: Node, source: &[u8], module: &str, scope: &mut FileScope) {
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
fn collect_require(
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
fn require_specifier(value: Node, source: &[u8]) -> Option<String> {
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
fn declare_locals(node: Node, source: &[u8], scope: &mut FileScope) {
    match node.kind() {
        "function_declaration"
        | "generator_function_declaration"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration" => {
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

/// What one file says about the names used in it.
struct FileContext {
    scope: FileScope,
    /// Names bound by `import * as ns`: `ns.foo()` calls the module's own `foo`.
    namespaces: HashSet<String>,
    /// What each parameter and local variable holds.
    bindings: Bindings,
    /// The declared type of each class field.
    fields: HashMap<String, String>,
}

impl std::ops::Deref for FileContext {
    type Target = FileScope;

    fn deref(&self) -> &FileScope {
        &self.scope
    }
}

impl FileContext {
    /// Whether a parameter or local variable of an enclosing function hides whatever this
    /// file imports or declares under `identifier`'s name.
    fn is_shadowed(&self, identifier: Node, name: &str) -> bool {
        self.bindings.get(name, identifier.start_byte()).is_some()
    }

    /// Where an identifier used as a value points: `Opaque` for a local.
    fn value_target(&self, identifier: Node, name: &str) -> RefTarget {
        if self.is_shadowed(identifier, name) {
            RefTarget::Opaque
        } else {
            self.scope.bare(name)
        }
    }
}

/// The local name and specifier of every `import * as ns from './x'` in this file.
fn namespace_imports(root: Node, source: &[u8]) -> Vec<(String, String)> {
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

fn find_child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

fn is_class(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration" | "abstract_class_declaration"
    )
}

fn is_function(node: Node) -> bool {
    matches!(
        node.kind(),
        "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
    )
}

/// A value that is itself a function, which makes the name it's bound to a function too.
fn is_function_value(value: Node) -> bool {
    matches!(
        value.kind(),
        "arrow_function" | "function_expression" | "generator_function"
    )
}

/// Records what each parameter and local variable in this file holds, where the code says
/// so: an annotation (`c: Context`) or a construction (`const c = new Context()`). Any
/// other binding is recorded as unknown, which is still worth knowing: the name is then not
/// the imported or top-level one it hides.
///
/// A top-level name is recorded only when its type is known, and one bound to a function
/// never is: that name is the function's own.
fn collect_bindings(node: Node, source: &[u8], scope: &Range<usize>, out: &mut Bindings) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if is_function(child) {
            let inner = child.byte_range();
            if let Some(only) = child.child_by_field_name("parameter") {
                bind_pattern(only, None, source, &inner, out);
            }
            if let Some(parameters) = child.child_by_field_name("parameters") {
                let mut each = parameters.walk();
                for parameter in parameters.named_children(&mut each) {
                    let declared = parameter
                        .child_by_field_name("type")
                        .and_then(|t| annotated_type(t, source));
                    // Plain JavaScript puts the pattern there with no wrapper.
                    let pattern = parameter
                        .child_by_field_name("pattern")
                        .unwrap_or(parameter);
                    bind_pattern(pattern, declared, source, &inner, out);
                }
            }
            collect_bindings(child, source, &inner, out);
            continue;
        }
        if child.kind() == "variable_declarator" {
            let value = child.child_by_field_name("value");
            let declared = child
                .child_by_field_name("type")
                .and_then(|t| annotated_type(t, source))
                .or_else(|| constructed_type(value?, source));
            let is_top_level = child
                .parent()
                .and_then(|declaration| declaration.parent())
                .is_some_and(|p| matches!(p.kind(), "program" | "export_statement"));
            let is_named_function = value.is_some_and(is_function_value);
            if let Some(name) = child
                .child_by_field_name("name")
                .filter(|_| !is_named_function && !(is_top_level && declared.is_none()))
            {
                bind_pattern(name, declared, source, scope, out);
            }
        }
        collect_bindings(child, source, scope, out);
    }
}

/// Binds every name a pattern introduces: `c`, or each of `{ a, b: { c }, ...rest }`.
fn bind_pattern(
    pattern: Node,
    declared: Option<String>,
    source: &[u8],
    scope: &Range<usize>,
    out: &mut Bindings,
) {
    match pattern.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            if let Ok(name) = pattern.utf8_text(source) {
                out.add(name, scope.clone(), pattern.start_byte(), declared);
            }
        }
        "pair_pattern" => {
            if let Some(value) = pattern.child_by_field_name("value") {
                bind_pattern(value, None, source, scope, out);
            }
        }
        "assignment_pattern" | "object_assignment_pattern" => {
            if let Some(left) = pattern.child_by_field_name("left") {
                bind_pattern(left, declared, source, scope, out);
            }
        }
        "object_pattern" | "array_pattern" | "rest_pattern" => {
            let mut cursor = pattern.walk();
            for part in pattern.named_children(&mut cursor) {
                bind_pattern(part, None, source, scope, out);
            }
        }
        _ => {}
    }
}

/// The class or interface a type annotation names: `Context` for `Context`, `Context<E>`
/// and `Context | undefined`, `core::Schema` for `core.Schema`. `None` for a container or
/// anything composed.
fn annotated_type(annotation: Node, source: &[u8]) -> Option<String> {
    match annotation.kind() {
        "type_annotation" => annotated_type(annotation.named_child(0)?, source),
        "type_identifier" => annotation.utf8_text(source).ok().map(str::to_string),
        "nested_type_identifier" => annotation
            .utf8_text(source)
            .ok()
            .map(|text| text.replace('.', "::")),
        "generic_type" => annotated_type(annotation.child_by_field_name("name")?, source),
        "union_type" => {
            let mut cursor = annotation.walk();
            let mut named = annotation
                .named_children(&mut cursor)
                .filter(|t| t.kind() != "literal_type" && t.kind() != "predefined_type");
            let only = named.next()?;
            named
                .next()
                .is_none()
                .then(|| annotated_type(only, source))?
        }
        _ => None,
    }
}

/// The class a value is an instance of, when it is written as `new Context(..)`.
fn constructed_type(value: Node, source: &[u8]) -> Option<String> {
    match value.kind() {
        "new_expression" => dotted_name(value.child_by_field_name("constructor")?, source),
        "as_expression"
        | "satisfies_expression"
        | "parenthesized_expression"
        | "await_expression" => constructed_type(value.named_child(0)?, source),
        _ => None,
    }
}

/// `core.Schema` as `core::Schema`; `None` for anything but plain names and dots.
fn dotted_name(node: Node, source: &[u8]) -> Option<String> {
    match node.kind() {
        "identifier" | "type_identifier" => node.utf8_text(source).ok().map(str::to_string),
        "member_expression" => {
            let object = dotted_name(node.child_by_field_name("object")?, source)?;
            Some(format!(
                "{object}::{}",
                field_text(node, "property", source)?
            ))
        }
        "nested_type_identifier" => node
            .utf8_text(source)
            .ok()
            .map(|text| text.replace('.', "::")),
        _ => None,
    }
}

/// Records the type of each class field this file states: `service: Service`,
/// `service = new Service()`, or a constructor's `private service: Service`.
///
/// Keyed by field name across the file. A name two classes give different types is no
/// evidence, and maps to `None`.
fn collect_field_types(node: Node, source: &[u8], out: &mut HashMap<String, Option<String>>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let name = match child.kind() {
            "public_field_definition" => field_text(child, "name", source),
            "required_parameter" | "optional_parameter" => {
                let mut inner = child.walk();
                let is_field = child
                    .children(&mut inner)
                    .any(|c| matches!(c.kind(), "accessibility_modifier" | "readonly"));
                field_text(child, "pattern", source).filter(|_| is_field)
            }
            _ => None,
        };
        if let Some(name) = name {
            let declared = child
                .child_by_field_name("type")
                .and_then(|t| annotated_type(t, source))
                .or_else(|| constructed_type(child.child_by_field_name("value")?, source));
            let agrees = out.get(name).is_none_or(|known| *known == declared);
            out.insert(name.to_string(), declared.filter(|_| agrees));
        }
        collect_field_types(child, source, out);
    }
}

/// The class whose body a node stands in.
fn enclosing_class(node: Node) -> Option<Node> {
    let mut at = node.parent();
    while let Some(ancestor) = at {
        if is_class(ancestor) {
            return Some(ancestor);
        }
        at = ancestor.parent();
    }
    None
}

/// Methods of the built-in types nearly every file uses: arrays, strings, maps, promises,
/// and the web platform's headers, bodies and event targets.
const BUILTIN_METHODS: &[&str] = &[
    "abort",
    "addEventListener",
    "all",
    "append",
    "arrayBuffer",
    "at",
    "blob",
    "catch",
    "charAt",
    "charCodeAt",
    "clear",
    "clone",
    "close",
    "concat",
    "delete",
    "dispatchEvent",
    "endsWith",
    "entries",
    "every",
    "exec",
    "fill",
    "filter",
    "finally",
    "find",
    "findIndex",
    "flat",
    "flatMap",
    "forEach",
    "formData",
    "from",
    "get",
    "getReader",
    "getTime",
    "getWriter",
    "has",
    "hasOwnProperty",
    "includes",
    "indexOf",
    "join",
    "json",
    "keys",
    "lastIndexOf",
    "map",
    "match",
    "matchAll",
    "next",
    "of",
    "padEnd",
    "padStart",
    "pop",
    "push",
    "read",
    "reduce",
    "reject",
    "removeEventListener",
    "repeat",
    "replace",
    "replaceAll",
    "resolve",
    "reverse",
    "set",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "split",
    "startsWith",
    "substring",
    "subarray",
    "test",
    "text",
    "then",
    "toFixed",
    "toISOString",
    "toLowerCase",
    "toString",
    "toUpperCase",
    "trim",
    "trimEnd",
    "trimStart",
    "unshift",
    "values",
    "write",
];

/// The name and target of a callee this file can say something about, or `None` for one
/// with no name (a curried call).
fn callee_ref(callee: Node, source: &[u8], scope: &FileContext) -> Option<(String, RefTarget)> {
    match callee.kind() {
        "identifier" => {
            let name = callee.utf8_text(source).ok()?;
            if scope.is_shadowed(callee, name) {
                // A callback parameter, or a function some other call returned.
                return Some((name.to_string(), RefTarget::Builtin));
            }
            // Only a bare callee can be a local alias of an import; in `ns.print()` the
            // name is a member of whatever `ns` is, which no alias of ours renames.
            let original = scope.original_name(name);
            Some(match scope.bare(name) {
                RefTarget::Module(module) => (format!("::{original}"), RefTarget::Module(module)),
                target => (original.to_string(), target),
            })
        }
        "member_expression" => member_ref(callee, true, source, scope),
        _ => last_identifier_text(callee, source).map(|n| (n.to_string(), RefTarget::Opaque)),
    }
}

/// The name and target of `object.name`, called or read.
///
/// The receivers that carry evidence are `this` and `super`, an imported or declared name,
/// and anything whose class this file states: a parameter, a variable, a field of `this`.
/// Any other receiver leaves only the name.
fn member_ref(
    member: Node,
    is_call: bool,
    source: &[u8],
    scope: &FileContext,
) -> Option<(String, RefTarget)> {
    let name = field_text(member, "property", source)?;
    let object = member.child_by_field_name("object")?;
    let untyped = || {
        let target = match is_call {
            false => RefTarget::Property,
            true if BUILTIN_METHODS.contains(&name) => RefTarget::Builtin,
            true => RefTarget::Opaque,
        };
        (name.to_string(), target)
    };
    let found = match object.kind() {
        "this" => match enclosing_class(member).and_then(|c| field_text(c, "name", source)) {
            Some(class) => Some((format!("{class}::{name}"), scope.own())),
            None => Some((name.to_string(), scope.own())),
        },
        "super" => enclosing_class(member)
            .and_then(|class| base_classes(class, source, scope).into_iter().next())
            .map(|(base, target)| (format!("{base}::{name}"), target)),
        "identifier" => {
            let receiver = object.utf8_text(source).ok()?;
            match scope.bindings.get(receiver, object.start_byte()) {
                Some(Some(declared)) => typed_member_ref(declared, name, scope),
                Some(None) => None,
                None => match scope.qualified(receiver) {
                    RefTarget::Module(module) if scope.namespaces.contains(receiver) => {
                        Some((format!("::{name}"), RefTarget::Module(module)))
                    }
                    // What a built-in's method name is called on here is most likely just
                    // a value; the receiver has a reference of its own.
                    RefTarget::Module(module) if BUILTIN_METHODS.contains(&name) => {
                        Some((name.to_string(), RefTarget::Module(module)))
                    }
                    RefTarget::Module(module) => {
                        let original = scope.original_name(receiver);
                        Some((format!("{original}::{name}"), RefTarget::Module(module)))
                    }
                    _ => None,
                },
            }
        }
        // `this.service.run()`.
        "member_expression" => object
            .child_by_field_name("object")
            .filter(|o| o.kind() == "this")
            .and_then(|_| field_text(object, "property", source))
            .and_then(|field| scope.fields.get(field))
            .and_then(|declared| typed_member_ref(declared, name, scope)),
        "new_expression" => constructed_type(object, source)
            .and_then(|declared| typed_member_ref(&declared, name, scope)),
        _ => None,
    };
    Some(found.unwrap_or_else(untyped))
}

/// The name and target of the class or interface `declared` (`Context`, `core::Schema`),
/// when this file imports or declares it.
fn type_ref(declared: &str, scope: &FileContext) -> Option<(String, RefTarget)> {
    if let Some((namespace, rest)) = declared.split_once("::") {
        return match scope.qualified(namespace) {
            target @ RefTarget::Module(_) => Some((rest.to_string(), target)),
            _ => None,
        };
    }
    match scope.bare(declared) {
        target @ (RefTarget::Module(_) | RefTarget::ModuleDefault(_)) => {
            Some((scope.original_name(declared).to_string(), target))
        }
        _ => None,
    }
}

/// `name` as a member of the class `declared`.
fn typed_member_ref(
    declared: &str,
    name: &str,
    scope: &FileContext,
) -> Option<(String, RefTarget)> {
    let (class, target) = type_ref(declared, scope)?;
    let target = match target {
        // The linker finds a default export by its mark, not by name; a member needs the
        // module.
        RefTarget::ModuleDefault(module) => RefTarget::Module(module),
        target => target,
    };
    Some((format!("{class}::{name}"), target))
}

/// Every class and interface a class or interface declaration extends or implements.
fn base_classes(declaration: Node, source: &[u8], scope: &FileContext) -> Vec<(String, RefTarget)> {
    fn collect(node: Node, source: &[u8], scope: &FileContext, out: &mut Vec<(String, RefTarget)>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "class_heritage"
                | "extends_clause"
                | "implements_clause"
                | "extends_type_clause" => collect(child, source, scope, out),
                "generic_type" => out
                    .extend(annotated_type(child, source).and_then(|name| type_ref(&name, scope))),
                "identifier"
                | "member_expression"
                | "type_identifier"
                | "nested_type_identifier"
                    if node != child && node.kind().contains("clause") =>
                {
                    out.extend(dotted_name(child, source).and_then(|name| type_ref(&name, scope)))
                }
                // Plain JavaScript has no `extends_clause`: the base is right there.
                "identifier" if node.kind() == "class_heritage" => {
                    out.extend(dotted_name(child, source).and_then(|name| type_ref(&name, scope)))
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    collect(declaration, source, scope, &mut out);
    out
}

/// The receiver of a member call whose object is a plain identifier: `store` in
/// `store.get()`. `None` for `this.method()`, a chained receiver (`a.b.c()`, `f().g()`)
/// or a bare call.
fn member_call_receiver<'a>(callee: Node, source: &'a [u8]) -> Option<&'a str> {
    if callee.kind() != "member_expression" {
        return None;
    }
    callee
        .child_by_field_name("object")
        .filter(|object| object.kind() == "identifier")
        .and_then(|object| object.utf8_text(source).ok())
}

/// `Function.prototype`'s own invokers. `fn.apply(...)` runs `fn`, never a project
/// function called `apply`.
const FUNCTION_PROTOTYPE_INVOKERS: &[&str] = &["apply", "call", "bind"];

/// JavaScript's built-in global objects. `Date.now()`, `Reflect.ownKeys(...)` or
/// `Object.keys(...)` on one that this file neither imports nor declares is the
/// runtime's, not a project function — or a `const now = Date.now()` indexed somewhere —
/// that happens to share the member's name.
const BUILTIN_NAMESPACES: &[&str] = &[
    "Reflect",
    "Object",
    "Math",
    "JSON",
    "Promise",
    "Array",
    "Number",
    "String",
    "Symbol",
    "Atomics",
    "Intl",
    "console",
    "Date",
    "BigInt",
    "Boolean",
    "Error",
    "RegExp",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "ArrayBuffer",
    "DataView",
    "Proxy",
];

/// Whether a member-call callee is a JavaScript builtin by its shape alone: an invoker
/// from `Function.prototype` or a member of a built-in namespace. Only meaningful for a
/// callee `call_target` left `Opaque` — a receiver this file imports or declares (a local
/// `Reflect`, `this.apply()`) has evidence of its own and keeps its edge.
fn is_builtin_member_call(callee: Node, source: &[u8]) -> bool {
    if callee.kind() != "member_expression" {
        return false;
    }
    let property = callee
        .child_by_field_name("property")
        .and_then(|p| p.utf8_text(source).ok());
    if property.is_some_and(|p| FUNCTION_PROTOTYPE_INVOKERS.contains(&p)) {
        return true;
    }
    callee
        .child_by_field_name("object")
        .filter(|object| object.kind() == "identifier")
        .and_then(|object| object.utf8_text(source).ok())
        .is_some_and(|object| BUILTIN_NAMESPACES.contains(&object))
}

/// Whether a method is a trap on a `Proxy` handler written inline: a method of an object
/// literal passed straight to `new Proxy(...)`. The runtime invokes a trap when the proxy
/// is used; nothing calls it by name. Indexed as a symbol, its name — `get`, `set`,
/// `apply`, `has` — is one every untyped `map.get()` or `fn.apply()` in the project
/// matches, which made unrelated modules callers of whatever file built the proxy.
fn is_proxy_trap(method: Node, source: &[u8]) -> bool {
    method
        .parent()
        .filter(|handler| handler.kind() == "object")
        .and_then(|handler| handler.parent())
        .filter(|args| args.kind() == "arguments")
        .and_then(|args| args.parent())
        .filter(|construction| construction.kind() == "new_expression")
        .and_then(|construction| construction.child_by_field_name("constructor"))
        .filter(|constructor| constructor.kind() == "identifier")
        .is_some_and(|constructor| constructor.utf8_text(source) == Ok("Proxy"))
}

/// The call names that introduce a named scope in a test file. Jest, Vitest and Mocha all
/// share these, which is the same reasoning `is_test_file` uses: a convention all three
/// agree on is a convention worth reading, unlike the parts where they differ.
///
/// Lifecycle hooks (`beforeEach` and friends) are deliberately absent. They aren't tests
/// and shouldn't be counted as any, and a hook body belongs to whichever block encloses
/// it — which is what happens anyway, since a call's arguments are walked with the
/// enclosing scope unchanged.
const TEST_BLOCK_NAMES: &[&str] = &["describe", "context", "suite", "it", "test", "specify"];

/// The scope name a `describe(...)`/`it(...)` call introduces, together with the callback
/// whose body belongs to it — or `None` if this isn't a test block.
///
/// Real suites put every assertion inside an anonymous callback, which introduces no
/// named function and so used to swallow every call in it: a JS/TS project's tests were
/// invisible to this tool entirely. Naming the block after its own title is what makes a
/// reported test something a developer can act on ("run this one") rather than a file
/// reference.
fn test_block<'a>(call: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>)> {
    let callee = call.child_by_field_name("function")?;
    let runner = match callee.kind() {
        "identifier" => callee.utf8_text(source).ok()?,
        // `describe.only(...)`, `it.skip(...)`, `test.concurrent(...)`.
        "member_expression" => callee
            .child_by_field_name("object")
            .filter(|object| object.kind() == "identifier")
            .and_then(|object| object.utf8_text(source).ok())?,
        _ => return None,
    };
    if !TEST_BLOCK_NAMES.contains(&runner) {
        return None;
    }

    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let mut title = None;
    let mut body = None;
    for argument in arguments.children(&mut cursor) {
        match argument.kind() {
            "string" if title.is_none() => title = ts_string_text(argument, source),
            "arrow_function" | "function_expression" if body.is_none() => body = Some(argument),
            _ => {}
        }
    }

    // A title that isn't a plain literal (a template string, a variable, a `.each` table)
    // can't be read structurally, so the block falls back to the runner's own name. Two
    // such siblings collapse into one scope, which is a coarser answer than usual but
    // still attributes their calls to the right file and suite.
    let title = title.unwrap_or_else(|| runner.to_string());
    Some((sanitize_block_title(&title), body?))
}

/// Keeps a block title from inventing path segments: `::` is how qualified paths are
/// joined, so a title containing it would parse as nesting that isn't there.
fn sanitize_block_title(title: &str) -> String {
    title.replace("::", ":")
}

/// Walks declarations at any depth (transparently unwrapping `export`/`export default`),
/// extracting one `SymbolDecl` per function, class, method, and interface member —
/// including a named function/arrow/expression declared *inside* another function's body
/// (a local helper closure, e.g. `function outer() { const helper = () => {...} }`).
/// `collect_refs` already recurses into every function body unconditionally and attributes
/// a nested named helper's own calls to a flat `prefix::helper` qualified path (never truly
/// nested through intermediate scopes, regardless of depth) — this walk matches that same
/// scheme, registering each such helper under the *same* `prefix` it was called with rather
/// than a nested one, so the two passes agree on what `helper`'s qualified path is. Without
/// this, `collect_refs` names a caller that `extract_symbols` never created, and the
/// linker's `from`-side lookup fails, silently dropping the whole call — regardless of
/// whether the callee resolves. `class_declaration`/`interface_declaration` bodies are the
/// one case with a genuinely nested prefix (the class/interface name), handled by
/// recursing explicitly with `new_prefix` instead of falling into the generic recursion
/// below. `is_test_file` marks every function/method `is_test` (never a class itself) —
/// see `is_test_file`'s own doc for the convention; a test file's `describe`/`it` blocks
/// are handled entirely by `walk_test_blocks` instead (its own full recursion), so this
/// walk doesn't also descend into them generically once it hands off to that.
fn walk(node: Node, source: &[u8], prefix: &str, is_test_file: bool, out: &mut Vec<SymbolDecl>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_declaration" | "generator_function_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Function, prefix, name, child, is_test_file);
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    if let Some(body) = child.child_by_field_name("body") {
                        let new_prefix = join_path(prefix, name);
                        walk(body, source, &new_prefix, is_test_file, out);
                    }
                }
                continue;
            }
            "method_definition" if !is_proxy_trap(child, source) => {
                let kind = match accessor(child) {
                    // Read like an attribute, never called.
                    Some("get") => NodeKind::Field,
                    // The getter already stands for the property.
                    Some(_) if has_getter(child, source) => {
                        walk(child, source, prefix, is_test_file, out);
                        continue;
                    }
                    Some(_) => NodeKind::Field,
                    None => NodeKind::Function,
                };
                if let Some(name) = field_text(child, "name", source) {
                    push(out, kind, prefix, name, child, is_test_file);
                }
            }
            // `handle = () => {..}`: a method in all but syntax.
            "public_field_definition" | "field_definition" => {
                if let Some(name) = function_field_name(child, source) {
                    push(out, NodeKind::Function, prefix, name, child, is_test_file);
                }
            }
            "interface_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    if let Some(body) = child.child_by_field_name("body") {
                        let new_prefix = join_path(prefix, name);
                        let mut inner = body.walk();
                        for member in body.children(&mut inner) {
                            if is_callable_interface_member(member) {
                                if let Some(method_name) = field_text(member, "name", source) {
                                    push(
                                        out,
                                        NodeKind::Function,
                                        &new_prefix,
                                        method_name,
                                        member,
                                        false,
                                    );
                                }
                            }
                        }
                    }
                }
                continue;
            }
            "lexical_declaration" | "variable_declaration" => {
                push_fn_valued_declarators(child, source, prefix, is_test_file, out);
                push_call_valued_declarators(child, source, prefix, is_test_file, out);
            }
            "expression_statement" => {
                if let Some((name, function)) = exports_assigned_function(child, source) {
                    push(
                        out,
                        NodeKind::Function,
                        prefix,
                        name,
                        function,
                        is_test_file,
                    );
                }
            }
            _ if is_test_file => {
                walk_test_blocks(child, source, prefix, out);
                continue;
            }
            _ => {}
        }
        // Keep descending with the same `prefix` regardless of what (if anything) this
        // child was — this is what reaches a named helper nested inside a function body,
        // an `if`/`try` block, or any other depth, instead of stopping after one level.
        // `export_statement` (`export function foo() {}`) needs no special unwrap arm any
        // more: it isn't matched above, so it falls straight through to this same
        // recursion, same as it would if we'd special-cased it.
        walk(child, source, prefix, is_test_file, out);
    }
}

/// `get` or `set` for an accessor method.
fn accessor(method: Node) -> Option<&'static str> {
    let mut cursor = method.walk();
    let found = method.children(&mut cursor).find_map(|c| match c.kind() {
        "get" => Some("get"),
        "set" => Some("set"),
        _ => None,
    });
    found
}

/// Whether the class body around a setter also has a getter of its name.
fn has_getter(setter: Node, source: &[u8]) -> bool {
    let name = field_text(setter, "name", source);
    let Some(body) = setter.parent() else {
        return false;
    };
    let mut cursor = body.walk();
    let found = body
        .named_children(&mut cursor)
        .any(|m| accessor(m) == Some("get") && field_text(m, "name", source) == name);
    found
}

/// The name of a class field that holds a function.
fn function_field_name<'a>(field: Node, source: &'a [u8]) -> Option<&'a str> {
    field
        .child_by_field_name("value")
        .filter(|v| is_function_value(*v))?;
    // The JavaScript side of the grammar calls the same child `property`.
    field_text(field, "name", source).or_else(|| field_text(field, "property", source))
}

/// Finds `describe`/`it` blocks at any depth in a test file and registers each as a
/// symbol named after its own title, nested under whichever blocks enclose it.
///
/// Separate from `walk` because it wants the opposite thing: `walk` deliberately stops at
/// a function body, while a suite's structure *is* nested function bodies, and the tests
/// worth naming are all inside them.
fn walk_test_blocks(node: Node, source: &[u8], prefix: &str, out: &mut Vec<SymbolDecl>) {
    if node.kind() == "call_expression" {
        if let Some((title, body)) = test_block(node, source) {
            push(out, NodeKind::Function, prefix, &title, node, true);
            let new_prefix = join_path(prefix, &title);
            walk_test_blocks(body, source, &new_prefix, out);
            return;
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_test_blocks(child, source, prefix, out);
    }
}

/// `exports.name = function () {}` / `module.exports.name = () => ...` — how a CommonJS
/// module names a function it exports, which is a statement rather than a declaration.
/// Returns the exported name (the property, which is what importers write, not the function
/// expression's own optional name) and the function node.
///
/// Only a top-level statement qualifies, and only when the target is `exports.<name>` or
/// `module.exports.<name>` — any other assignment (`this.handler = ...`, `obj.x = ...`) has
/// an owner this adapter can't name.
fn exports_assigned_function<'a>(
    statement: Node<'a>,
    source: &'a [u8],
) -> Option<(&'a str, Node<'a>)> {
    let assignment = statement
        .named_child(0)
        .filter(|n| n.kind() == "assignment_expression")?;
    let function = assignment.child_by_field_name("right").filter(|v| {
        matches!(
            v.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        )
    })?;
    let target = assignment
        .child_by_field_name("left")
        .filter(|l| l.kind() == "member_expression")?;
    let owner = target
        .child_by_field_name("object")?
        .utf8_text(source)
        .ok()?;
    if owner != "exports" && owner != "module.exports" {
        return None;
    }
    let name = target
        .child_by_field_name("property")?
        .utf8_text(source)
        .ok()?;
    Some((name, function))
}

/// A `const`/`let`/`var` declaration's `variable_declarator` children whose value is an
/// `arrow_function` or `function_expression` are named function-scopes too —
/// `const Foo = () => {...}` and `const Foo = function () {...}` are the dominant style
/// for React/React Native components and hooks, and were previously invisible to this
/// adapter entirely (see the module doc for the false-negative this fixes). Anything else
/// (`const x = 5`, `const { a, b } = y`) isn't a function and is skipped.
fn push_fn_valued_declarators(
    decl: Node,
    source: &[u8],
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = decl.walk();
    for declarator in decl.children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let is_fn_value = declarator.child_by_field_name("value").is_some_and(|v| {
            matches!(
                v.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            )
        });
        if !is_fn_value {
            continue;
        }
        if let Some(name) = field_text(declarator, "name", source) {
            push(
                out,
                NodeKind::Function,
                prefix,
                name,
                declarator,
                is_test_file,
            );
        }
    }
}

/// A top-level `const`/`let`/`var` whose initializer *calls* something runs that call at
/// module load, which makes the binding a call site with a name — the only name there is
/// to attribute the call to, since no function encloses it. Registering it as a symbol is
/// what keeps `export const CLIENT = createClient(config)` from vanishing out of
/// `config`'s blast radius.
///
/// A binding whose initializer calls nothing (`const COLORS = ['red']`) isn't a call site
/// and isn't indexed — this is about not losing edges, not about cataloguing constants.
/// Function-valued declarators are already handled by `push_fn_valued_declarators`.
fn push_call_valued_declarators(
    decl: Node,
    source: &[u8],
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = decl.walk();
    for declarator in decl.children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let Some(value) = declarator.child_by_field_name("value") else {
            continue;
        };
        if matches!(
            value.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        ) {
            continue;
        }
        if !contains_call(value) {
            continue;
        }
        if let Some(name) = field_text(declarator, "name", source) {
            push(out, NodeKind::Field, prefix, name, declarator, is_test_file);
        }
    }
}

/// The `NavigationContainer` methods that move to a screen by the route name it is
/// registered under.
const NAVIGATE_METHODS: &[&str] = &["navigate", "push", "popTo", "replace", "jumpTo"];

/// The prefix of the synthetic symbol standing for a route name (`route:Detail`).
///
/// A screen is registered under a name (`<Stack.Screen name={Screens.Detail}
/// component={DetailScreen} />`) and reached by that name from somewhere else
/// (`navigation.navigate(Screens.Detail)`). Neither file mentions the other, so the only
/// thing the two share is the name. Each registration becomes a symbol `route:<name>` that
/// references its component, and each navigate call references `route:<name>` by name, so
/// the linker joins them the way it joins any other name — and a screen's blast radius
/// reaches the code that navigates to it.
const ROUTE_PREFIX: &str = "route:";

/// A route name written in source: a string (`"Detail"`) or the member of an enum or
/// constants object (`Screens.Detail`, keyed by `Detail`). Enum members are usually named
/// after their value, which is what lets the two forms meet. Anything else — a variable, a
/// template string — has no name to read statically.
fn route_key(node: Node, source: &[u8]) -> Option<String> {
    let name = match node.kind() {
        "jsx_expression" => return route_key(node.named_child(0)?, source),
        "string" => node
            .named_child(0)
            .filter(|fragment| fragment.kind() == "string_fragment")?
            .utf8_text(source)
            .ok()?,
        "member_expression" => field_text(node, "property", source)?,
        "property_identifier" => node.utf8_text(source).ok()?,
        _ => return None,
    };
    (!name.is_empty()).then(|| name.replace("::", ":"))
}

/// A route registration's route name and component, in either form React Navigation takes:
/// a `<Stack.Screen name=... component={Foo} />` element (a screen given as a render
/// callback, `{() => <Foo />}`, names no component to point at), or an entry of the static
/// config's `screens` object — `Detail: { screen: DetailScreen }` or `Detail: DetailScreen`.
fn route_registration<'a>(node: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>)> {
    match node.kind() {
        "jsx_opening_element" | "jsx_self_closing_element" => {
            screen_element_registration(node, source)
        }
        "pair" => static_screen_registration(node, source),
        _ => None,
    }
}

fn screen_element_registration<'a>(element: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>)> {
    let tag = element.child_by_field_name("name")?;
    let tag_name = match tag.kind() {
        "identifier" => tag.utf8_text(source).ok()?,
        "member_expression" => field_text(tag, "property", source)?,
        _ => return None,
    };
    if tag_name != "Screen" {
        return None;
    }
    let mut key = None;
    let mut component = None;
    let mut cursor = element.walk();
    for attribute in element.children(&mut cursor) {
        if attribute.kind() != "jsx_attribute" {
            continue;
        }
        let attribute_name = attribute.named_child(0)?.utf8_text(source).ok()?;
        match attribute_name {
            "name" => key = route_key(attribute.named_child(1)?, source),
            "component" => component = jsx_attribute_value_identifier(attribute),
            _ => {}
        }
    }
    Some((key?, component?))
}

/// `Detail: { screen: DetailScreen, options }` or `Detail: DetailScreen`, an entry of a
/// `screens: { ... }` object. Only an entry directly under a property named `screens` is a
/// registration, so a `screen: 'Conversation'` inside navigate params, or any other object
/// with a `screen` key, is not read as one.
fn static_screen_registration<'a>(pair: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>)> {
    let screens = pair.parent()?.parent()?;
    if screens.kind() != "pair" || field_text(screens, "key", source)? != "screens" {
        return None;
    }
    let key = route_key(pair.child_by_field_name("key")?, source)?;
    let value = pair.child_by_field_name("value")?;
    let component = match value.kind() {
        "identifier" => value,
        "object" => {
            let mut cursor = value.walk();
            let entry = value.children(&mut cursor).find(|entry| {
                entry.kind() == "pair" && field_text(*entry, "key", source) == Some("screen")
            })?;
            let component = entry.child_by_field_name("value")?;
            (component.kind() == "identifier").then_some(component)?
        }
        _ => return None,
    };
    Some((key, component))
}

/// Registers one `route:<name>` symbol per distinct route name a file's
/// registrations declare, at the first one that declares it.
fn push_route_registrations(node: Node, source: &[u8], prefix: &str, out: &mut Vec<SymbolDecl>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some((key, _)) = route_registration(child, source) {
            let qualified = join_path(prefix, &format!("{ROUTE_PREFIX}{key}"));
            if !out.iter().any(|s| s.qualified_path == qualified) {
                out.push(SymbolDecl {
                    kind: NodeKind::Field,
                    qualified_path: qualified,
                    line: child.start_position().row + 1,
                    end_line: child.end_position().row + 1,
                    is_test: false,
                    is_generated: false,
                    is_default_export: false,
                    is_abstract: false,
                    method: None,
                });
            }
        }
        push_route_registrations(child, source, prefix, out);
    }
}

/// The edge from a `route:<name>` registration symbol to the component it registers.
fn collect_route_registration(
    node: Node,
    source: &[u8],
    prefix: &str,
    scope: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let Some((key, component)) = route_registration(node, source) else {
        return;
    };
    let Ok(name) = component.utf8_text(source) else {
        return;
    };
    let to_target = scope.bare(name);
    if matches!(to_target, RefTarget::Opaque) {
        return;
    }
    out.push(RefDecl {
        from_qualified_path: join_path(prefix, &format!("{ROUTE_PREFIX}{key}")),
        to_name: scope.original_name(name).to_string(),
        kind: EdgeKind::References,
        to_target,
    });
}

/// The route name a call navigates to: `navigation.navigate(Screens.Detail, params)`,
/// `navigation.popTo("Detail")`, or a bare `navigate(...)` helper. A method like `push` or
/// `replace` is also an array/string/history method, so a member call only counts when its
/// receiver is named like a navigation object (`navigation`, `navigationRef`,
/// `this.props.navigation`); the route name must then be a string or an enum/constant
/// member, so `tags.push(tag)` and `history.push("/x")` are never read as navigation.
fn navigated_route_key(call: Node, source: &[u8]) -> Option<String> {
    let func = call.child_by_field_name("function")?;
    let is_navigation = match func.kind() {
        "identifier" => func.utf8_text(source).ok()? == "navigate",
        "member_expression" => {
            let method = field_text(func, "property", source)?;
            let receiver = func.child_by_field_name("object")?.utf8_text(source).ok()?;
            NAVIGATE_METHODS.contains(&method) && receiver.to_lowercase().contains("nav")
        }
        _ => false,
    };
    if !is_navigation {
        return None;
    }
    route_key(
        call.child_by_field_name("arguments")?.named_child(0)?,
        source,
    )
}

/// A module-level `const`/`let`/`var` bound to an object literal — a shared options object
/// (`export default defaultOptions`, `const routes = { ... } as const`) that other files
/// import and hand around as data. It runs no call and holds no function, so nothing else
/// indexes it, and an import of it then resolved to nothing: a file passing it as
/// `screenOptions={defaultOptions}` was never reported as depending on it.
///
/// Top level only (including through `export`): an object built inside a function is that
/// function's local, not something another file can import.
fn push_object_valued_top_level(
    root: Node,
    source: &[u8],
    prefix: &str,
    is_test_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        let decl = if child.kind() == "export_statement" {
            let mut inner = child.walk();
            let found = child
                .children(&mut inner)
                .find(|c| matches!(c.kind(), "lexical_declaration" | "variable_declaration"));
            match found {
                Some(d) => d,
                None => continue,
            }
        } else if matches!(child.kind(), "lexical_declaration" | "variable_declaration") {
            child
        } else {
            continue;
        };
        let mut declarators = decl.walk();
        for declarator in decl.children(&mut declarators) {
            if declarator.kind() != "variable_declarator" {
                continue;
            }
            let is_object = declarator
                .child_by_field_name("value")
                .is_some_and(|v| unwrap_type_assertion(v).kind() == "object");
            if !is_object {
                continue;
            }
            if let Some(name) = field_text(declarator, "name", source) {
                push(out, NodeKind::Field, prefix, name, declarator, is_test_file);
            }
        }
    }
}

/// Stretches an interface's span over a constant of the same name declared after it.
///
/// `interface User {..}` followed by `const User = schema(..)` is one name with a type half
/// and a value half, and one symbol here. Spanning the interface alone, a change to the
/// constant's own body would touch nothing.
fn merge_interface_values(root: Node, source: &[u8], prefix: &str, out: &mut [SymbolDecl]) {
    let mut cursor = root.walk();
    for statement in root.children(&mut cursor) {
        let declaration = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(declaration) = declaration.filter(|d| d.kind() == "lexical_declaration") else {
            continue;
        };
        let mut inner = declaration.walk();
        for declarator in declaration.named_children(&mut inner) {
            let Some(name) = field_text(declarator, "name", source) else {
                continue;
            };
            let path = join_path(prefix, name);
            let end_line = declarator.end_position().row + 1;
            for symbol in out
                .iter_mut()
                .filter(|s| s.kind == NodeKind::Type && s.qualified_path == path)
            {
                symbol.end_line = symbol.end_line.max(end_line);
            }
        }
    }
}

/// Leaves one symbol per path. Two would share every caller's reference, and only one of
/// them could get it.
///
/// A type stays, stretched over its value half (see `merge_interface_values`); otherwise a
/// function stays over a field, which is a local of that name inside it or a getter's.
fn merge_same_named(out: &mut Vec<SymbolDecl>) {
    let rank = |kind: &NodeKind| match kind {
        NodeKind::Type | NodeKind::Trait => 0,
        NodeKind::Function => 1,
        _ => 2,
    };
    let mut kept: HashMap<String, usize> = HashMap::new();
    let mut merged: Vec<SymbolDecl> = Vec::with_capacity(out.len());
    for symbol in out.drain(..) {
        if matches!(symbol.kind, NodeKind::Contract(_)) {
            merged.push(symbol);
            continue;
        }
        let Some(&at) = kept.get(&symbol.qualified_path) else {
            kept.insert(symbol.qualified_path.clone(), merged.len());
            merged.push(symbol);
            continue;
        };
        let first = &mut merged[at];
        if first.kind == symbol.kind {
            merged.push(symbol);
            continue;
        }
        let (line, end_line) = (
            first.line.min(symbol.line),
            first.end_line.max(symbol.end_line),
        );
        if rank(&symbol.kind) < rank(&first.kind) {
            *first = symbol;
        }
        if first.kind == NodeKind::Type {
            first.line = line;
            first.end_line = end_line;
        }
    }
    *out = merged;
}

/// The expression under a TypeScript-only wrapper that does not change what the value is
/// at runtime: `{ ... } as const`, `{ ... } satisfies Options`, `({ ... })`.
fn unwrap_type_assertion(node: Node) -> Node {
    let mut current = node;
    while matches!(
        current.kind(),
        "as_expression" | "satisfies_expression" | "parenthesized_expression"
    ) {
        match current.named_child(0) {
            Some(inner) => current = inner,
            None => break,
        }
    }
    current
}

/// Whether this subtree performs a call — the test for "does this initializer do work?".
fn contains_call(node: Node) -> bool {
    if node.kind() == "call_expression" {
        return true;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if contains_call(child) {
            return true;
        }
    }
    false
}

/// Whether this subtree contains an array literal — the test for "might this initializer
/// be a registry of function values?" (`const sagas = [fooSaga, barSaga]`). Mirrors
/// `contains_call`'s shape and purpose: a top-level binding with no enclosing function is
/// otherwise the only thing a reference found inside it could be attributed to.
fn contains_array(node: Node) -> bool {
    if node.kind() == "array" {
        return true;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if contains_array(child) {
            return true;
        }
    }
    false
}

/// The rightmost identifier-like leaf in a callee expression: `foo` for `foo()`, `method`
/// for `t.method()` (a `member_expression`). Same structural, non-type-aware approach as
/// `impact-lang-rust`'s `last_identifier_text`, for the same reason: it's the name the
/// linker needs to match, not a claim of knowing what `t` resolves to.
fn last_identifier_text<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if matches!(
        node.kind(),
        "identifier" | "property_identifier" | "type_identifier"
    ) {
        return node.utf8_text(source).ok();
    }
    let mut cursor = node.walk();
    let mut result = None;
    for child in node.children(&mut cursor) {
        if let Some(text) = last_identifier_text(child, source) {
            result = Some(text);
        }
    }
    result
}

/// One `call_expression`'s references — the call itself, calls hidden in its callee and
/// arguments, and bare identifiers handed to it as arguments — for `collect_refs`.
// Same parameters as `collect_refs`, which it's split out of and recurses back into.
#[allow(clippy::too_many_arguments)]
fn collect_call(
    call: Node,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    is_test_file: bool,
    scope: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    // Outside every function body, the call runs when the file loads: its caller is the
    // file's module scope. (`prefix` is still the file's own module here — only a test
    // block changes it, and that sets `current_fn`.)
    let module_scope = join_path(prefix, MODULE_SCOPE);
    let from = current_fn.unwrap_or(&module_scope);
    if let Some(key) = navigated_route_key(call, source) {
        out.push(RefDecl {
            from_qualified_path: from.to_string(),
            to_name: format!("{ROUTE_PREFIX}{key}"),
            kind: EdgeKind::References,
            to_target: RefTarget::Opaque,
        });
    }
    // A curried call (`withTheme(name, getStyles)(Button)`) calls whatever the inner call
    // returns, which has no name: the last identifier inside that callee is one of the
    // inner call's arguments. The inner call is recorded by the recursion below.
    if let Some(func) = call
        .child_by_field_name("function")
        .filter(|func| func.kind() != "call_expression")
    {
        if let Some((to_name, to_target)) = callee_ref(func, source, scope) {
            let is_untyped = matches!(to_target, RefTarget::Opaque | RefTarget::Builtin);
            if !(is_untyped && is_builtin_member_call(func, source)) {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name,
                    kind: EdgeKind::Calls,
                    to_target,
                });
            }
        }
        // `store.get()` on an imported object constant calls one of its properties, and
        // only `store` itself is an indexed symbol — the `get` above finds nothing in
        // `store`'s module. The receiver binding is the dependency, so it gets a
        // reference of its own, exactly as passing `store` as a value would.
        if let Some(receiver) = member_call_receiver(func, source) {
            let to_target = if scope.is_shadowed(func, receiver) {
                RefTarget::Opaque
            } else {
                scope.bare(receiver)
            };
            if !matches!(to_target, RefTarget::Opaque) {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name: scope.original_name(receiver).to_string(),
                    kind: EdgeKind::References,
                    to_target,
                });
            }
        }
    }
    // A chained call puts its receiver in the callee, not the arguments:
    // `expect(value).toEqual(x)` and `getUser().save()` both hide a whole call in there,
    // and descending only into arguments dropped it.
    if let Some(callee) = call.child_by_field_name("function") {
        // A curried callee is itself a call, and `collect_refs` only walks a node's
        // children — handed the inner call, it would never see that call itself.
        if callee.kind() == "call_expression" {
            collect_call(callee, source, prefix, current_fn, is_test_file, scope, out);
        } else {
            collect_refs(callee, source, prefix, current_fn, is_test_file, scope, out);
        }
    }
    if let Some(args) = call.child_by_field_name("arguments") {
        collect_arguments(args, source, prefix, current_fn, is_test_file, scope, out);
    }
}

/// What the arguments of a call or a construction refer to, for `collect_refs`.
#[allow(clippy::too_many_arguments)]
fn collect_arguments(
    args: Node,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    is_test_file: bool,
    scope: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    // A bare identifier handed as a call argument (`testRunner(theFunction)`,
    // a saga-testing library's entry point invoking its argument internally)
    // is a value reference, not a call — the call target extraction above
    // only ever sees `testRunner`, never `theFunction`. Same shape and same
    // `References` edge kind as the jsx_attribute/pair/shorthand cases below,
    // just for a plain positional argument instead of a prop or object value.
    if let Some(from) = current_fn {
        let mut inner = args.walk();
        for argument in args.children(&mut inner) {
            if argument.kind() != "identifier" {
                continue;
            }
            if let Ok(name) = argument.utf8_text(source) {
                let to_target = scope.value_target(argument, name);
                if !matches!(to_target, RefTarget::Opaque) {
                    out.push(RefDecl {
                        from_qualified_path: from.to_string(),
                        to_name: scope.original_name(name).to_string(),
                        kind: EdgeKind::References,
                        to_target,
                    });
                }
            }
        }
    }
    collect_refs(args, source, prefix, current_fn, is_test_file, scope, out);
}

/// Walks the same declaration shapes as `walk`, but descends into function/method bodies
/// (which `walk` deliberately doesn't) to find `call_expression`s, recording each as a
/// `RefDecl` from the enclosing function. `current_fn` is `None` outside any function
/// body, matching `impact-lang-rust`'s `collect_refs`; a call there is attributed to the
/// file's module scope instead (see `collect_call`).
#[allow(clippy::too_many_arguments)]
fn collect_refs(
    node: Node,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    is_test_file: bool,
    scope: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            // A trap has no symbol of its own (see `is_proxy_trap`): what it calls, the
            // function that built the proxy calls, since every use of the proxy runs it.
            "method_definition" if is_proxy_trap(child, source) => {
                if let Some(body) = child.child_by_field_name("body") {
                    collect_refs(body, source, prefix, current_fn, is_test_file, scope, out);
                }
            }
            "function_declaration" | "generator_function_declaration" | "method_definition" => {
                if let Some(name) = field_text(child, "name", source) {
                    let qualified = join_path(prefix, name);
                    for part in ["parameters", "return_type", "body"] {
                        if let Some(part) = child.child_by_field_name(part) {
                            collect_refs(
                                part,
                                source,
                                prefix,
                                Some(&qualified),
                                is_test_file,
                                scope,
                                out,
                            );
                        }
                    }
                }
            }
            "expression_statement" => {
                if let Some((name, function)) = exports_assigned_function(child, source) {
                    let qualified = join_path(prefix, name);
                    collect_refs(
                        function,
                        source,
                        prefix,
                        Some(&qualified),
                        is_test_file,
                        scope,
                        out,
                    );
                } else {
                    collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
                }
            }
            // `export default () => { ... }` — the calls inside belong to the `default`
            // symbol `push_anonymous_default_export` registered, not to the module scope.
            "export_statement" if anonymous_default_function(child).is_some() => {
                if let Some(function) = anonymous_default_function(child) {
                    let qualified = join_path(prefix, DEFAULT_EXPORT);
                    collect_refs(
                        function,
                        source,
                        prefix,
                        Some(&qualified),
                        is_test_file,
                        scope,
                        out,
                    );
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                collect_refs_fn_valued_declarators(
                    child,
                    source,
                    prefix,
                    current_fn,
                    is_test_file,
                    scope,
                    out,
                );
            }
            "call_expression" if is_test_file && test_block(child, source).is_some() => {
                // Safe to unwrap the option we just matched on; kept as a `let` so the
                // borrow of `child` lives long enough for the recursive walk.
                if let Some((title, body)) = test_block(child, source) {
                    let qualified = join_path(prefix, &title);
                    collect_refs(
                        body,
                        source,
                        &join_path(prefix, &title),
                        Some(&qualified),
                        is_test_file,
                        scope,
                        out,
                    );
                }
            }
            "call_expression" => {
                collect_call(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // A bare identifier as an array element (`const sagas = [fooSaga, barSaga]`) —
            // the registry shape a redux-saga-style `array.map(fn => spawn(fn))` root saga
            // uses. The array itself carries the real references; the `.map` callback's
            // parameter is just a local rebinding of whichever element is being iterated,
            // so nothing further is needed once the array's own elements are captured here.
            "array" => {
                if let Some(from) = current_fn {
                    let mut inner = child.walk();
                    for element in child.children(&mut inner) {
                        if element.kind() != "identifier" {
                            continue;
                        }
                        if let Ok(name) = element.utf8_text(source) {
                            let to_target = scope.value_target(element, name);
                            if !matches!(to_target, RefTarget::Opaque) {
                                out.push(RefDecl {
                                    from_qualified_path: from.to_string(),
                                    to_name: scope.original_name(name).to_string(),
                                    kind: EdgeKind::References,
                                    to_target,
                                });
                            }
                        }
                    }
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            "public_field_definition" | "field_definition"
                if function_field_name(child, source).is_some() =>
            {
                if let Some(name) = function_field_name(child, source) {
                    let qualified = join_path(prefix, name);
                    let from = Some(qualified.as_str());
                    collect_refs(child, source, prefix, from, is_test_file, scope, out);
                }
            }
            "new_expression" => {
                let module_scope = join_path(scope.module(), MODULE_SCOPE);
                let class = child
                    .child_by_field_name("constructor")
                    .and_then(|c| dotted_name(c, source))
                    .filter(|name| !scope.is_shadowed(child, name))
                    .and_then(|name| type_ref(&name, scope));
                if let Some((class, target)) = class {
                    let module = match &target {
                        RefTarget::ModuleDefault(module) => RefTarget::Module(module.clone()),
                        target => target.clone(),
                    };
                    for (to_name, to_target) in
                        [(format!("{class}::constructor"), module), (class, target)]
                    {
                        out.push(RefDecl {
                            from_qualified_path: current_fn.unwrap_or(&module_scope).to_string(),
                            to_name,
                            kind: EdgeKind::Calls,
                            to_target,
                        });
                    }
                }
                if let Some(args) = child.child_by_field_name("arguments") {
                    collect_arguments(args, source, prefix, current_fn, is_test_file, scope, out);
                }
            }
            // A property read. A call's own callee never gets here (see `collect_call`).
            "member_expression" => {
                let module_scope = join_path(scope.module(), MODULE_SCOPE);
                if let Some((to_name, to_target)) = member_ref(child, false, source, scope)
                    .filter(|_| !is_builtin_member_call(child, source))
                {
                    out.push(RefDecl {
                        from_qualified_path: current_fn.unwrap_or(&module_scope).to_string(),
                        to_name,
                        kind: EdgeKind::References,
                        to_target,
                    });
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // A class or interface named in a signature, an annotation or a cast.
            "type_identifier" | "nested_type_identifier" => {
                let owner = current_fn
                    .map(str::to_string)
                    .or_else(|| enclosing_type_path(child, source, scope));
                let target = dotted_name(child, source).and_then(|name| type_ref(&name, scope));
                if let (Some(from), Some((to_name, to_target))) = (owner, target) {
                    out.push(RefDecl {
                        from_qualified_path: from,
                        to_name,
                        kind: EdgeKind::References,
                        to_target,
                    });
                }
            }
            "interface_declaration" => {
                push_base_refs(child, source, prefix, scope, out);
                if let Some(body) = child.child_by_field_name("body") {
                    collect_refs(body, source, prefix, current_fn, is_test_file, scope, out);
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                push_base_refs(child, source, prefix, scope, out);
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    collect_refs(
                        body,
                        source,
                        &new_prefix,
                        current_fn,
                        is_test_file,
                        scope,
                        out,
                    );
                }
            }
            // A bare identifier handed somewhere as *data* rather than called — a JSX
            // attribute's expression value (`component={Foo}`, the shape a React
            // Navigation-style route registry uses) or an object-literal property's value
            // (`{ screen: Foo }`) — is a real dependency edge `call_expression`-only
            // extraction always missed. Emitted as `References` (already used by
            // impact-lang-rust's enum-variant references, already unioned into
            // blast-radius traversal), resolved through the same `scope` a call-target
            // identifier would be, so it gets the same confidence tiering.
            //
            // Only emitted when `scope.bare` finds real evidence (an import or a same-file
            // top-level declaration) — unlike a call target, which falls back to a
            // project-wide short-name match when `Opaque` (see `linker::resolve_ref`) and
            // accepts the false-positive risk as the cost of not missing a real call, a
            // value reference has no such excuse to fall back on: React's own callback-prop
            // convention (`onDone`, `onSave`, `onSuccess`, ...) means a *local* parameter
            // forwarded as a JSX attribute value collides with an unrelated same-named
            // symbol elsewhere in the project constantly, and `Opaque` here means exactly
            // that — no import, no local declaration, nothing tying this name to any
            // particular target at all.
            "jsx_attribute" => {
                if let Some(from) = current_fn {
                    if let Some(identifier) = jsx_attribute_value_identifier(child) {
                        if let Ok(name) = identifier.utf8_text(source) {
                            let to_target = scope.value_target(identifier, name);
                            if !matches!(to_target, RefTarget::Opaque) {
                                out.push(RefDecl {
                                    from_qualified_path: from.to_string(),
                                    to_name: scope.original_name(name).to_string(),
                                    kind: EdgeKind::References,
                                    to_target,
                                });
                            }
                        }
                    }
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // A JSX tag name itself (`<Screen>`, `<Screen.Scrollable>`) — the single most
            // common way a React/React Native component is actually consumed, and,
            // distinctly from every other data-position case above, never a call, an
            // attribute value, or an object-literal value at all. `jsx_attribute`'s own
            // handling only ever sees a value passed *into* a tag (`component={Foo}`), not
            // the tag itself, so a component only ever rendered as `<Foo>` produced no
            // edge before this arm existed.
            "jsx_opening_element" | "jsx_self_closing_element" => {
                if let Some(from) = current_fn {
                    if let Some(identifier) = child
                        .child_by_field_name("name")
                        .and_then(jsx_tag_name_identifier)
                    {
                        if let Ok(name) = identifier.utf8_text(source) {
                            let to_target = scope.value_target(identifier, name);
                            if !matches!(to_target, RefTarget::Opaque) {
                                out.push(RefDecl {
                                    from_qualified_path: from.to_string(),
                                    to_name: scope.original_name(name).to_string(),
                                    kind: EdgeKind::References,
                                    to_target,
                                });
                            }
                        }
                    }
                }
                if !is_test_file {
                    collect_route_registration(child, source, prefix, scope, out);
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            "pair" => {
                if !is_test_file {
                    collect_route_registration(child, source, prefix, scope, out);
                }
                if let Some(from) = current_fn {
                    if let Some(value) = child.child_by_field_name("value") {
                        if value.kind() == "identifier" {
                            if let Ok(name) = value.utf8_text(source) {
                                let to_target = scope.value_target(value, name);
                                if !matches!(to_target, RefTarget::Opaque) {
                                    out.push(RefDecl {
                                        from_qualified_path: from.to_string(),
                                        to_name: scope.original_name(name).to_string(),
                                        kind: EdgeKind::References,
                                        to_target,
                                    });
                                }
                            }
                        }
                    }
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // `{ ...defaultOptions, detachPreviousScreen: true }` — the object being spread
            // is read, not called, and is how a navigator overrides one option of a shared
            // set. Only a bare identifier is a reference; `...getOptions()` is a call that
            // `collect_refs` already finds by recursing.
            "spread_element" => {
                if let Some(from) = current_fn {
                    if let Some(spread) = child.named_child(0) {
                        if spread.kind() == "identifier" {
                            if let Ok(name) = spread.utf8_text(source) {
                                let to_target = scope.value_target(spread, name);
                                if !matches!(to_target, RefTarget::Opaque) {
                                    out.push(RefDecl {
                                        from_qualified_path: from.to_string(),
                                        to_name: scope.original_name(name).to_string(),
                                        kind: EdgeKind::References,
                                        to_target,
                                    });
                                }
                            }
                        }
                    }
                }
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
            // A name used as a value anywhere else: `retry = withBackoff`, `cond ? a : b`,
            // `fn === noop`. Only one this file imports or declares counts.
            "identifier" => {
                if let (Some(from), Ok(name)) = (current_fn, child.utf8_text(source)) {
                    let to_target = scope.value_target(child, name);
                    if !is_binding_position(child) && !matches!(to_target, RefTarget::Opaque) {
                        out.push(RefDecl {
                            from_qualified_path: from.to_string(),
                            to_name: scope.original_name(name).to_string(),
                            kind: EdgeKind::References,
                            to_target,
                        });
                    }
                }
            }
            // A leaf node (`{ Foo }`, shorthand for `{ Foo: Foo }`) — no children to
            // recurse into.
            "shorthand_property_identifier" => {
                if let Some(from) = current_fn {
                    if let Ok(name) = child.utf8_text(source) {
                        let to_target = scope.value_target(child, name);
                        if !matches!(to_target, RefTarget::Opaque) {
                            out.push(RefDecl {
                                from_qualified_path: from.to_string(),
                                to_name: scope.original_name(name).to_string(),
                                kind: EdgeKind::References,
                                to_target,
                            });
                        }
                    }
                }
            }
            _ => {
                collect_refs(child, source, prefix, current_fn, is_test_file, scope, out);
            }
        }
    }
}

/// Whether an identifier names what is being bound, or a callee or tag `collect_refs`
/// records on its own, rather than a value being used.
fn is_binding_position(identifier: Node) -> bool {
    identifier.parent().is_some_and(|parent| {
        let field = match parent.kind() {
            "variable_declarator"
            | "function_declaration"
            | "function_expression"
            | "generator_function"
            | "generator_function_declaration"
            | "enum_declaration"
            | "namespace_import"
            | "internal_module" => "name",
            "required_parameter" | "optional_parameter" => "pattern",
            "arrow_function" => "parameter",
            "for_in_statement" | "assignment_pattern" => "left",
            "catch_clause" => "parameter",
            "call_expression" => "function",
            "new_expression" => "constructor",
            "formal_parameters" | "array_pattern" | "object_pattern" | "rest_pattern"
            | "import_specifier" | "export_specifier" | "import_clause" => return true,
            "pair_pattern" => "value",
            _ => return false,
        };
        parent.child_by_field_name(field) == Some(identifier)
    })
}

/// An `Extends` reference from a class or interface to everything it extends or implements.
fn push_base_refs(
    declaration: Node,
    source: &[u8],
    prefix: &str,
    scope: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let Some(name) = field_text(declaration, "name", source) else {
        return;
    };
    for (to_name, to_target) in base_classes(declaration, source, scope) {
        out.push(RefDecl {
            from_qualified_path: join_path(prefix, name),
            to_name,
            kind: EdgeKind::Extends,
            to_target,
        });
    }
}

/// The qualified path of the class or interface a field's or member's annotation stands in.
fn enclosing_type_path(node: Node, source: &[u8], scope: &FileContext) -> Option<String> {
    let mut at = node.parent();
    while let Some(ancestor) = at {
        if is_class(ancestor) || ancestor.kind() == "interface_declaration" {
            let name = field_text(ancestor, "name", source)?;
            return Some(join_path(scope.module(), name));
        }
        at = ancestor.parent();
    }
    None
}

/// The `collect_refs` counterpart to `push_fn_valued_declarators`: for each
/// `variable_declarator` in a `const`/`let`/`var` declaration whose value is an
/// `arrow_function` or `function_expression`, recurse into that function with `current_fn`
/// switched to the declarator's name — mirroring the `function_declaration` arm above.
/// Recursing from the function node itself (not just its `body` field) matters for a
/// concise/expression-bodied arrow function like `() => helper()`: there, tree-sitter puts
/// the call expression directly in the `body` field rather than inside a
/// `statement_block`, so descending from the function node lets the normal per-child
/// dispatch below (the `call_expression` arm) match it either way. Any other declarator
/// (not function-valued, e.g. `const data = fetchData();`) isn't a new function scope, so
/// it recurses with `current_fn` unchanged — same as today's default fallthrough.
#[allow(clippy::too_many_arguments)]
fn collect_refs_fn_valued_declarators(
    decl: Node,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    is_test_file: bool,
    scope: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = decl.walk();
    for declarator in decl.children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let fn_value = declarator.child_by_field_name("value").filter(|v| {
            matches!(
                v.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            )
        });
        match (field_text(declarator, "name", source), fn_value) {
            (Some(name), Some(value)) => {
                let qualified = join_path(prefix, name);
                collect_refs(
                    value,
                    source,
                    prefix,
                    Some(&qualified),
                    is_test_file,
                    scope,
                    out,
                );
            }
            // Not a function, but its initializer may still run a call, or be (or
            // contain) an array literal — a saga/event-handler registry
            // (`const sagas = [fooSaga, barSaga]`) is the same "value, not a call" shape
            // as the JSX-attribute/object-literal cases below, just inside an array. At
            // the top level (`current_fn` is `None`) the binding is the only thing either
            // can be attributed to. Inside a function the enclosing function is the
            // better answer, so nothing changes there.
            (Some(name), None)
                if current_fn.is_none()
                    && (contains_call(declarator) || contains_array(declarator)) =>
            {
                let qualified = join_path(prefix, name);
                collect_refs(
                    declarator,
                    source,
                    prefix,
                    Some(&qualified),
                    is_test_file,
                    scope,
                    out,
                );
            }
            _ => collect_refs(
                declarator,
                source,
                prefix,
                current_fn,
                is_test_file,
                scope,
                out,
            ),
        }
    }
}

/// Strips the surrounding quotes from a `string` node's raw source text. Doesn't handle
/// template literals or escape sequences — a dynamic or composed path can't be resolved
/// structurally anyway, so this only ever needs to read a plain literal.
fn ts_string_text(node: Node, source: &[u8]) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let text = node.utf8_text(source).ok()?;
    Some(
        text.trim_matches(|c| c == '"' || c == '\'' || c == '`')
            .to_string(),
    )
}

/// An `app.get(path, handler)`-style Express/Fastify route registration, if `call` is
/// one — see the module doc for why both frameworks share this detector. `handler` is
/// only recognized as a plain identifier or `object.method` reference; an inline
/// function/arrow-function handler yields `None` rather than guessing at a name.
fn express_route_call(call: Node, source: &[u8]) -> Option<(String, String, String)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    let verb = field_text(function, "property", source)?.to_uppercase();
    if !HTTP_VERBS.contains(&verb.as_str()) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let path_arg = arguments.named_child(0)?;
    let path = ts_string_text(path_arg, source)?;

    let handler_arg = arguments.named_child(1)?;
    if !matches!(handler_arg.kind(), "identifier" | "member_expression") {
        return None;
    }
    let handler = last_identifier_text(handler_arg, source)?.to_string();

    Some((verb, path, handler))
}

/// Walks the whole file looking for Express/Fastify route registrations. Unlike
/// `collect_refs`, this doesn't need to track an enclosing function or prefix: a route's
/// `symbol_name` is the handler being registered, not whichever function happens to make
/// the registration call, so a plain recursive walk is enough — matching
/// `impact-lang-go`'s `net/http` detector, which has the same shape of independence.
fn collect_contracts(
    node: Node,
    source: &[u8],
    config: &DetectorConfig,
    out: &mut Vec<ContractRef>,
) {
    if node.kind() == "call_expression"
        && config
            .api_frameworks
            .iter()
            .any(|f| f == "express" || f == "fastify")
    {
        if let Some((verb, path, handler)) = express_route_call(node, source) {
            out.push(ContractRef {
                contract_kind: ContractKind::ApiRoute,
                contract_id: format!("{verb} {path}"),
                symbol_name: handler,
                role: ContractRole::Produces,
            });
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_contracts(child, source, config, out);
    }
}
