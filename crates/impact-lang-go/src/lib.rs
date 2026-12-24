//! A Go `LanguageAdapter`. Mirrors every other adapter's structure and scope boundaries
//! (see `impact-lang-ts`'s module doc): functions, types, and methods
//! (`extract_symbols`), calls, functions used as values and imported type references
//! (`extract_references`, in `references`). Contract detection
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

mod references;

use std::path::Path;

use impact_core::{
    ContractKind, ContractRef, ContractRole, DetectorConfig, FileAst, LanguageAdapter, MethodShape,
    NodeKind, PackageDecl, PackageDependency, RefDecl, SymbolDecl,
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

    fn manifest_globs(&self) -> &[&str] {
        &["**/go.mod"]
    }

    fn parse_manifest(&self, path: &Path, source: &str) -> Option<PackageDecl> {
        parse_go_mod(&path.to_string_lossy().replace('\\', "/"), source)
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
        references::extract(
            ast.tree.root_node(),
            ast.source.as_bytes(),
            &module_prefix(&ast.path),
        )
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

/// The Go module a `go.mod` declares: the path its packages are imported under, and the
/// modules it requires.
fn parse_go_mod(rel_path: &str, source: &str) -> Option<PackageDecl> {
    let mut name = None;
    let mut dependencies = Vec::new();
    let mut block = "";
    for line in source.lines() {
        let line = line.split("//").next().unwrap_or(line);
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else {
            continue;
        };
        if first == ")" {
            block = "";
            continue;
        }
        let (directive, argument) = match block {
            "" => (first, words.next()),
            _ => (block, Some(first)),
        };
        let Some(argument) = argument.map(|a| a.trim_matches(['"', '`'])) else {
            continue;
        };
        match (directive, argument) {
            (_, "(") => block = directive,
            ("module", _) => name = Some(argument.to_string()),
            ("require", _) => dependencies.push(PackageDependency {
                package: argument.to_string(),
                import_name: argument.replace('/', "::"),
                dev_only: false,
            }),
            _ => {}
        }
    }
    let name = name?;
    let root = rel_path.rsplit_once('/').map_or("", |(dir, _)| dir);
    Some(PackageDecl {
        root: root.to_string(),
        import_name: name.replace('/', "::"),
        name,
        module_root: root.replace('/', "::"),
        source_root: root.to_string(),
        dependencies,
    })
}

/// Derives a module path from a file path relative to the project root, e.g.
/// `payment/service.go` -> `payment::service`. Go's own packages are per directory (every
/// `.go` file in one shares a package), which `references` accounts for.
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

/// The rightmost identifier-like leaf: `foo` for `foo()`.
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

/// Every type a `type_declaration` declares, alone or in a `type ( ... )` group.
fn type_specs(declaration: Node) -> Vec<Node> {
    named_children(declaration)
        .into_iter()
        .filter(|c| matches!(c.kind(), "type_spec" | "type_alias"))
        .collect()
}

fn declared_name<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    field_text(node, "name", source)
}

/// The type a receiver `(l *List[T])` belongs to: `List`.
fn receiver_type_name<'a>(receiver: Node, source: &'a [u8]) -> Option<&'a str> {
    embedded_type_name(
        receiver.named_child(0)?.child_by_field_name("type")?,
        source,
    )
}

/// A type's own name without its pointer, package or type arguments, which is also what a
/// field embedding it is called.
fn embedded_type_name<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    match node.kind() {
        "type_identifier" => node.utf8_text(source).ok(),
        "qualified_type" => declared_name(node, source),
        "generic_type" => embedded_type_name(node.child_by_field_name("type")?, source),
        _ => embedded_type_name(node.named_child(0)?, source),
    }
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
                    if let Some(receiver_type) = receiver_type_name(receiver, source) {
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
                                signature: signature(child, source),
                                ..MethodShape::default()
                            });
                        }
                    }
                }
            }
            "type_declaration" => {
                let specs = type_specs(child);
                for spec in &specs {
                    let Some(name) = declared_name(*spec, source) else {
                        continue;
                    };
                    push(
                        out,
                        NodeKind::Type,
                        join_path(prefix, name),
                        if specs.len() == 1 { child } else { *spec },
                        false,
                        is_generated_file,
                    );
                }
                for spec in specs {
                    for (path, field) in struct_fields(spec, source) {
                        let path = join_path(prefix, &path);
                        push(out, NodeKind::Value, path, field, false, is_generated_file);
                    }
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
                            signature: signature(spec.node, source),
                            ..MethodShape::default()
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

/// The fields of a struct, `User::Email`, and where each is declared. An embedded type's
/// goes by the type's name.
fn struct_fields<'a>(spec: Node<'a>, source: &[u8]) -> Vec<(String, Node<'a>)> {
    let definition = spec.child_by_field_name("type");
    let lists = definition
        .filter(|d| d.kind() == "struct_type")
        .map(named_children);
    let Some(owner) = declared_name(spec, source) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for field in lists.into_iter().flatten().flat_map(named_children) {
        let mut cursor = field.walk();
        let names = field.children_by_field_name("name", &mut cursor);
        let mut names: Vec<&str> = names.filter_map(|n| n.utf8_text(source).ok()).collect();
        if names.is_empty() {
            let embedded = field.child_by_field_name("type");
            names.extend(embedded.and_then(|e| embedded_type_name(e, source)));
        }
        names.retain(|name| *name != "_");
        found.extend(names.iter().map(|name| (join_path(owner, name), field)));
    }
    found
}

/// One method an interface declared here names: see `interface_method_specs`.
struct InterfaceMethodSpec<'a> {
    interface: &'a str,
    method: &'a str,
    node: Node<'a>,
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
        for element in named_children(body) {
            if element.kind() != "method_elem" {
                continue;
            }
            if let Some(method) = field_text(element, "name", source) {
                out.push(InterfaceMethodSpec {
                    interface,
                    method,
                    node: element,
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

/// Package-level `var`/`const` declarations whose initializer calls or names something. That
/// happens at package initialization, which makes the binding a dependent with a name, the
/// only one there is to attribute it to, since no function encloses it: `var db =
/// mustConnect()`, or `var commands = []Command{{Run: serve}}`.
///
/// A binding made of literals alone (`var limit = 10`) depends on nothing and isn't indexed.
fn package_level_bindings<'a>(declaration: Node<'a>, source: &'a [u8]) -> Vec<(&'a str, Node<'a>)> {
    let mut out = Vec::new();
    for spec in named_children(declaration) {
        if spec.kind() == "var_spec_list" {
            out.extend(package_level_bindings(spec, source));
            continue;
        }
        if !matches!(spec.kind(), "var_spec" | "const_spec") {
            continue;
        }
        if !spec
            .child_by_field_name("value")
            .is_some_and(uses_something)
        {
            continue;
        }
        if let Some(name) = field_text(spec, "name", source) {
            out.push((name, spec));
        }
    }
    out
}

/// Whether an initializer calls a function or mentions something by name.
fn uses_something(node: Node) -> bool {
    match node.kind() {
        "call_expression" | "selector_expression" | "identifier" => true,
        // The key names a field.
        "keyed_element" => named_children(node).into_iter().skip(1).any(uses_something),
        _ => named_children(node).into_iter().any(uses_something),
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

fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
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
            .and_then(|receiver| receiver_type_name(receiver, source))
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
