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

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use impact_core::{
    Bindings, ContractKind, ContractRef, ContractRole, DetectorConfig, EdgeKind, FileAst,
    FileScope, LanguageAdapter, NodeKind, RefDecl, RefTarget, SymbolDecl, MODULE_SCOPE,
};
use tree_sitter::Node;

const HTTP_VERBS: &[&str] = &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

pub struct PythonAdapter {
    config: DetectorConfig,
}

impl PythonAdapter {
    pub fn new(config: DetectorConfig) -> Self {
        Self { config }
    }

    fn language() -> tree_sitter::Language {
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
        let importer = importer_path(&ast.path, &prefix);
        let scope = build_scope(ast.tree.root_node(), source, &prefix, &importer);
        let root = ast.tree.root_node();
        let mut bindings = Bindings::default();
        collect_bindings(root, source, &root.byte_range(), &mut bindings);
        let mut attributes = HashMap::new();
        collect_attribute_types(root, source, &bindings, &mut attributes);
        let mut out = module_imports(root, source, &prefix, &importer);
        if is_package_init(&ast.path) {
            out.extend(package_reexports(root, source, &prefix, &importer));
        }
        let file = FileContext {
            scope,
            bindings,
            attributes: attributes
                .into_iter()
                .filter_map(|(name, declared)| Some((name, declared?)))
                .collect(),
        };
        collect_refs(
            root,
            source,
            &Place {
                prefix: &prefix,
                class: None,
                function: None,
            },
            &file,
            &mut out,
        );
        out
    }

    fn extract_contract_refs(&self, ast: &FileAst) -> Vec<ContractRef> {
        let prefix = module_prefix(&ast.path);
        let mut out = Vec::new();
        collect_contracts(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &prefix,
            &self.config,
            &mut out,
        );
        out
    }
}

/// What one file says about the names used in it.
struct FileContext {
    scope: FileScope,
    /// What each parameter and local variable holds.
    bindings: Bindings,
    /// The type of each `self.<name>` the file's classes set or annotate.
    attributes: HashMap<String, String>,
}

/// Where in the file a reference stands.
#[derive(Clone, Copy)]
struct Place<'a> {
    /// The qualified path a definition here is indexed under.
    prefix: &'a str,
    /// The enclosing class, by its path within the file (`Outer::Inner`).
    class: Option<&'a str>,
    /// The enclosing symbol the reference belongs to, if any but the module itself.
    function: Option<&'a str>,
}

/// Whether the file is a package's `__init__.py`, whose imports are what the package offers
/// under its own name.
fn is_package_init(rel_path: &str) -> bool {
    rel_path == "__init__.py" || rel_path.ends_with("/__init__.py")
}

/// The path relative imports in a file are resolved against: its module path, except that a
/// package's `__init__.py`, whose module path is the package's own, still counts as a file
/// *in* the package. `from .orders import Order` there means the package's `orders`.
fn importer_path(rel_path: &str, prefix: &str) -> String {
    if is_package_init(rel_path) {
        join_path(prefix, "__init__")
    } else {
        prefix.to_string()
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
            "class_definition" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    if let Some(body) = child.child_by_field_name("body") {
                        let new_prefix = join_path(prefix, name);
                        walk(body, source, &new_prefix, out);
                    }
                }
            }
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
    let decorated = definition
        .parent()
        .filter(|p| p.kind() == "decorated_definition")?;
    let mut cursor = decorated.walk();
    let found = decorated
        .children(&mut cursor)
        .filter(|c| c.kind() == "decorator")
        .filter_map(|c| c.named_child(0))
        .find_map(|expression| {
            let name = last_identifier_text(expression, source)?;
            match name {
                "setter" | "deleter" if expression.kind() == "attribute" => Some(Accessor::Setter),
                _ if name.ends_with("property") => Some(Accessor::Getter),
                _ => None,
            }
        });
    found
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

/// Reads this file's `import` statements and its own top-level definitions into a
/// `FileScope`.
///
/// A name that no import introduces and this file doesn't define is `Opaque`: Python
/// requires an import to reach another module, so the absence of one is real evidence
/// that a same-named function elsewhere in the project isn't the target.
///
/// An import further down — inside a function, or under `if TYPE_CHECKING:` — counts for the
/// whole file as well.
fn build_scope(root: Node, source: &[u8], prefix: &str, importer: &str) -> FileScope {
    let mut scope = FileScope::new(prefix, RefTarget::Opaque);
    collect_nested_imports(root, source, importer, &mut scope);
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "import_from_statement" => collect_from_import(child, source, importer, &mut scope),
            "import_statement" => collect_plain_import(child, source, &mut scope),
            "function_definition" | "class_definition" => {
                if let Some(name) = field_text(child, "name", source) {
                    scope.declare_local(name);
                }
            }
            "expression_statement" => {
                if let Some(name) = find_child_of_kind(child, "assignment")
                    .and_then(|a| a.child_by_field_name("left"))
                    .filter(|left| left.kind() == "identifier")
                    .and_then(|left| left.utf8_text(source).ok())
                {
                    scope.declare_local(name);
                }
            }
            // `@app.route(...)` and friends wrap the definition one level down.
            "decorated_definition" => {
                if let Some(definition) = child.child_by_field_name("definition") {
                    if let Some(name) = field_text(definition, "name", source) {
                        scope.declare_local(name);
                    }
                }
            }
            _ => {}
        }
    }
    scope
}

/// `from a.util import camelize_order`, `from . import helpers`, `from .util import *`.
fn collect_from_import(statement: Node, source: &[u8], prefix: &str, scope: &mut FileScope) {
    let Some(module) = statement
        .child_by_field_name("module_name")
        .and_then(|m| python_module_path(m, source, prefix))
    else {
        return;
    };

    let mut cursor = statement.walk();
    let mut names = Vec::new();
    let mut wildcard = false;
    for child in statement.children(&mut cursor) {
        match child.kind() {
            "wildcard_import" => wildcard = true,
            "dotted_name" | "aliased_import" => names.push(child),
            _ => {}
        }
    }
    if wildcard {
        scope.add_wildcard(module);
        return;
    }
    // The first `dotted_name` is the module itself, not an imported name.
    let module_name = statement.child_by_field_name("module_name");
    for name in names {
        if Some(name) == module_name {
            continue;
        }
        match name.kind() {
            "aliased_import" => {
                if let (Some(alias), Some(original)) = (
                    field_text(name, "alias", source),
                    field_text(name, "name", source),
                ) {
                    scope.add_aliased_import(alias, original.replace('.', "::"), &module);
                }
            }
            _ => {
                if let Ok(local) = name.utf8_text(source) {
                    scope.add_import(local, &module);
                }
            }
        }
    }
}

/// `import a.util` / `import a.util as helpers` — binds the name a call site would write
/// in front of the dot (`a.util.f()` writes `a`; the alias form writes `helpers`).
fn collect_plain_import(statement: Node, source: &[u8], scope: &mut FileScope) {
    let mut cursor = statement.walk();
    for child in statement.children(&mut cursor) {
        match child.kind() {
            "dotted_name" => {
                if let Ok(text) = child.utf8_text(source) {
                    if let Some(head) = text.split('.').next() {
                        scope.add_import(head, head);
                    }
                }
            }
            "aliased_import" => {
                let module = child
                    .child_by_field_name("name")
                    .and_then(|n| n.utf8_text(source).ok())
                    .map(|text| text.replace('.', "::"));
                if let (Some(alias), Some(module)) = (field_text(child, "alias", source), module) {
                    scope.add_import(alias, module);
                }
            }
            _ => {}
        }
    }
}

/// Turns an import's module reference into this adapter's `::` module path, resolving the
/// leading dots of a relative import against the importing file's own package — one dot
/// is that package, each further dot climbs one level out.
///
/// `prefix` is the importing file's path as `importer_path` gives it.
fn python_module_path(node: Node, source: &[u8], prefix: &str) -> Option<String> {
    if node.kind() == "relative_import" {
        let mut package: Vec<&str> = prefix.split("::").filter(|s| !s.is_empty()).collect();
        // The file's own module segment isn't part of its package.
        package.pop();

        let text = node.utf8_text(source).ok()?;
        let dots = text.chars().take_while(|c| *c == '.').count();
        for _ in 1..dots {
            package.pop();
        }
        let mut segments: Vec<String> = package.into_iter().map(str::to_string).collect();
        let tail = text.trim_start_matches('.');
        if !tail.is_empty() {
            segments.extend(tail.split('.').map(str::to_string));
        }
        return Some(segments.join("::"));
    }
    Some(node.utf8_text(source).ok()?.replace('.', "::"))
}

/// Every import below the top level, recorded first so a top-level one of the same name
/// replaces it.
fn collect_nested_imports(node: Node, source: &[u8], prefix: &str, scope: &mut FileScope) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "import_from_statement" => collect_from_import(child, source, prefix, scope),
            "import_statement" => collect_plain_import(child, source, scope),
            _ => collect_nested_imports(child, source, prefix, scope),
        }
    }
}

/// Records what each parameter and local variable in this file holds, where the code says
/// so: an annotation (`order: Order`), or a construction (`order = Order()`,
/// `with Client() as client`). Any other binding is recorded as unknown, which is still
/// worth knowing: the name is then not the module-level or imported one it hides.
///
/// A module-level name is recorded only when its type is known. `scope` resolves the rest.
fn collect_bindings(node: Node, source: &[u8], scope: &Range<usize>, out: &mut Bindings) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_definition" | "lambda" => {
                let inner = child.byte_range();
                if let Some(parameters) = child.child_by_field_name("parameters") {
                    let mut each = parameters.walk();
                    for parameter in parameters.named_children(&mut each) {
                        bind_parameter(parameter, source, &inner, out);
                    }
                }
                collect_bindings(child, source, &inner, out);
                continue;
            }
            "assignment" => {
                if let Some(left) = child.child_by_field_name("left") {
                    let declared = child
                        .child_by_field_name("type")
                        .and_then(|t| annotated_type(t, source))
                        .or_else(|| constructed_type(child.child_by_field_name("right")?, source));
                    bind_target(left, declared, source, scope, out);
                }
            }
            "named_expression" => {
                if let Some(name) = child.child_by_field_name("name") {
                    bind_target(name, None, source, scope, out);
                }
            }
            "for_statement" | "for_in_clause" => {
                if let Some(left) = child.child_by_field_name("left") {
                    bind_target(left, None, source, scope, out);
                }
            }
            // `with Client() as client`, `except Failure as error`.
            "as_pattern" => {
                if let Some(alias) = child.child_by_field_name("alias") {
                    let declared = child.named_child(0).and_then(|value| match value.kind() {
                        "call" => constructed_type(value, source),
                        _ => dotted_type(value, source),
                    });
                    bind_target(
                        alias.named_child(0).unwrap_or(alias),
                        declared,
                        source,
                        scope,
                        out,
                    );
                }
            }
            _ => {}
        }
        collect_bindings(child, source, scope, out);
    }
}

fn bind_parameter(parameter: Node, source: &[u8], scope: &Range<usize>, out: &mut Bindings) {
    let name = match parameter.kind() {
        "identifier" => Some(parameter),
        "default_parameter" | "typed_default_parameter" => parameter.child_by_field_name("name"),
        // `name: Type`, `*args: Type`.
        "typed_parameter" => parameter.named_child(0),
        "list_splat_pattern" | "dictionary_splat_pattern" => parameter.named_child(0),
        _ => None,
    };
    let Some(text) = name
        .filter(|n| n.kind() == "identifier")
        .and_then(|n| n.utf8_text(source).ok())
    else {
        return;
    };
    let declared = parameter
        .child_by_field_name("type")
        .and_then(|t| annotated_type(t, source));
    out.add(text, scope.clone(), parameter.start_byte(), declared);
}

/// Binds every name an assignment target holds: `a`, or each of `a, (b, c)`.
fn bind_target(
    target: Node,
    declared: Option<String>,
    source: &[u8],
    scope: &Range<usize>,
    out: &mut Bindings,
) {
    match target.kind() {
        "identifier" => {
            // The whole file starts at byte 0 and no function does, unless the file is
            // nothing but that function.
            let at_module_level = target_is_module_level(target);
            if at_module_level && declared.is_none() {
                return;
            }
            if let Ok(name) = target.utf8_text(source) {
                out.add(name, scope.clone(), target.start_byte(), declared);
            }
        }
        "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" => {
            let mut cursor = target.walk();
            for part in target.named_children(&mut cursor) {
                bind_target(part, None, source, scope, out);
            }
        }
        _ => {}
    }
}

fn target_is_module_level(node: Node) -> bool {
    let mut at = node.parent();
    while let Some(ancestor) = at {
        if matches!(ancestor.kind(), "function_definition" | "lambda") {
            return false;
        }
        at = ancestor.parent();
    }
    true
}

/// The class an annotation names: `Order` for `Order`, `"Order"`, `Order | None`,
/// `Optional[Order]` and `models.Order` (as `models::Order`). `None` for a container
/// (`list[Order]`), whose methods are the container's.
fn annotated_type(annotation: Node, source: &[u8]) -> Option<String> {
    match annotation.kind() {
        "type" => annotated_type(annotation.named_child(0)?, source),
        "identifier" | "attribute" => dotted_type(annotation, source),
        "string" => {
            let text = python_string_text(annotation, source)?;
            let text = text.split('|').next()?.trim();
            let is_path = !text.is_empty()
                && text
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '.');
            is_path.then(|| text.replace('.', "::"))
        }
        "binary_operator" => {
            let left = annotation.child_by_field_name("left")?;
            match left.kind() {
                "none" => annotated_type(annotation.child_by_field_name("right")?, source),
                _ => annotated_type(left, source),
            }
        }
        // `Optional[Order]` parses as a generic type in an annotation and as a subscript
        // anywhere else.
        "generic_type" | "subscript" => {
            let outer = dotted_type(annotation.named_child(0)?, source)?;
            if outer.rsplit("::").next() != Some("Optional") {
                return None;
            }
            let argument = annotation.named_child(1)?;
            match argument.kind() {
                "type_parameter" => annotated_type(argument.named_child(0)?, source),
                _ => annotated_type(argument, source),
            }
        }
        _ => None,
    }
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

/// The class a value is an instance of, when it is written as a construction: `Order(..)`,
/// `models.Order(..)`. Classes are capitalized by a convention close to universal; a
/// lowercase callee is a function returning who knows what.
fn constructed_type(value: Node, source: &[u8]) -> Option<String> {
    if value.kind() == "await" {
        return constructed_type(value.named_child(0)?, source);
    }
    if value.kind() != "call" {
        return None;
    }
    let name = dotted_type(value.child_by_field_name("function")?, source)?;
    let class = name.rsplit("::").next()?;
    starts_uppercase(class).then_some(name)
}

fn starts_uppercase(text: &str) -> bool {
    text.trim_start_matches('_')
        .chars()
        .next()
        .is_some_and(char::is_uppercase)
}

/// Records the type of each `self.<name>` this file's classes state: `self.money = money`
/// for a typed parameter, `self.client = Client()`, `self.x: T`, or a class-level `x: T`.
///
/// Keyed by attribute name across the file. A name two classes give different types is no
/// evidence, and maps to `None`.
fn collect_attribute_types(
    node: Node,
    source: &[u8],
    bindings: &Bindings,
    out: &mut HashMap<String, Option<String>>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "assignment" {
            if let Some(name) = child
                .child_by_field_name("left")
                .and_then(|left| own_attribute(left, source))
            {
                let right = child.child_by_field_name("right");
                let declared = child
                    .child_by_field_name("type")
                    .and_then(|t| annotated_type(t, source))
                    .or_else(|| constructed_type(right?, source))
                    .or_else(|| {
                        let value = right.filter(|r| r.kind() == "identifier")?;
                        bindings
                            .get(value.utf8_text(source).ok()?, value.start_byte())?
                            .map(str::to_string)
                    });
                match out.get(name) {
                    // `self.client = None` in one place doesn't contradict another.
                    Some(Some(_)) if declared.is_none() => {}
                    Some(Some(known)) if declared.as_ref() != Some(known) => {
                        out.insert(name.to_string(), None);
                    }
                    Some(_) => {}
                    None if declared.is_some() => {
                        out.insert(name.to_string(), declared);
                    }
                    None => {}
                }
            }
        }
        collect_attribute_types(child, source, bindings, out);
    }
}

/// `name` for a `self.name` target, or for a bare target directly in a class body.
fn own_attribute<'a>(target: Node, source: &'a [u8]) -> Option<&'a str> {
    match target.kind() {
        "attribute" => {
            let object = target.child_by_field_name("object")?;
            (object.utf8_text(source) == Ok("self"))
                .then(|| field_text(target, "attribute", source))?
        }
        "identifier" => {
            // assignment -> expression_statement -> block -> class_definition
            let block = target.parent()?.parent()?.parent()?;
            (block.parent()?.kind() == "class_definition").then(|| target.utf8_text(source).ok())?
        }
        _ => None,
    }
}

/// Methods of Python's built-in types and files.
const BUILTIN_METHODS: &[&str] = &[
    "add",
    "append",
    "capitalize",
    "clear",
    "close",
    "copy",
    "count",
    "decode",
    "difference",
    "discard",
    "encode",
    "endswith",
    "extend",
    "find",
    "format",
    "get",
    "group",
    "groups",
    "index",
    "insert",
    "intersection",
    "isdigit",
    "items",
    "join",
    "keys",
    "lower",
    "lstrip",
    "match",
    "partition",
    "pop",
    "popitem",
    "read",
    "readline",
    "readlines",
    "remove",
    "replace",
    "reverse",
    "rfind",
    "rpartition",
    "rsplit",
    "rstrip",
    "search",
    "seek",
    "setdefault",
    "sort",
    "split",
    "splitlines",
    "startswith",
    "strip",
    "sub",
    "title",
    "union",
    "update",
    "upper",
    "values",
    "write",
];

/// The name and target of a bare name: what this file imports it as or defines it as.
fn bare_ref(name: &str, file: &FileContext) -> (String, RefTarget) {
    let original = file.scope.original_name(name);
    match file.scope.bare(name) {
        RefTarget::Module(module) => (format!("::{original}"), RefTarget::Module(module)),
        target => (original.to_string(), target),
    }
}

/// The name and target of `object.name`, called or read.
fn attribute_ref(
    object: Node,
    name: &str,
    is_call: bool,
    source: &[u8],
    place: &Place,
    file: &FileContext,
) -> (String, RefTarget) {
    let untyped = || {
        let target = match is_call {
            false => RefTarget::Member,
            true if BUILTIN_METHODS.contains(&name) => RefTarget::Builtin,
            true => RefTarget::Opaque,
        };
        (name.to_string(), target)
    };
    match object.kind() {
        "identifier" => {
            let Ok(receiver) = object.utf8_text(source) else {
                return untyped();
            };
            if let (true, Some(class)) = (matches!(receiver, "self" | "cls"), place.class) {
                return (format!("{class}::{name}"), file.scope.own());
            }
            match file.bindings.get(receiver, object.start_byte()) {
                Some(Some(declared)) => {
                    typed_member_ref(declared, name, file).unwrap_or_else(untyped)
                }
                Some(None) => untyped(),
                None => match file.scope.qualified(receiver) {
                    // `Order.create()`, `json.dumps()`: the receiver, whatever it is, comes
                    // from that module, and `name` is a member of it. A plain `import json`
                    // names the module itself.
                    RefTarget::Module(module) => {
                        let original = file.scope.original_name(receiver);
                        if is_module_name(original, &module) {
                            (format!("::{name}"), RefTarget::Module(module))
                        } else {
                            (format!("{original}::{name}"), RefTarget::Module(module))
                        }
                    }
                    _ => untyped(),
                },
            }
        }
        "attribute" => {
            let own = object
                .child_by_field_name("object")
                .is_some_and(|o| o.utf8_text(source) == Ok("self"));
            let declared = field_text(object, "attribute", source)
                .filter(|_| own)
                .and_then(|attribute| file.attributes.get(attribute));
            if let Some(found) = declared.and_then(|d| typed_member_ref(d, name, file)) {
                return found;
            }
            // `package.module.name`, where `package` is an imported module.
            let head = leftmost_identifier(object, source).filter(|_| !own);
            let imported = head.filter(|h| {
                file.bindings.get(h, object.start_byte()).is_none()
                    && matches!(file.scope.qualified(h), RefTarget::Module(m) if is_module_name(h, &m))
            });
            match imported.and_then(|_| dotted_type(object, source)) {
                Some(path) => (format!("::{name}"), RefTarget::Module(path)),
                None => untyped(),
            }
        }
        // `Order().close()`, `super().close()`.
        "call" => constructed_type(object, source)
            .and_then(|declared| typed_member_ref(&declared, name, file))
            .unwrap_or_else(untyped),
        _ => untyped(),
    }
}

/// Whether `name` was bound by `import name` rather than imported *from* `module`: that
/// form records the module under its own path.
fn is_module_name(name: &str, module: &str) -> bool {
    module == name || module.split("::").next() == Some(name)
}

/// `name` as a member of the class `declared` (`Order`, `models::Order`), when this file
/// imports or defines that class.
fn typed_member_ref(declared: &str, name: &str, file: &FileContext) -> Option<(String, RefTarget)> {
    let (head, class) = match declared.split_once("::") {
        Some((head, rest)) => (head, rest.to_string()),
        None => (declared, file.scope.original_name(declared).to_string()),
    };
    match file.scope.qualified(head) {
        target @ RefTarget::Module(_) => Some((format!("{class}::{name}"), target)),
        _ => None,
    }
}

/// The leftmost identifier of an attribute chain: `a` for `a.util.helpers`.
fn leftmost_identifier<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if node.kind() == "attribute" {
        return node
            .child_by_field_name("object")
            .and_then(|object| leftmost_identifier(object, source));
    }
    node.utf8_text(source).ok()
}

/// Walks the whole file, recording every call, attribute read and name use as a `RefDecl`
/// from the symbol it stands in.
///
/// A function defined inside another is no symbol of its own (see `walk`): what it uses,
/// the function around it depends on. Outside every function a use runs on import, and
/// belongs to the module-level binding it initializes, or else to the module's own scope.
fn collect_refs(
    node: Node,
    source: &[u8],
    place: &Place,
    file: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_node(child, source, place, file, out);
    }
}

fn collect_node(
    node: Node,
    source: &[u8],
    place: &Place,
    file: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let mut record = |(to_name, to_target): (String, RefTarget), kind: EdgeKind| {
        out.push(RefDecl {
            // Read from `scope`, not `prefix`, which a class body extends.
            from_qualified_path: place.function.map_or_else(
                || join_path(file.scope.module(), MODULE_SCOPE),
                str::to_string,
            ),
            to_name,
            kind,
            to_target,
        })
    };
    match node.kind() {
        // Imports are read by `build_scope` and `module_imports`.
        "import_statement" | "import_from_statement" | "future_import_statement" => {}
        "decorated_definition" => {
            // What a decorator uses, the definition under it depends on.
            let definition = node.child_by_field_name("definition");
            let owner = definition
                .and_then(|d| field_text(d, "name", source))
                .map(|name| join_path(place.prefix, name));
            let decorated = Place {
                function: place.function.or(owner.as_deref()),
                ..*place
            };
            let mut cursor = node.walk();
            for part in node.children(&mut cursor) {
                let place = if part.kind() == "decorator" {
                    &decorated
                } else {
                    place
                };
                collect_node(part, source, place, file, out);
            }
        }
        "function_definition" => {
            let Some(name) = field_text(node, "name", source) else {
                return;
            };
            let qualified = join_path(place.prefix, name);
            let inner = Place {
                function: place.function.or(Some(&qualified)),
                ..*place
            };
            for field in ["parameters", "return_type", "body"] {
                if let Some(part) = node.child_by_field_name(field) {
                    collect_node(part, source, &inner, file, out);
                }
            }
        }
        "class_definition" => {
            let Some(name) = field_text(node, "name", source) else {
                return;
            };
            let qualified = join_path(place.prefix, name);
            let path = place
                .class
                .map_or_else(|| name.to_string(), |outer| format!("{outer}::{name}"));
            if let Some(bases) = node.child_by_field_name("superclasses") {
                let class = Place {
                    function: place.function.or(Some(&qualified)),
                    ..*place
                };
                let mut cursor = bases.walk();
                for base in bases.named_children(&mut cursor) {
                    if let Some(target) = base_class_ref(base, source, file) {
                        out.push(RefDecl {
                            from_qualified_path: qualified.clone(),
                            to_name: target.0,
                            kind: EdgeKind::Extends,
                            to_target: target.1,
                        });
                    } else {
                        collect_node(base, source, &class, file, out);
                    }
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                let inner = Place {
                    prefix: &qualified,
                    class: Some(&path),
                    function: place.function,
                };
                collect_refs(body, source, &inner, file, out);
            }
        }
        // At module level a binding's initializer is the only named thing its calls can
        // belong to. Inside a function the enclosing function is the better answer.
        "expression_statement" if place.function.is_none() => {
            let owner =
                module_level_binding(node, source).map(|(name, _)| join_path(place.prefix, name));
            let inner = Place {
                function: owner.as_deref(),
                ..*place
            };
            collect_refs(node, source, &inner, file, out);
        }
        "call" => {
            if let Some(callee) = node.child_by_field_name("function") {
                match callee.kind() {
                    "identifier" => {
                        if let Ok(name) = callee.utf8_text(source) {
                            if file.bindings.get(name, callee.start_byte()).is_none() {
                                let (to_name, to_target) = bare_ref(name, file);
                                if starts_uppercase(name)
                                    && matches!(to_target, RefTarget::Module(_))
                                {
                                    let class = to_name.trim_start_matches("::");
                                    record(
                                        (format!("{class}::__init__"), to_target.clone()),
                                        EdgeKind::Calls,
                                    );
                                }
                                record((to_name, to_target), EdgeKind::Calls);
                            }
                        }
                    }
                    "attribute" => {
                        if let (Some(object), Some(name)) = (
                            callee.child_by_field_name("object"),
                            field_text(callee, "attribute", source),
                        ) {
                            for found in super_refs(object, name, node, source, file) {
                                record(found, EdgeKind::Calls);
                            }
                            record(
                                attribute_ref(object, name, true, source, place, file),
                                EdgeKind::Calls,
                            );
                            collect_node(object, source, place, file, out);
                        }
                    }
                    // A curried call (`register(name)(handler)`) calls whatever the inner
                    // call returns, which has no name; the inner call has.
                    _ => collect_node(callee, source, place, file, out),
                }
            }
            if let Some(arguments) = node.child_by_field_name("arguments") {
                collect_node(arguments, source, place, file, out);
            }
        }
        "attribute" => {
            if let (Some(object), Some(name)) = (
                node.child_by_field_name("object"),
                field_text(node, "attribute", source),
            ) {
                record(
                    attribute_ref(object, name, false, source, place, file),
                    EdgeKind::References,
                );
                collect_node(object, source, place, file, out);
            }
        }
        // The name of a keyword argument is the callee's, not this file's.
        "keyword_argument" => {
            if let Some(value) = node.child_by_field_name("value") {
                collect_node(value, source, place, file, out);
            }
        }
        // A name used as a value: a callback, a type in an annotation, a class caught by an
        // `except`. Only one this file imports or defines, and no local hides, counts.
        "identifier" => {
            if let Ok(name) = node.utf8_text(source) {
                if !is_binding_position(node)
                    && file.scope.knows(name)
                    && file.bindings.get(name, node.start_byte()).is_none()
                {
                    record(bare_ref(name, file), EdgeKind::References);
                }
            }
        }
        _ => collect_refs(node, source, place, file, out),
    }
}

/// Whether an identifier names what is being bound rather than something being used.
fn is_binding_position(identifier: Node) -> bool {
    identifier.parent().is_some_and(|parent| {
        let field = match parent.kind() {
            "assignment" | "for_statement" | "for_in_clause" => "left",
            "default_parameter" | "typed_default_parameter" | "named_expression" => "name",
            "parameters" | "lambda_parameters" => return true,
            "typed_parameter" => return parent.named_child(0) == Some(identifier),
            _ => return false,
        };
        parent.child_by_field_name(field) == Some(identifier)
    })
}

/// The class a base in `class Order(Model)` names, when this file imports or defines it.
/// `Generic[T]` and `metaclass=...` aren't names, and are left to the ordinary walk.
fn base_class_ref(base: Node, source: &[u8], file: &FileContext) -> Option<(String, RefTarget)> {
    let declared = dotted_type(base, source)?;
    let (head, class) = match declared.split_once("::") {
        Some((head, rest)) => (head, rest.to_string()),
        None => (
            declared.as_str(),
            file.scope.original_name(&declared).to_string(),
        ),
    };
    match file.scope.qualified(head) {
        target @ RefTarget::Module(_) => Some((class, target)),
        _ => None,
    }
}

/// `super().name()`: the method as each base of the enclosing class has it.
fn super_refs(
    object: Node,
    name: &str,
    call: Node,
    source: &[u8],
    file: &FileContext,
) -> Vec<(String, RefTarget)> {
    let is_super = object.kind() == "call"
        && object
            .child_by_field_name("function")
            .is_some_and(|f| f.utf8_text(source) == Ok("super"));
    let mut at = call.parent().filter(|_| is_super);
    while let Some(ancestor) = at {
        if ancestor.kind() == "class_definition" {
            let Some(bases) = ancestor.child_by_field_name("superclasses") else {
                return Vec::new();
            };
            let mut cursor = bases.walk();
            return bases
                .named_children(&mut cursor)
                .filter_map(|base| base_class_ref(base, source, file))
                .map(|(class, target)| (format!("{class}::{name}"), target))
                .collect();
        }
        at = ancestor.parent();
    }
    Vec::new()
}

/// What a package offers under its own name: everything its `__init__.py` imports from
/// elsewhere, in the form the linker follows an import through (see `Reexports` in
/// `impact_core::linker`). Always spelled `a as b`, so it stays a signpost: importing the
/// package doesn't make its `__init__.py` a user of everything it passes on.
fn package_reexports(root: Node, source: &[u8], prefix: &str, importer: &str) -> Vec<RefDecl> {
    let from = join_path(prefix, MODULE_SCOPE);
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for statement in root.children(&mut cursor) {
        if statement.kind() != "import_from_statement" {
            continue;
        }
        let module_node = statement.child_by_field_name("module_name");
        let Some(module) = module_node.and_then(|m| python_module_path(m, source, importer)) else {
            continue;
        };
        let mut inner = statement.walk();
        for name in statement.named_children(&mut inner) {
            let spelled = match name.kind() {
                "wildcard_import" => Some("*".to_string()),
                "dotted_name" if Some(name) != module_node => {
                    name.utf8_text(source).ok().map(|n| format!("{n} as {n}"))
                }
                "aliased_import" => field_text(name, "name", source)
                    .zip(field_text(name, "alias", source))
                    .map(|(original, alias)| format!("{original} as {alias}")),
                _ => None,
            };
            if let Some(to_name) = spelled {
                out.push(RefDecl {
                    from_qualified_path: from.clone(),
                    to_name,
                    kind: EdgeKind::Imports,
                    to_target: RefTarget::Module(module.clone()),
                });
            }
        }
    }
    out
}

/// One `Imports` reference per top-level `import a.b` / `from a.b import x` in this module,
/// from this module's scope to `a.b`'s — importing a module runs its top level (see
/// `MODULE_SCOPE`). Only top-level statements: an import inside a function runs when the
/// function does, and one under `if TYPE_CHECKING:` never runs at all. A module outside
/// this project has no module scope here to point at, so the linker drops it.
fn module_imports(root: Node, source: &[u8], prefix: &str, importer: &str) -> Vec<RefDecl> {
    let from = join_path(prefix, MODULE_SCOPE);
    let mut modules = Vec::new();
    let mut cursor = root.walk();
    for statement in root.children(&mut cursor) {
        match statement.kind() {
            "import_from_statement" => {
                if let Some(module) = statement
                    .child_by_field_name("module_name")
                    .and_then(|m| python_module_path(m, source, importer))
                {
                    modules.push(module);
                }
            }
            "import_statement" => {
                let mut inner = statement.walk();
                for child in statement.children(&mut inner) {
                    let name = match child.kind() {
                        "dotted_name" => Some(child),
                        "aliased_import" => child.child_by_field_name("name"),
                        _ => None,
                    };
                    if let Some(module) = name.and_then(|n| python_module_path(n, source, importer))
                    {
                        modules.push(module);
                    }
                }
            }
            _ => {}
        }
    }
    modules
        .into_iter()
        .map(|module| RefDecl {
            from_qualified_path: from.clone(),
            to_name: MODULE_SCOPE.to_string(),
            kind: EdgeKind::Imports,
            to_target: RefTarget::Module(module),
        })
        .collect()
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

/// The first positional (non-keyword) argument, if it's a plain string literal — the
/// route path in every recognized decorator shape. Positional arguments always precede
/// keyword ones in Python call syntax, so the first named child that isn't a
/// `keyword_argument` is either the path or, if it's not a `string`, an expression this
/// adapter can't resolve structurally (never guessed at).
fn first_positional_string(arguments: Node, source: &[u8]) -> Option<String> {
    let mut cursor = arguments.walk();
    for child in arguments.named_children(&mut cursor) {
        if child.kind() == "keyword_argument" {
            continue;
        }
        return python_string_text(child, source);
    }
    None
}

/// Flask's `methods=[...]` keyword argument on `@app.route(...)`, if present: the first
/// string in the list. Flask accepts multiple methods per route; this adapter only
/// surfaces the first, matching every other adapter's "one clear case, not exhaustive
/// coverage" scope for a feature that's rare in practice (most routes list one method).
fn flask_methods_keyword(arguments: Node, source: &[u8]) -> Option<String> {
    let mut cursor = arguments.walk();
    let keyword = arguments.named_children(&mut cursor).find(|c| {
        c.kind() == "keyword_argument" && field_text(*c, "name", source) == Some("methods")
    })?;
    let value = keyword.child_by_field_name("value")?;
    if value.kind() != "list" {
        return None;
    }
    let first_string = find_child_of_kind(value, "string")?;
    python_string_text(first_string, source)
}

/// A FastAPI/Flask route decorator, if `decorator` is one: `@app.get(path)`-style verb
/// aliases (both frameworks), or Flask's `@app.route(path, methods=[...])`. Returns the
/// HTTP verb (uppercased) and path.
fn python_route_decorator(
    decorator: Node,
    source: &[u8],
    config: &DetectorConfig,
) -> Option<(String, String)> {
    let call = find_child_of_kind(decorator, "call")?;
    let function = call.child_by_field_name("function")?;
    if function.kind() != "attribute" {
        return None;
    }
    let method_name = field_text(function, "attribute", source)?;
    let arguments = call.child_by_field_name("arguments")?;
    let path = first_positional_string(arguments, source)?;

    if method_name == "route" {
        if !config.api_frameworks.iter().any(|f| f == "flask") {
            return None;
        }
        let verb = flask_methods_keyword(arguments, source).unwrap_or_else(|| "GET".to_string());
        return Some((verb, path));
    }

    let verb = method_name.to_uppercase();
    if !HTTP_VERBS.contains(&verb.as_str()) {
        return None;
    }
    if !config
        .api_frameworks
        .iter()
        .any(|f| f == "fastapi" || f == "flask")
    {
        return None;
    }
    Some((verb, path))
}

/// Walks the same declaration shapes as `walk`, looking for a route decorator directly
/// above a `def` (see the module doc). Doesn't descend into function bodies — a route
/// registration always decorates a top-level or class-body function, matching every
/// other adapter's contract-detection scope.
fn collect_contracts(
    node: Node,
    source: &[u8],
    prefix: &str,
    config: &DetectorConfig,
    out: &mut Vec<ContractRef>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "decorated_definition" => {
                if let Some(func_def) = find_child_of_kind(child, "function_definition") {
                    if let Some(name) = field_text(func_def, "name", source) {
                        let qualified = join_path(prefix, name);
                        let mut dec_cursor = child.walk();
                        for decorator in child
                            .children(&mut dec_cursor)
                            .filter(|c| c.kind() == "decorator")
                        {
                            if let Some((verb, path)) =
                                python_route_decorator(decorator, source, config)
                            {
                                out.push(ContractRef {
                                    contract_kind: ContractKind::ApiRoute,
                                    contract_id: format!("{verb} {path}"),
                                    symbol_name: qualified.clone(),
                                    role: ContractRole::Produces,
                                });
                            }
                        }
                    }
                }
            }
            "class_definition" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    collect_contracts(body, source, &new_prefix, config, out);
                }
            }
            _ => {}
        }
    }
}
