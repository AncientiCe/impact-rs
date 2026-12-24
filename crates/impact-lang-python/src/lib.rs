//! A Python `LanguageAdapter`. Mirrors `impact-lang-ts`'s structure and scope
//! boundaries exactly (see its module doc): functions, classes, and methods
//! (`extract_symbols`), calls including method calls (`extract_references`), no
//! contract detection (`extract_contract_refs` always returns empty — an honest empty
//! result, not a stub). Confirmed via a real parse-tree dump before writing this: Python
//! reuses one node kind (`function_definition`) for both free functions and methods (no
//! separate "method" kind the way Go has `method_declaration`), so the symbol walker
//! needs no impl-block-style special case — just recursion into a class's `body`.
//!
//! Unlike TypeScript, this adapter *does* detect tests: pytest's actual discovery rule is
//! "any function/method whose name starts with `test`" (no framework-specific attribute
//! or decorator required, unlike Jest/Vitest/Mocha's need-a-call-to-`test()`/`it()`
//! ambiguity that made TypeScript skip this) — cheap, unambiguous, and matches both
//! plain pytest functions and `unittest.TestCase` methods (which follow the same
//! `test`-prefix convention).
//!
//! Also detects one API contract shape (gated on `impact.toml`'s `api_frameworks`
//! containing `"fastapi"` and/or `"flask"`, both on by default): a route decorator
//! directly above a `def`, e.g. `@app.get("/payments")` (FastAPI, and Flask 2.0+'s
//! verb-method aliases) or `@app.route("/payments", methods=["POST"])` (Flask's
//! original form — verb read from the first string in `methods=[...]`, defaulting to
//! `GET` when the keyword is absent, matching Flask's own default). Confirmed via a real
//! parse-tree dump before writing this: a decorator's argument list holds positional
//! `string` nodes and `keyword_argument` nodes side by side, same shape either form
//! needs to read. The decorated function *is* the handler — unlike axum/net/http's
//! `.route(path, verb(handler))` call, there's no separate handler argument to extract,
//! so `symbol_name` is just the decorated function's own qualified path.

mod contracts;
mod fixtures;
mod flow;
mod imports;
mod references;
mod types;
mod values;

use std::path::Path;

use impact_core::{
    ContractRef, DetectorConfig, FileAst, LanguageAdapter, NodeKind, RefDecl, SymbolDecl,
    MODULE_SCOPE,
};
use tree_sitter::Node;

pub struct PythonAdapter {
    config: DetectorConfig,
}

impl PythonAdapter {
    pub fn new(config: DetectorConfig) -> Self {
        Self { config }
    }

    pub(crate) fn language() -> tree_sitter::Language {
        tree_sitter_python::LANGUAGE.into()
    }
}

impl Default for PythonAdapter {
    fn default() -> Self {
        Self::new(DetectorConfig::default())
    }
}

impl LanguageAdapter for PythonAdapter {
    fn language_id(&self) -> &'static str {
        "python"
    }

    fn file_globs(&self) -> &[&str] {
        &["**/*.py"]
    }

    fn parse_file(&self, path: &Path, source: &str) -> anyhow::Result<FileAst> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&Self::language())?;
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
        // The module's own scope: what top-level calls are attributed to and what an
        // import of this module points at (see `MODULE_SCOPE`). Every module has one,
        // since every module runs its own top level on import; it spans only line 1 so it
        // stays out of the way of `compute_diff_impact` matching a touched line to its
        // symbol. A pytest test module's is test code — its top level runs on collection.
        let mut out = vec![SymbolDecl {
            kind: NodeKind::Module,
            qualified_path: join_path(&prefix, MODULE_SCOPE),
            line: 1,
            end_line: 1,
            is_test: is_pytest_file(&ast.path),
            is_generated: false,
            is_default_export: false,
            is_abstract: false,
            method: None,
        }];
        walk(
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
        let importer = imports::importer_path(&ast.path, &prefix);
        let root = ast.tree.root_node();
        let names = imports::build_scope(root, source, &prefix, &importer);
        let mut out = imports::module_imports(root, source, &prefix, &importer);
        if imports::is_package_init(&ast.path) {
            let passed_on = imports::package_reexports(root, source, &prefix, &importer);
            out.extend(passed_on);
        }
        out.extend(references::collect(root, source, &ast.path, &names));
        out
    }

    fn extract_contract_refs(&self, ast: &FileAst) -> Vec<ContractRef> {
        let prefix = module_prefix(&ast.path);
        let mut out = Vec::new();
        contracts::collect_contracts(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &prefix,
            &self.config,
            &mut out,
        );
        out
    }
}

/// Derives a module path from a file path relative to the project root, e.g.
/// `src/payment/service.py` -> `payment::service`. `__init__.py` is special-cased to
/// represent its own directory (the package), not an `__init__` submodule — the same
/// treatment `impact-lang-rust` gives `mod.rs`. Same approximation and rationale as every
/// other adapter's `module_prefix`: doesn't follow `sys.path` manipulation, namespace
/// packages, or relative-import resolution — good enough for structural blast-radius.
fn module_prefix(rel_path: &str) -> String {
    let path = rel_path.replace('\\', "/");
    let path = path.strip_prefix("src/").unwrap_or(&path);
    let path = path.strip_suffix(".py").unwrap_or(path);
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.last() == Some(&"__init__") {
        segments.pop();
    }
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

/// pytest's default test-file pattern (`python_files = test_*.py *_test.py`).
fn is_pytest_file(rel_path: &str) -> bool {
    let path = rel_path.replace('\\', "/");
    let filename = path.rsplit('/').next().unwrap_or(&path);
    filename.ends_with(".py") && (filename.starts_with("test_") || filename.ends_with("_test.py"))
}

/// pytest's actual discovery rule, applied identically to free functions and methods:
/// any name starting with `test` — no decorator or base-class check required. This also
/// happens to match `unittest.TestCase` methods, which follow the same naming
/// convention.
fn is_pytest_name(name: &str) -> bool {
    name.starts_with("test")
}

/// Walks top-level declarations and class bodies, extracting one `SymbolDecl` per
/// function, class, and method. Doesn't descend into function bodies — nested
/// declarations are out of scope, matching every other adapter's `walk`.
fn walk(node: Node, source: &[u8], prefix: &str, out: &mut Vec<SymbolDecl>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_definition" => {
                let accessor = accessor(child, source);
                if accessor == Some(Accessor::Setter) {
                    continue;
                }
                if let Some(name) = field_text(child, "name", source) {
                    push(
                        out,
                        // Read like an attribute, never called.
                        match accessor {
                            Some(Accessor::Getter) => NodeKind::Field,
                            _ => NodeKind::Function,
                        },
                        prefix,
                        name,
                        child,
                        is_pytest_name(name),
                    );
                }
            }
            "class_definition" => class(child, source, prefix, out),
            // `@decorator\ndef foo(): ...` wraps the real definition one level down —
            // unwrap transparently, same as TypeScript's `export_statement` handling.
            "decorated_definition" => {
                walk(child, source, prefix, out);
            }
            "expression_statement" => {
                if let Some((name, _)) = module_level_binding(child, source) {
                    push(out, NodeKind::Field, prefix, name, child, false);
                }
            }
            _ if is_nesting(child) => walk_nested(child, source, prefix, out),
            _ => {}
        }
    }
}

/// A class with everything in it.
fn class(node: Node, source: &[u8], prefix: &str, out: &mut Vec<SymbolDecl>) {
    let Some(name) = field_text(node, "name", source) else {
        return;
    };
    push(out, NodeKind::Type, prefix, name, node, false);
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let prefix = join_path(prefix, name);
    let start = out.len();
    walk(body, source, &prefix, out);
    // A property, or what its value calls, says more than a plain field.
    let known: Vec<String> = out[start..]
        .iter()
        .map(|symbol| symbol.qualified_path.clone())
        .collect();
    for (field, set) in fields(body, source) {
        if !known.contains(&join_path(&prefix, field)) {
            push(out, NodeKind::Value, &prefix, field, set, false);
        }
    }
}

/// The classes under an `if` or a `try`: `if TYPE_CHECKING:` often holds some that only say
/// what something is. A function there is mostly what stands in for one that can't be imported.
fn walk_nested(node: Node, source: &[u8], prefix: &str, out: &mut Vec<SymbolDecl>) {
    for child in named_children(node) {
        match child.kind() {
            "class_definition" => class(child, source, prefix, out),
            "decorated_definition" => walk_nested(child, source, prefix, out),
            _ if is_nesting(child) => walk_nested(child, source, prefix, out),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accessor {
    /// `@property`, `@cached_property`, `@functools.cached_property`.
    Getter,
    /// `@price.setter` / `@price.deleter`: a second body under the property's own name.
    Setter,
}

/// Which half of a property a decorated `def` is, if either.
fn accessor(definition: Node, source: &[u8]) -> Option<Accessor> {
    decorators(definition).into_iter().find_map(|expression| {
        let name = last_identifier_text(expression, source)?;
        match name {
            "setter" | "deleter" if expression.kind() == "attribute" => Some(Accessor::Setter),
            _ if name.ends_with("property") => Some(Accessor::Getter),
            _ => None,
        }
    })
}

/// The rightmost identifier-like leaf in a callee expression: `foo` for `foo()`, `method`
/// for `t.method()` (an `attribute` node). Same structural, non-type-aware approach as
/// every other adapter's `last_identifier_text`.
fn last_identifier_text<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if node.kind() == "identifier" {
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

/// `models.Order` as `models::Order`; `None` for anything but plain names and dots.
fn dotted_type(node: Node, source: &[u8]) -> Option<String> {
    match node.kind() {
        "identifier" => node.utf8_text(source).ok().map(str::to_string),
        "attribute" => {
            let object = dotted_type(node.child_by_field_name("object")?, source)?;
            Some(format!(
                "{object}::{}",
                field_text(node, "attribute", source)?
            ))
        }
        _ => None,
    }
}

fn starts_uppercase(text: &str) -> bool {
    text.trim_start_matches('_')
        .chars()
        .next()
        .is_some_and(char::is_uppercase)
}

/// The parts of a node that aren't only punctuation.
fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

/// Whether what is under a node is still on the level of what is around it.
fn is_nesting(node: Node) -> bool {
    matches!(
        node.kind(),
        "if_statement"
            | "elif_clause"
            | "else_clause"
            | "try_statement"
            | "except_clause"
            | "finally_clause"
            | "with_statement"
            | "block"
    )
}

/// The plain names in what is assigned to: `a`, or each of `a, (b, *c)`.
fn bound_names<'a>(target: Node, source: &'a [u8]) -> Vec<&'a str> {
    match target.kind() {
        "identifier" => target.utf8_text(source).into_iter().collect(),
        "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" | "tuple"
        | "as_pattern_target" => {
            let parts = named_children(target).into_iter();
            parts.flat_map(|part| bound_names(part, source)).collect()
        }
        _ => Vec::new(),
    }
}

/// What stands behind the `@` of each decorator of a definition.
fn decorators(definition: Node) -> Vec<Node> {
    let decorated = definition
        .parent()
        .filter(|p| p.kind() == "decorated_definition");
    let all = decorated.map(named_children).into_iter().flatten();
    all.filter(|c| c.kind() == "decorator")
        .filter_map(|c| c.named_child(0))
        .collect()
}

/// The last name of each decorator: `fixture` for `@pytest.fixture(scope="module")`.
fn decorator_names<'a>(definition: Node, source: &'a [u8]) -> Vec<&'a str> {
    let all = decorators(definition).into_iter();
    let called = all.map(|d| match d.kind() {
        "call" => d.child_by_field_name("function").unwrap_or(d),
        _ => d,
    });
    called
        .filter_map(|d| last_identifier_text(d, source))
        .collect()
}

/// The fields of a class that only hold a value, with where each is first set: those its body
/// sets or annotates, and those its methods set on `self`.
fn fields<'t, 's>(body: Node<'t>, source: &'s [u8]) -> Vec<(&'s str, Node<'t>)> {
    let mut found: Vec<(&str, Node)> = Vec::new();
    let mut add = |name: &'s str, node: Node<'t>| {
        let is_special = name.starts_with("__") && name.ends_with("__");
        if !is_special && !found.iter().any(|(own, _)| *own == name) {
            found.push((name, node));
        }
    };
    let mut open = vec![body];
    let mut methods = Vec::new();
    while let Some(node) = open.pop() {
        for child in named_children(node) {
            match child.kind() {
                "expression_statement" => {
                    let assignment = find_child_of_kind(child, "assignment");
                    let left = assignment.and_then(|a| a.child_by_field_name("left"));
                    for name in left.map(|l| bound_names(l, source)).unwrap_or_default() {
                        add(name, child);
                    }
                }
                "decorated_definition" => methods.extend(child.child_by_field_name("definition")),
                "function_definition" => methods.push(child),
                _ if is_nesting(child) => open.push(child),
                _ => {}
            }
        }
    }
    for method in methods.iter().filter(|m| m.kind() == "function_definition") {
        let first = method.child_by_field_name("parameters");
        let first = first.and_then(|p| p.named_child(0));
        let Some(own) = first.and_then(references::parameter_name) else {
            continue;
        };
        let own = own.utf8_text(source).unwrap_or_default();
        if let Some(body) = method.child_by_field_name("body") {
            set_on(own, body, source, &mut add);
        }
    }
    found
}

/// Finds what is set on the variable `own`: `self.total = 1`.
fn set_on<'t, 's>(
    own: &str,
    node: Node<'t>,
    source: &'s [u8],
    add: &mut dyn FnMut(&'s str, Node<'t>),
) {
    for child in named_children(node) {
        if child.kind() == "class_definition" {
            continue;
        }
        if child.kind() == "assignment" {
            let left = child.child_by_field_name("left");
            let targets = match left {
                Some(left) if left.kind() == "attribute" => vec![left],
                Some(left) => named_children(left),
                None => Vec::new(),
            };
            for target in targets {
                let is_own = field_text(target, "object", source) == Some(own);
                if let (true, Some(name)) = (is_own, field_text(target, "attribute", source)) {
                    add(name, child);
                }
            }
        }
        set_on(own, child, source, add);
    }
}

fn find_child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

/// A module-level assignment whose right-hand side *calls* something runs that call on
/// import, which makes the binding a call site with a name — the only name there is to
/// attribute the call to, since no function encloses it. Without this,
/// `SETTINGS = load_config()` disappeared from `load_config`'s blast radius entirely.
///
/// An assignment that calls nothing (`DEBUG = True`) isn't a call site and isn't indexed:
/// this is about not losing edges, not about cataloguing constants.
fn module_level_binding<'a>(statement: Node<'a>, source: &'a [u8]) -> Option<(&'a str, Node<'a>)> {
    let assignment = find_child_of_kind(statement, "assignment")?;
    let left = assignment.child_by_field_name("left")?;
    if left.kind() != "identifier" {
        return None;
    }
    let right = assignment.child_by_field_name("right")?;
    if !contains_call(right) {
        return None;
    }
    Some((left.utf8_text(source).ok()?, assignment))
}

/// Whether this subtree performs a call — the test for "does this initializer do work?".
fn contains_call(node: Node) -> bool {
    if node.kind() == "call" {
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

/// Strips the surrounding quotes from a Python `string` node's raw source text. Doesn't
/// handle f-strings, concatenation, or escape sequences — a dynamic or composed path
/// can't be resolved structurally anyway, so this only ever needs to read a plain literal.
fn python_string_text(node: Node, source: &[u8]) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let text = node.utf8_text(source).ok()?;
    Some(text.trim_matches(|c| c == '"' || c == '\'').to_string())
}
