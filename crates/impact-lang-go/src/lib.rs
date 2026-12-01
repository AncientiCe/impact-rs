//! A Go `LanguageAdapter`. Mirrors every other adapter's structure and scope boundaries
//! (see `impact-lang-ts`'s module doc): functions, types, and methods
//! (`extract_symbols`), calls and imported type references (`extract_references`). Contract detection
//! (`extract_contract_refs`) covers net/http routes and literal SQL passed to
//! Exec/Query/QueryRow methods (including Context variants). Events are not detected.
//!
//! Structurally different from the others in one way, confirmed via a real parse-tree
//! dump before writing this: Go has no impl-block/class-body nesting at all. A method is
//! its own *top-level* declaration (`method_declaration`, distinct from
//! `function_declaration`) carrying a receiver — `func (t T) Method()` — so its qualified
//! path is built directly from the receiver's type name rather than by recursing into an
//! enclosing block the way `impact-lang-rust`'s `impl` handling or `impact-lang-ts`'s
//! `class_declaration` handling do.
//!
//! Detects tests: the standard-library `go test` convention is a `TestXxx` function in a
//! `_test.go` file — not a third-party framework choice, so (like Python's `test`-prefix
//! convention, and unlike TypeScript's fragmented Jest/Vitest/Mocha situation) it's cheap
//! and unambiguous enough to wire up.
//!
//! Also detects one API contract shape (gated on `impact.toml`'s `api_frameworks`
//! containing `"net/http"`, on by default): `net/http`'s Go 1.22+ enhanced routing,
//! `mux.HandleFunc("METHOD /path", handler)` — a method-prefixed pattern string, which
//! happens to already be exactly the `"{VERB} {path}"` shape `impact-lang-rust`'s axum
//! detector produces, so a Go and a Rust service registering the same route are
//! identity-matchable across a workspace with no extra normalization. Older,
//! method-less patterns (`mux.HandleFunc("/path", handler)`) aren't recognized — there's
//! no verb to report, and guessing one would be exactly the kind of silent wrong answer
//! this tool exists to avoid.

use std::collections::HashMap;
use std::path::Path;

use impact_core::{
    ContractKind, ContractRef, ContractRole, DetectorConfig, EdgeKind, FileAst, FileScope,
    LanguageAdapter, MethodShape, NodeKind, RefDecl, RefTarget, SymbolDecl,
};
use tree_sitter::Node;

const HTTP_VERBS: &[&str] = &[
    "GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "CONNECT", "TRACE",
];

pub struct GoAdapter {
    config: DetectorConfig,
}

impl GoAdapter {
    pub fn new(config: DetectorConfig) -> Self {
        Self { config }
    }

    fn language() -> tree_sitter::Language {
        tree_sitter_go::LANGUAGE.into()
    }
}

impl Default for GoAdapter {
    fn default() -> Self {
        Self::new(DetectorConfig::default())
    }
}

impl LanguageAdapter for GoAdapter {
    fn language_id(&self) -> &'static str {
        "go"
    }

    fn file_globs(&self) -> &[&str] {
        &["**/*.go"]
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
        let is_test_file = ast.path.ends_with("_test.go");
        let is_generated_file = is_generated_file(&ast.source);
        let mut out = Vec::new();
        walk(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &prefix,
            is_test_file,
            is_generated_file,
            &mut out,
        );
        out
    }

    fn extract_references(&self, ast: &FileAst) -> Vec<RefDecl> {
        let prefix = module_prefix(&ast.path);
        let source = ast.source.as_bytes();
        let scope = build_scope(ast.tree.root_node(), source, &prefix);
        let struct_fields = collect_struct_fields(ast.tree.root_node(), source);
        let ctx = FileContext {
            scope: &scope,
            types: collect_package_var_types(ast.tree.root_node(), source),
            constructed: HashMap::new(),
            struct_fields: &struct_fields,
        };
        let mut out = Vec::new();
        collect_refs(ast.tree.root_node(), source, &prefix, None, &ctx, &mut out);
        out
    }

    fn extract_contract_refs(&self, ast: &FileAst) -> Vec<ContractRef> {
        let mut out = Vec::new();
        collect_contracts(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &module_prefix(&ast.path),
            None,
            &self.config,
            &mut out,
        );
        out
    }
}

/// Derives a module path from a file path relative to the project root, e.g.
/// `payment/service.go` -> `payment::service`. Notably more approximate for Go than for
/// the other adapters: real Go packages are per-*directory* (every `.go` file in one
/// directory shares a package and can call each other unqualified), not per-file — this
/// still produces correct blast-radius results for same-package calls, since a bare
/// unqualified call site resolves through the linker's short-name fallback tier exactly
/// like an unqualified call in any other language, but the qualified path shown is
/// file-based rather than the Go-idiomatic package-based name.
fn module_prefix(rel_path: &str) -> String {
    let path = rel_path.replace('\\', "/");
    let path = path.strip_suffix(".go").unwrap_or(&path);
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

fn push(
    out: &mut Vec<SymbolDecl>,
    kind: NodeKind,
    qualified_path: String,
    node: Node,
    is_test: bool,
    is_generated: bool,
) {
    out.push(SymbolDecl {
        kind,
        qualified_path,
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_test,
        is_generated,
        is_default_export: false,
        is_abstract: false,
        method: None,
    });
}

/// Whether this file carries Go's own standard "this file was generated by a tool, don't
/// hand-edit it" marker (https://go.dev/s/generatedcode — `mockgen`, `protoc-gen-go`,
/// `stringer`, `wire`, and the rest of the ecosystem all emit exactly this line): a
/// comment matching `^// Code generated .* DO NOT EDIT\.$` on its own line, anywhere in
/// the file. Structural, not a guess — this is the one signal the Go toolchain itself
/// (`cmd/go`, `goimports`, ...) already treats as authoritative for "generated file".
fn is_generated_file(source: &str) -> bool {
    source.lines().any(|line| {
        let line = line.trim_end_matches('\r');
        line.starts_with("// Code generated ") && line.ends_with(" DO NOT EDIT.")
    })
}

/// The rightmost identifier-like leaf: `foo` for `foo()`, `T` for a `(t T)` or `(t *T)`
/// receiver. Same structural, non-type-aware approach as every other adapter's
/// `last_identifier_text`.
fn last_identifier_text<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if matches!(
        node.kind(),
        "identifier" | "field_identifier" | "type_identifier"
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

/// A `TestXxx` function in a `_test.go` file, per the `go test` standard-library
/// convention — not a third-party framework attribute the way Kotlin/Swift testing is.
fn is_go_test(name: &str, is_test_file: bool) -> bool {
    is_test_file && name.starts_with("Test")
}

/// The type name a `type_declaration` declares — its first `type_spec` child's own first
/// `type_identifier` child. Go allows multiple comma-separated specs per declaration;
/// this only extracts the first, matching every other adapter's "one clear case, not
/// exhaustive grammar coverage" scope.
fn type_declaration_name<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    let mut cursor = node.walk();
    let type_spec = node
        .children(&mut cursor)
        .find(|c| c.kind() == "type_spec")?;
    let mut spec_cursor = type_spec.walk();
    let name_node = type_spec
        .children(&mut spec_cursor)
        .find(|c| c.kind() == "type_identifier")?;
    name_node.utf8_text(source).ok()
}

/// Walks top-level declarations, extracting one `SymbolDecl` per function, type, and
/// method. Doesn't descend into function bodies — nested declarations are out of scope,
/// matching every other adapter's `walk`. Unlike the others, there's no class-body
/// recursion case: Go methods are top-level declarations in their own right (see the
/// module doc), so `method_declaration` is handled directly, not via nesting.
fn walk(
    node: Node,
    source: &[u8],
    prefix: &str,
    is_test_file: bool,
    is_generated_file: bool,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(
                        out,
                        NodeKind::Function,
                        join_path(prefix, name),
                        child,
                        is_go_test(name, is_test_file),
                        is_generated_file,
                    );
                }
            }
            "method_declaration" => {
                if let (Some(receiver), Some(name)) = (
                    child.child_by_field_name("receiver"),
                    field_text(child, "name", source),
                ) {
                    if let Some(receiver_type) = last_identifier_text(receiver, source) {
                        let qualified = join_path(&join_path(prefix, receiver_type), name);
                        push(
                            out,
                            NodeKind::Function,
                            qualified,
                            child,
                            false,
                            is_generated_file,
                        );
                        if let Some(symbol) = out.last_mut() {
                            symbol.method = Some(MethodShape {
                                owner: join_path(&package_module(prefix), receiver_type),
                                signature: signature(child, source),
                            });
                        }
                    }
                }
            }
            "type_declaration" => {
                if let Some(name) = type_declaration_name(child, source) {
                    push(
                        out,
                        NodeKind::Type,
                        join_path(prefix, name),
                        child,
                        false,
                        is_generated_file,
                    );
                }
                for spec in interface_method_specs(child, source) {
                    push(
                        out,
                        NodeKind::Function,
                        join_path(&join_path(prefix, spec.interface), spec.method),
                        spec.node,
                        false,
                        is_generated_file,
                    );
                    if let Some(symbol) = out.last_mut() {
                        symbol.is_abstract = true;
                        symbol.method = Some(MethodShape {
                            owner: join_path(&package_module(prefix), spec.interface),
                            // An embedding interface's method set continues elsewhere, so
                            // no type can be matched against these specs alone.
                            signature: if spec.embeds {
                                None
                            } else {
                                signature(spec.node, source)
                            },
                        });
                    }
                }
            }
            "var_declaration" | "const_declaration" => {
                for (name, spec) in package_level_bindings(child, source) {
                    push(
                        out,
                        NodeKind::Field,
                        join_path(prefix, name),
                        spec,
                        false,
                        is_generated_file,
                    );
                }
            }
            _ => {}
        }
    }
}

/// One method an interface declared here names: see `interface_method_specs`.
struct InterfaceMethodSpec<'a> {
    interface: &'a str,
    method: &'a str,
    node: Node<'a>,
    /// Whether the interface also embeds another (`type_elem`, e.g. `io.Reader` inside
    /// `ReadCloser`), whose methods are declared — and indexed — where that one is.
    embeds: bool,
}

/// Every method an interface declared here names — each `method_elem` in each `type_spec`
/// whose type is an `interface_type`, which covers a grouped `type ( ... )` declaration
/// too. An interface's method spec is where a signature change starts: it breaks every
/// implementation and every caller at once, so it needs a symbol of its own to be queried
/// at all. Before this, only the interface's type was indexed, so a report on the file
/// declaring it came back empty.
fn interface_method_specs<'a>(
    declaration: Node<'a>,
    source: &'a [u8],
) -> Vec<InterfaceMethodSpec<'a>> {
    let mut out = Vec::new();
    let mut cursor = declaration.walk();
    for spec in declaration.children(&mut cursor) {
        if spec.kind() != "type_spec" {
            continue;
        }
        let Some(interface) = field_text(spec, "name", source) else {
            continue;
        };
        let Some(body) = spec
            .child_by_field_name("type")
            .filter(|t| t.kind() == "interface_type")
        else {
            continue;
        };
        let mut body_cursor = body.walk();
        let elements: Vec<Node> = body.children(&mut body_cursor).collect();
        let embeds = elements.iter().any(|e| e.kind() == "type_elem");
        for element in elements {
            if element.kind() != "method_elem" {
                continue;
            }
            if let Some(method) = field_text(element, "name", source) {
                out.push(InterfaceMethodSpec {
                    interface,
                    method,
                    node: element,
                    embeds,
                });
            }
        }
    }
    out
}

/// A method's parameter and result types — `(string,string)(error)` for
/// `Save(id, value string) error` — the way two methods agree exactly when Go would call
/// their signatures identical: parameter names dropped, each name of a shared type
/// counted, and package qualifiers stripped (`context.Context` is `Context`), since the
/// same type is written with a qualifier in one package and without it in its own.
/// Stripping can equate two different packages' same-named types; comparing every method
/// of an interface, not just one, is what keeps that from linking unrelated types.
fn signature(method: Node, source: &[u8]) -> Option<String> {
    let parameters = type_list(method.child_by_field_name("parameters")?, source)?;
    let results = match method.child_by_field_name("result") {
        None => String::new(),
        Some(result) if result.kind() == "parameter_list" => type_list(result, source)?,
        Some(result) => normalize_type(result.utf8_text(source).ok()?),
    };
    Some(format!("({parameters})({results})"))
}

fn type_list(list: Node, source: &[u8]) -> Option<String> {
    let mut types = Vec::new();
    let mut cursor = list.walk();
    for parameter in list.named_children(&mut cursor) {
        let variadic = match parameter.kind() {
            "parameter_declaration" => "",
            "variadic_parameter_declaration" => "...",
            _ => continue,
        };
        let text = normalize_type(
            parameter
                .child_by_field_name("type")?
                .utf8_text(source)
                .ok()?,
        );
        let mut names = parameter.walk();
        let count = parameter
            .children_by_field_name("name", &mut names)
            .count()
            .max(1);
        for _ in 0..count {
            types.push(format!("{variadic}{text}"));
        }
    }
    Some(types.join(","))
}

/// A type's source text without whitespace or package qualifiers: `map[string] *store.Order`
/// becomes `map[string]*Order`.
fn normalize_type(text: &str) -> String {
    let mut out = String::new();
    let mut identifier = String::new();
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        if c.is_alphanumeric() || c == '_' {
            identifier.push(c);
            continue;
        }
        if c == '.' && !identifier.is_empty() {
            identifier.clear();
            continue;
        }
        out.push_str(&identifier);
        identifier.clear();
        out.push(c);
    }
    out.push_str(&identifier);
    out
}

/// Package-level `var`/`const` declarations whose initializer *calls* something. That
/// call runs at package initialization, which makes the binding a call site with a name —
/// the only name there is to attribute it to, since no function encloses it. Without
/// this, `var db = mustConnect()` disappeared from `mustConnect`'s blast radius.
///
/// A binding that calls nothing (`var limit = 10`) isn't a call site and isn't indexed.
fn package_level_bindings<'a>(declaration: Node<'a>, source: &'a [u8]) -> Vec<(&'a str, Node<'a>)> {
    let mut out = Vec::new();
    let mut cursor = declaration.walk();
    for spec in declaration.children(&mut cursor) {
        if !matches!(spec.kind(), "var_spec" | "const_spec") {
            continue;
        }
        let Some(value) = spec.child_by_field_name("value") else {
            continue;
        };
        if !contains_call(value) {
            continue;
        }
        if let Some(name) = field_text(spec, "name", source) {
            out.push((name, spec));
        }
    }
    out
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

/// Walks the same top-level shapes as `walk`, but descends into function/method bodies
/// (which `walk` deliberately doesn't) to find `call_expression`s, recording each as a
/// `RefDecl` from the enclosing function. `current_fn` is `None` outside any function
/// body, matching every other adapter's `collect_refs`.
/// This file's imports and declarations, plus the declared type of every named value in
/// scope. Go states types everywhere they matter — method receivers, parameters, `var`
/// declarations — so a method call's receiver almost always has a type to look up, with
/// no inference involved.
///
/// `types` holds the package-level `var`s at file level, and those plus one function's own
/// receiver, parameters and local `var`s inside that function (see `for_function`). One
/// map for the whole file let a parameter of one function decide what a same-named local
/// of another one was: `report(w io.Writer)` sent `main`'s `w.Run()` to package `io`,
/// which the linker then dropped as outside the project.
///
/// `constructed` covers the values Go doesn't state a type for: a local bound to a
/// function's result (`w := worker.New(...)`), mapped to where that function lives. See
/// `constructed_receiver_target`.
///
/// `struct_fields` extends the same idea one level in: idiomatic Go dependency injection
/// calls through a struct field (`uc.ChangesRepository.AddOperation(...)`) rather than the
/// receiver directly, so resolving that call needs the field's own declared type, not just
/// the receiver's. Scoped to this file only — a struct declared in a sibling file of the
/// same package won't be found (see `collect_struct_fields`).
struct FileContext<'a> {
    scope: &'a FileScope,
    types: HashMap<String, String>,
    constructed: HashMap<String, RefTarget>,
    struct_fields: &'a HashMap<String, HashMap<String, String>>,
}

impl<'a> FileContext<'a> {
    /// The context inside one function or method: this file-level context's names plus the
    /// function's own receiver, parameters and locals, which shadow them.
    fn for_function(&self, function: Node, source: &[u8]) -> FileContext<'a> {
        let mut types = self.types.clone();
        collect_declared_types_inner(function, source, &mut types);
        let mut ctx = FileContext {
            scope: self.scope,
            types,
            constructed: self.constructed.clone(),
            struct_fields: self.struct_fields,
        };
        let mut constructed = HashMap::new();
        collect_constructed(function, source, &ctx, &mut constructed);
        ctx.constructed.extend(constructed);
        ctx
    }
}

/// The directory a file's package lives in — its module path minus the filename. Go
/// scopes by package, i.e. by directory, so a name with no import behind it is most
/// likely a sibling file in that same directory rather than something unresolvable.
fn package_module(prefix: &str) -> String {
    let mut segments: Vec<&str> = prefix.split("::").filter(|s| !s.is_empty()).collect();
    segments.pop();
    segments.join("::")
}

fn build_scope(root: Node, source: &[u8], prefix: &str) -> FileScope {
    let package = package_module(prefix);
    let mut scope = FileScope::new(prefix, RefTarget::Module(package));
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "import_declaration" => collect_imports(child, source, &mut scope),
            "function_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    scope.declare_local(name);
                }
            }
            "type_declaration" => {
                let mut inner = child.walk();
                for spec in child.children(&mut inner) {
                    if spec.kind() == "type_spec" {
                        if let Some(name) = field_text(spec, "name", source) {
                            scope.declare_local(name);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    scope
}

/// Binds each import's package name — its alias, or the last segment of its path — to
/// that last segment, which is the directory the package's files live in and therefore
/// the module its symbols are indexed under.
fn collect_imports(declaration: Node, source: &[u8], scope: &mut FileScope) {
    collect_import_specs(declaration, source, scope);
}

fn collect_import_specs(node: Node, source: &[u8], scope: &mut FileScope) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "import_spec" {
            let Some(path) = child
                .child_by_field_name("path")
                .and_then(|p| string_literal_text(p, source))
            else {
                continue;
            };
            let Some(directory) = path.rsplit('/').next().filter(|s| !s.is_empty()) else {
                continue;
            };
            let alias = field_text(child, "name", source).unwrap_or(directory);
            scope.add_import(alias, directory);
            continue;
        }
        collect_import_specs(child, source, scope);
    }
}

/// Maps every named value in this file to its declared type: method receivers, function
/// parameters, and `var` declarations. Keyed by name across the file — two functions
/// disagreeing on what `s` is costs a confidence tier, not a missed caller.
/// The declared types of the file's package-level `var`s — the only named values every
/// function in the file can see. A function's own names come from `for_function`.
fn collect_package_var_types(root: Node, source: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() == "var_declaration" {
            collect_declared_types_inner(child, source, &mut out);
        }
    }
    out
}

/// Go's predeclared functions. Called bare like a package-local function, but nothing
/// they return has methods declared in this package.
const BUILTINS: &[&str] = &[
    "append", "cap", "clear", "close", "complex", "copy", "delete", "imag", "len", "make", "max",
    "min", "new", "panic", "print", "println", "real", "recover",
];

/// Every local in `node` bound to a function call's result without a stated type —
/// `w := worker.New(...)`, `w, err := worker.New(...)`, `var w = worker.New(...)` — mapped
/// to where the called function lives (see `constructor_target`).
fn collect_constructed(
    node: Node,
    source: &[u8],
    ctx: &FileContext,
    out: &mut HashMap<String, RefTarget>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        let bindings = match child.kind() {
            "short_var_declaration" => child
                .child_by_field_name("left")
                .map(named_children)
                .zip(child.child_by_field_name("right").map(named_children)),
            "var_spec" if child.child_by_field_name("type").is_none() => {
                let mut names_cursor = child.walk();
                let names: Vec<Node> = child
                    .children_by_field_name("name", &mut names_cursor)
                    .collect();
                child
                    .child_by_field_name("value")
                    .map(|value| (names, named_children(value)))
            }
            _ => None,
        };
        if let Some((names, values)) = bindings {
            // One call can fill several names (`w, err := New()`); its first result is
            // the value. Otherwise names and values pair up one to one.
            let pairs: Vec<(Node, Node)> = match values.as_slice() {
                [only] if names.len() > 1 => {
                    names.first().map(|n| (*n, *only)).into_iter().collect()
                }
                _ => names.iter().copied().zip(values.iter().copied()).collect(),
            };
            for (name, value) in pairs {
                if name.kind() != "identifier" || value.kind() != "call_expression" {
                    continue;
                }
                let target = value
                    .child_by_field_name("function")
                    .and_then(|callee| constructor_target(callee, source, ctx));
                if let (Ok(name), Some(target)) = (name.utf8_text(source), target) {
                    out.insert(name.to_string(), target);
                }
            }
        }
        collect_constructed(child, source, ctx, out);
    }
}

fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

/// Where a function called for its result lives, when the callee is a function rather
/// than a method: a bare name is this package's (or an import's), `pkg.New` is the
/// imported package's. A builder method chained on one (`pkg.New(..).WithMetrics(..)`)
/// is followed back to that constructor, since a builder returns its own receiver. A
/// method call on anything else (`x.Get()`) is `None` — its result says nothing about the
/// package it is declared in.
///
/// That package is where Go puts a constructor's type and so its methods. It is evidence
/// of the same strength as a declared type, which also only resolves to its package (see
/// `resolve_declared_type`).
fn constructor_target(callee: Node, source: &[u8], ctx: &FileContext) -> Option<RefTarget> {
    if let Some(chained) = callee
        .child_by_field_name("operand")
        .filter(|operand| operand.kind() == "call_expression")
    {
        return constructor_target(chained.child_by_field_name("function")?, source, ctx);
    }
    let target = match callee.kind() {
        "identifier" => {
            let name = callee.utf8_text(source).ok()?;
            if BUILTINS.contains(&name)
                || ctx.types.contains_key(name)
                || ctx.constructed.contains_key(name)
            {
                return None;
            }
            ctx.scope.bare(name)
        }
        "selector_expression" => {
            let operand = callee.child_by_field_name("operand")?;
            if operand.kind() != "identifier" {
                return None;
            }
            let name = operand.utf8_text(source).ok()?;
            if ctx.types.contains_key(name) || ctx.constructed.contains_key(name) {
                return None;
            }
            ctx.scope.qualified(name)
        }
        _ => return None,
    };
    matches!(target, RefTarget::Module(_)).then_some(target)
}

/// Where a method call's receiver came from, when it is a constructor's result rather
/// than a value with a stated type: a local bound to one (`w := worker.New(..)`, then
/// `w.Run()`) or the call itself (`New(..).Run()`). The method is then looked for in the
/// constructor's package.
///
/// This is a reference added beside the name-only one `call_target` already makes, not a
/// replacement: a constructor can return a type from another package, and then this one
/// finds nothing in its own and the name-only reference still stands. The blast-radius
/// engine keeps a caller's strongest edge.
fn constructed_receiver_target(
    callee: Node,
    source: &[u8],
    ctx: &FileContext,
) -> Option<RefTarget> {
    if callee.kind() != "selector_expression" {
        return None;
    }
    let operand = callee.child_by_field_name("operand")?;
    match operand.kind() {
        "identifier" => {
            let name = operand.utf8_text(source).ok()?;
            if ctx.types.contains_key(name) {
                return None;
            }
            ctx.constructed.get(name).cloned()
        }
        "call_expression" => {
            constructor_target(operand.child_by_field_name("function")?, source, ctx)
        }
        _ => None,
    }
}

fn collect_declared_types_inner(node: Node, source: &[u8], out: &mut HashMap<String, String>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if matches!(child.kind(), "parameter_declaration" | "var_spec") {
            if let (Some(name), Some(type_node)) = (
                field_text(child, "name", source),
                child.child_by_field_name("type"),
            ) {
                if let Ok(text) = type_node.utf8_text(source) {
                    out.insert(
                        name.to_string(),
                        text.trim_start_matches(['*', '&']).to_string(),
                    );
                }
            }
        }
        collect_declared_types_inner(child, source, out);
    }
}

/// Maps every struct type declared in this file to its field names' declared types
/// (stripped of a leading `*`, matching `collect_declared_types`) — the piece idiomatic Go
/// dependency injection needs: a use-case struct's field is typed as an interface
/// (`ChangesRepository changes.Repository`), and a call through it
/// (`uc.ChangesRepository.AddOperation(...)`) can only resolve once that field's own
/// declared type is known, not just `uc`'s.
///
/// Grammar confirmed via a real parse-tree dump before writing this: a `type_declaration`
/// whose `type_spec` has a `struct_type` body holds an unnamed (positional, no field label
/// in the grammar) `field_declaration_list` child, itself holding `field_declaration`
/// nodes with named `name`/`type` fields — `type` covers `type_identifier` (a local type),
/// `qualified_type` (`pkg.Type`), and `pointer_type` alike, since `.utf8_text()` returns
/// each one's own literal source text regardless of node kind.
fn collect_struct_fields(root: Node, source: &[u8]) -> HashMap<String, HashMap<String, String>> {
    let mut out = HashMap::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() != "type_declaration" {
            continue;
        }
        let mut spec_cursor = child.walk();
        for spec in child.children(&mut spec_cursor) {
            if spec.kind() != "type_spec" {
                continue;
            }
            let Some(type_name) = field_text(spec, "name", source) else {
                continue;
            };
            let Some(struct_type) = spec
                .child_by_field_name("type")
                .filter(|t| t.kind() == "struct_type")
            else {
                continue;
            };
            let mut struct_cursor = struct_type.walk();
            let Some(field_list) = struct_type
                .children(&mut struct_cursor)
                .find(|c| c.kind() == "field_declaration_list")
            else {
                continue;
            };
            let mut fields = HashMap::new();
            let mut field_cursor = field_list.walk();
            for field_decl in field_list.children(&mut field_cursor) {
                if field_decl.kind() != "field_declaration" {
                    continue;
                }
                if let (Some(field_name), Some(field_type)) = (
                    field_text(field_decl, "name", source),
                    field_decl.child_by_field_name("type"),
                ) {
                    if let Ok(text) = field_type.utf8_text(source) {
                        fields.insert(
                            field_name.to_string(),
                            text.trim_start_matches(['*', '&']).to_string(),
                        );
                    }
                }
            }
            out.insert(type_name.to_string(), fields);
        }
    }
    out
}

/// Where a call's callee points. A bare name is this package unless an import shadows it;
/// a selector (`pkg.Func()`, `p.Method()`, or a field-selector chain like
/// `uc.Field.Method()`) resolves through whichever the operand is — an imported package, a
/// value whose declared type this file states, or (recursively) a field of one.
fn call_target(callee: Node, source: &[u8], ctx: &FileContext) -> RefTarget {
    match callee.kind() {
        "identifier" => callee
            .utf8_text(source)
            .map(|name| ctx.scope.bare(name))
            .unwrap_or(RefTarget::Opaque),
        "selector_expression" => match callee.child_by_field_name("operand") {
            Some(operand) => selector_operand_target(operand, source, ctx),
            None => RefTarget::Opaque,
        },
        _ => RefTarget::Opaque,
    }
}

/// Resolves a selector's operand *node* — not its flat source text, which is what made a
/// field-selector chain invisible before this: for a nested selector
/// (`uc.ChangesRepository` inside `uc.ChangesRepository.AddOperation()`),
/// `.utf8_text()` on the whole operand would hand `operand_target` the literal string
/// `"uc.ChangesRepository"`, which isn't a name in scope at all (not an import, not a
/// declared type) — structurally wrong, since `operand_target`/`ctx.scope.qualified`
/// expect a single name, not a dotted expression. Confirmed via a real dogfooding session:
/// this is Go's dominant dependency-injection idiom (a struct field typed as an interface,
/// called through one level of field access), and it accounted for real call sites this
/// adapter was silently missing.
///
/// A plain identifier operand resolves exactly as before (`operand_target`); a selector
/// operand resolves via `expr_declared_type`, which walks as many field hops as this file's
/// own struct declarations can answer — one hop covers the confirmed real-world case, and
/// the recursion costs nothing extra to also cover more.
fn selector_operand_target(operand: Node, source: &[u8], ctx: &FileContext) -> RefTarget {
    match operand.kind() {
        "identifier" => operand
            .utf8_text(source)
            .map(|name| operand_target(name, ctx))
            .unwrap_or(RefTarget::Opaque),
        "selector_expression" => match expr_declared_type(operand, source, ctx) {
            Some(declared) => resolve_declared_type(&declared, ctx),
            None => RefTarget::Opaque,
        },
        _ => RefTarget::Opaque,
    }
}

/// A selector's operand is either an imported package name or a value. A value's declared
/// type is what says where its methods live — and a qualified type (`svc.Service`) says
/// which package, via that package's own import.
fn operand_target(operand: &str, ctx: &FileContext) -> RefTarget {
    let Some(declared) = ctx.types.get(operand) else {
        return ctx.scope.qualified(operand);
    };
    resolve_declared_type(declared, ctx)
}

/// Resolves an already-known declared type name (a var/param/receiver type, or a struct
/// field's type — stripped of a leading `*` in both cases) to the module its methods live
/// in: a package-qualified type (`svc.Service`) resolves through that package's own
/// import; a bare type name resolves as a local declaration. Shared by `operand_target` and
/// `selector_operand_target` so the "what does this type name mean" question is answered
/// once.
fn resolve_declared_type(declared: &str, ctx: &FileContext) -> RefTarget {
    match declared.split_once('.') {
        Some((package, _)) => ctx.scope.qualified(package),
        None => ctx.scope.qualified(declared),
    }
}

/// The declared type itself, for a method call whose receiver's type this file states
/// (`s.Fetch()` with `s store.Store`, or `uc.Repo.Fetch()` through a field): the package
/// `call_target` resolves to, plus the type's own name to qualify the method with
/// (`Store::Fetch`). `call_target`'s package-scoped reference finds the methods
/// implementing the call, but a package is too wide to name the interface — its method
/// spec is set aside there whenever an implementation shares the package (see
/// `SymbolDecl::is_abstract`). This one names the type, so it reaches the spec when the
/// type is an interface, and resolves to nothing new when it's a struct whose method the
/// package-scoped reference already found.
///
/// A bare type name is this package's, the same assumption `build_scope` makes for any
/// unimported name — the interface is usually declared in a sibling file.
fn declared_type_target(
    callee: Node,
    source: &[u8],
    ctx: &FileContext,
) -> Option<(RefTarget, String)> {
    if callee.kind() != "selector_expression" {
        return None;
    }
    let declared = expr_declared_type(callee.child_by_field_name("operand")?, source, ctx)?;
    match declared.split_once('.') {
        Some((package, type_name)) => match ctx.scope.qualified(package) {
            RefTarget::Module(module) => Some((RefTarget::Module(module), type_name.to_string())),
            _ => None,
        },
        None => Some((
            RefTarget::Module(package_module(ctx.scope.module())),
            declared,
        )),
    }
}

/// The declared type of an expression node this adapter can type-resolve at all: an
/// identifier's own declared var/param/receiver type (`ctx.types`), or, recursively, a
/// field-selector chain's final field type — each hop looks up the previous hop's declared
/// type's struct fields (`ctx.struct_fields`, itself scoped to this file's own
/// declarations). `None` for anything else (a call result, an index expression, a struct
/// declared outside this file, ...) — those call sites stay unresolved rather than guessed
/// at, the same tradeoff every other "no evidence, no `Exact`" case in this adapter makes.
fn expr_declared_type(expr: Node, source: &[u8], ctx: &FileContext) -> Option<String> {
    match expr.kind() {
        "identifier" => {
            let name = expr.utf8_text(source).ok()?;
            ctx.types.get(name).cloned()
        }
        "selector_expression" => {
            let receiver = expr.child_by_field_name("operand")?;
            let field = expr.child_by_field_name("field")?.utf8_text(source).ok()?;
            let receiver_type = expr_declared_type(receiver, source, ctx)?;
            let struct_name = receiver_type.rsplit('.').next().unwrap_or(&receiver_type);
            ctx.struct_fields.get(struct_name)?.get(field).cloned()
        }
        _ => None,
    }
}

fn collect_refs(
    node: Node,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_declaration" => {
                if let Some(name) = field_text(child, "name", source) {
                    let qualified = join_path(prefix, name);
                    let fn_ctx = ctx.for_function(child, source);
                    emit_signature_type_refs(child, source, &qualified, &fn_ctx, out);
                    if let Some(body) = child.child_by_field_name("body") {
                        collect_refs(body, source, prefix, Some(&qualified), &fn_ctx, out);
                    }
                }
            }
            "method_declaration" => {
                if let (Some(receiver), Some(name)) = (
                    child.child_by_field_name("receiver"),
                    field_text(child, "name", source),
                ) {
                    if let Some(receiver_type) = last_identifier_text(receiver, source) {
                        let qualified = join_path(&join_path(prefix, receiver_type), name);
                        let fn_ctx = ctx.for_function(child, source);
                        emit_signature_type_refs(child, source, &qualified, &fn_ctx, out);
                        if let Some(body) = child.child_by_field_name("body") {
                            collect_refs(body, source, prefix, Some(&qualified), &fn_ctx, out);
                        }
                    }
                }
            }
            // A top-level type's own definition — struct fields, interface method
            // signatures, an alias's target — names other types on the type's behalf.
            "type_declaration" if current_fn.is_none() => {
                let mut cursor = child.walk();
                for spec in child.children(&mut cursor) {
                    if !matches!(spec.kind(), "type_spec" | "type_alias") {
                        continue;
                    }
                    if let (Some(name), Some(definition)) = (
                        field_text(spec, "name", source),
                        spec.child_by_field_name("type"),
                    ) {
                        emit_type_refs(definition, source, &join_path(prefix, name), ctx, out);
                    }
                }
            }
            // Inside a body: a composite literal, a `var` type, a conversion target.
            "qualified_type" => {
                if let Some(from) = current_fn {
                    emit_type_refs(child, source, from, ctx, out);
                }
            }
            "call_expression" => {
                if let (Some(from), Some(func)) =
                    (current_fn, child.child_by_field_name("function"))
                {
                    if let Some(name) = last_identifier_text(func, source) {
                        out.push(RefDecl {
                            from_qualified_path: from.to_string(),
                            to_name: name.to_string(),
                            kind: EdgeKind::Calls,
                            to_target: call_target(func, source, ctx),
                        });
                        if let Some((to_target, type_name)) =
                            declared_type_target(func, source, ctx)
                        {
                            out.push(RefDecl {
                                from_qualified_path: from.to_string(),
                                to_name: join_path(&type_name, name),
                                kind: EdgeKind::Calls,
                                to_target,
                            });
                        }
                        if let Some(to_target) = constructed_receiver_target(func, source, ctx) {
                            out.push(RefDecl {
                                from_qualified_path: from.to_string(),
                                to_name: name.to_string(),
                                kind: EdgeKind::Calls,
                                to_target,
                            });
                        }
                    }
                }
                // A chained call hides a whole call in its callee rather than its
                // arguments: `New().Charge()` calls `New` too.
                if let Some(callee) = child.child_by_field_name("function") {
                    collect_refs(callee, source, prefix, current_fn, ctx, out);
                }
                if let Some(args) = child.child_by_field_name("arguments") {
                    collect_refs(args, source, prefix, current_fn, ctx, out);
                }
            }
            // At package level (`current_fn` is `None`) a binding's initializer is the
            // only named thing its calls can belong to.
            "var_declaration" | "const_declaration" if current_fn.is_none() => {
                for (name, spec) in package_level_bindings(child, source) {
                    let qualified = join_path(prefix, name);
                    collect_refs(spec, source, prefix, Some(&qualified), ctx, out);
                }
            }
            _ => {
                collect_refs(child, source, prefix, current_fn, ctx, out);
            }
        }
    }
}

/// The types a function or method signature names — its parameters and results — as
/// `References` from that function: one that only takes an imported struct still depends
/// on it.
fn emit_signature_type_refs(
    declaration: Node,
    source: &[u8],
    from: &str,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    for field in ["parameters", "result"] {
        if let Some(node) = declaration.child_by_field_name(field) {
            emit_type_refs(node, source, from, ctx, out);
        }
    }
}

/// Records every imported type a type expression names (`source.Service`, also inside
/// `*`, `[]`, `map[...]` or a generic's arguments) as a `References` edge from `from`.
/// Renaming or moving a type breaks these the same way a call breaks on a renamed
/// function, yet none of them is a call. Only a package this file imports counts as
/// evidence — the same rule a `pkg.Func()` call resolves by.
fn emit_type_refs(
    node: Node,
    source: &[u8],
    from: &str,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    if node.kind() == "qualified_type" {
        if let (Some(package), Some(name)) = (
            field_text(node, "package", source),
            field_text(node, "name", source),
        ) {
            if let target @ RefTarget::Module(_) = ctx.scope.qualified(package) {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name: name.to_string(),
                    kind: EdgeKind::References,
                    to_target: target,
                });
            }
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        emit_type_refs(child, source, from, ctx, out);
    }
}

/// Routes belong to the registered handler; SQL belongs to the enclosing function
/// or method. Method names and literal SQL are syntactic evidence, not type checking:
/// wrappers exposing the database/sql call shape are recognized too.
fn collect_contracts(
    node: Node,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    config: &DetectorConfig,
    out: &mut Vec<ContractRef>,
) {
    let qualified = match node.kind() {
        "function_declaration" => {
            field_text(node, "name", source).map(|name| join_path(prefix, name))
        }
        "method_declaration" => node
            .child_by_field_name("receiver")
            .and_then(|receiver| last_identifier_text(receiver, source))
            .zip(field_text(node, "name", source))
            .map(|(receiver, name)| join_path(&join_path(prefix, receiver), name)),
        _ => None,
    };
    let current_fn = qualified.as_deref().or(current_fn);
    if node.kind() == "call_expression" {
        if config.api_frameworks.iter().any(|f| f == "net/http") {
            if let Some((verb, path, handler)) = net_http_route_call(node, source) {
                out.push(ContractRef {
                    contract_kind: ContractKind::ApiRoute,
                    contract_id: format!("{verb} {path}"),
                    symbol_name: handler,
                    role: ContractRole::Produces,
                });
            }
        }
        if let (Some(from), Some(sql)) = (current_fn, sql_call_literal(node, source)) {
            for (table, role) in sql_table_refs(&sql) {
                out.push(ContractRef {
                    contract_kind: ContractKind::Table,
                    contract_id: table,
                    symbol_name: from.to_string(),
                    role,
                });
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_contracts(child, source, prefix, current_fn, config, out);
    }
}

fn sql_call_literal(call: Node, source: &[u8]) -> Option<String> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "selector_expression" {
        return None;
    }
    let argument = match field_text(function, "field", source)? {
        "Exec" | "Query" | "QueryRow" => 0,
        "ExecContext" | "QueryContext" | "QueryRowContext" => 1,
        _ => return None,
    };
    let literal = call
        .child_by_field_name("arguments")?
        .named_child(argument)?;
    let text = literal.utf8_text(source).ok()?;
    match literal.kind() {
        "raw_string_literal" => Some(text.strip_prefix('`')?.strip_suffix('`')?.replace('\r', "")),
        "interpreted_string_literal" => {
            decode_go_string(text.strip_prefix('"')?.strip_suffix('"')?)
        }
        _ => None,
    }
}

/// Decode Go escapes before SQL tokenization (Go also permits hex and octal escapes,
/// which JSON string decoding does not).
fn decode_go_string(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let escaped = chars.next()?;
        let decoded = match escaped {
            'a' => '\u{7}',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\u{b}',
            '\\' => '\\',
            '"' => '"',
            'x' | 'u' | 'U' | '0'..='7' => {
                let (digits, radix, mut value) = match escaped {
                    'x' => (2, 16, 0),
                    'u' => (4, 16, 0),
                    'U' => (8, 16, 0),
                    c => (2, 8, c.to_digit(8)?),
                };
                for _ in 0..digits {
                    value = value
                        .checked_mul(radix)?
                        .checked_add(chars.next()?.to_digit(radix)?)?;
                }
                char::from_u32(value)?
            }
            _ => return None,
        };
        out.push(decoded);
    }
    Some(out)
}

/// Tokenize identifiers separately from SQL values and comments, so words like FROM
/// inside a value/comment cannot create table contracts. This is a literal-query
/// detector, not a SQL resolver: dynamic SQL and CTE alias resolution are outside scope.
fn sql_table_refs(sql: &str) -> Vec<(String, ContractRole)> {
    let mut tokens = Vec::new();
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '-' if chars.peek() == Some(&'-') => {
                chars.next();
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        break;
                    }
                }
            }
            '\'' | '"' | '`' | '[' => {
                let end = if c == '[' { ']' } else { c };
                let mut token = String::new();
                while let Some(next) = chars.next() {
                    if next == end {
                        if chars.peek() == Some(&end) {
                            chars.next();
                            token.push(end);
                        } else {
                            break;
                        }
                    } else {
                        token.push(next);
                    }
                }
                // Keep a barrier for values: FROM 'value' must not pick up a later token.
                tokens.push((if c == '\'' { String::new() } else { token }, false));
            }
            c if c.is_alphanumeric() || c == '_' => {
                let mut token = c.to_string();
                while let Some(&next) = chars.peek() {
                    if !next.is_alphanumeric() && next != '_' && next != '$' {
                        break;
                    }
                    chars.next();
                    token.push(next);
                }
                tokens.push((token, true));
            }
            c if !c.is_whitespace() => tokens.push((c.to_string(), false)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (i, (token, keyword)) in tokens.iter().enumerate() {
        if !keyword {
            continue;
        }
        let role = match token.to_ascii_uppercase().as_str() {
            "FROM"
                if i > 0 && tokens[i - 1].1 && tokens[i - 1].0.eq_ignore_ascii_case("DELETE") =>
            {
                ContractRole::Writes
            }
            "FROM" | "JOIN" => ContractRole::Reads,
            "INTO" | "UPDATE" => ContractRole::Writes,
            _ => continue,
        };
        let Some(table) = tokens
            .get(i + 1)
            .filter(|(t, _)| t.starts_with(|c: char| c.is_alphabetic() || c == '_'))
        else {
            continue;
        };
        let mut table = table.0.clone();
        let mut next = i + 2;
        while tokens.get(next).is_some_and(|(t, _)| t == ".") {
            let Some(part) = tokens.get(next + 1) else {
                break;
            };
            table.push('.');
            table.push_str(&part.0);
            next += 2;
        }
        out.push((table, role));
    }
    out
}

/// A `mux.HandleFunc("METHOD /path", handler)` registration, if `call` is one — see the
/// module doc for why only the method-prefixed (Go 1.22+) pattern form is recognized.
fn net_http_route_call(call: Node, source: &[u8]) -> Option<(String, String, String)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "selector_expression" {
        return None;
    }
    let field = field_text(function, "field", source)?;
    if field != "HandleFunc" {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let pattern_arg = arguments.named_child(0)?;
    let pattern = string_literal_text(pattern_arg, source)?;
    let (verb, path) = pattern.split_once(' ')?;
    if !HTTP_VERBS.contains(&verb) {
        return None;
    }

    let handler_arg = arguments.named_child(1)?;
    let handler = last_identifier_text(handler_arg, source)?.to_string();

    Some((verb.to_string(), path.to_string(), handler))
}

/// Strips the surrounding quotes from a Go interpreted string literal's raw source text.
/// Doesn't handle escape sequences or raw (backtick-quoted) string literals — route
/// patterns in practice need neither.
fn string_literal_text(node: Node, source: &[u8]) -> Option<String> {
    if node.kind() != "interpreted_string_literal" {
        return None;
    }
    let text = node.utf8_text(source).ok()?;
    Some(text.trim_matches('"').to_string())
}
