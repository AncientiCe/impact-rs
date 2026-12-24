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
//! (`extract_references`). The members of an `interface` and of an object type with a name
//! are indexed the way those of a class are, nested under its name. What members are used
//! on is followed to its type (`facts`, `written`, `values`), and only where nothing can be
//! said about that is a call tied by module and name, which even then finds the members of
//! a type that is never implemented as a class here.
//!
//! A named function-scope isn't only `function foo() {}` —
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

mod bindings;
mod contracts;
mod facts;
mod imports;
mod names;
mod references;
mod routes;
mod scopes;
mod symbols;
mod syntax;
mod tsconfig;
mod values;
mod written;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use impact_core::{
    Bindings, ContractRef, DetectorConfig, FileAst, LanguageAdapter, NodeKind, RefDecl, SymbolDecl,
    MODULE_SCOPE,
};
use tree_sitter::Node;

use bindings::{collect_bindings, collect_field_types};
use contracts::collect_contracts;
use facts::facts;
use imports::{build_scope, module_imports, namespace_imports};
use references::{collect_refs, FileContext};
use routes::push_route_registrations;
use symbols::{
    mark_default_export, merge_interface_values, merge_same_named, push_anonymous_default_export,
    push_object_valued_top_level, walk,
};
use tsconfig::PathAlias;
use values::Reader;

/// The modules of Node.js that are mostly imported without `node:` in front.
const NODE_MODULES: &[&str] = &[
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "crypto",
    "events",
    "fs",
    "http",
    "http2",
    "https",
    "net",
    "os",
    "path",
    "process",
    "querystring",
    "readline",
    "stream",
    "tls",
    "url",
    "util",
    "vm",
    "worker_threads",
    "zlib",
];

#[derive(Default)]
pub struct TsAdapter {
    config: DetectorConfig,
    path_aliases: Vec<PathAlias>,
    /// The packages the project depends on.
    dependencies: HashSet<String>,
}

impl TsAdapter {
    /// Reads `tsconfig.json` (falling back to `jsconfig.json`) at `project_root` for
    /// `compilerOptions.paths`/`baseUrl`, so imports written through a project's own
    /// module-alias convention (`@scope/*`, or a bare catch-all `"*"`) resolve the same
    /// way a relative import does. A missing or unparseable config file just means no
    /// aliases — never a hard error, since most projects have neither.
    pub fn new(config: DetectorConfig, project_root: &Path) -> Self {
        let mut path_aliases = tsconfig::load_path_aliases(project_root);
        let manifests = tsconfig::load_manifests(project_root);
        path_aliases.extend(tsconfig::workspace_packages(&manifests));
        Self {
            config,
            path_aliases,
            dependencies: tsconfig::dependencies(&manifests),
        }
    }

    /// Whether what a file imports from `specifier` is certainly not in the project.
    fn is_outside(&self, specifier: &str) -> bool {
        let mut segments = specifier.split('/');
        let first = segments.next().unwrap_or_default();
        let package = match (first.starts_with('@'), segments.next()) {
            (true, Some(name)) => format!("{first}/{name}"),
            _ => first.to_string(),
        };
        specifier.contains(':')
            || self.dependencies.contains(&package)
            || NODE_MODULES.contains(&first)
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
        let is_plain = path.extension().is_some_and(|e| e == "ts");
        let is_broken = tree.root_node().has_error();
        let known = is_broken.then(|| syntax::as_known(source, is_plain));
        let whole = known
            .and_then(|source| parser.parse(source, None))
            .filter(|tree| !tree.root_node().has_error());
        let tree = whole.unwrap_or(tree);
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
        let reader = Reader::new(root, &ast.source, &ast.path, &prefix, is_test_file, self);
        let file = FileContext {
            scope,
            reader,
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
            &file.reader.names,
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
        out.extend(facts(&file.reader, root));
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
