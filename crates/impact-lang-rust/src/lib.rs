use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

use impact_core::{
    Bindings, ContractKind, ContractRef, ContractRole, DetectorConfig, EdgeKind, EventStrategy,
    FileAst, FileScope, LanguageAdapter, MethodShape, NodeKind, PackageDecl, PackageDependency,
    RefDecl, RefTarget, SymbolDecl, MODULE_SCOPE,
};
use tree_sitter::Node;

pub struct RustAdapter {
    config: DetectorConfig,
}

impl RustAdapter {
    pub fn new(config: DetectorConfig) -> Self {
        Self { config }
    }

    fn language() -> tree_sitter::Language {
        tree_sitter_rust::LANGUAGE.into()
    }
}

impl Default for RustAdapter {
    fn default() -> Self {
        Self::new(DetectorConfig::default())
    }
}

impl LanguageAdapter for RustAdapter {
    fn language_id(&self) -> &'static str {
        "rust"
    }

    fn file_globs(&self) -> &[&str] {
        &["**/*.rs"]
    }

    fn manifest_globs(&self) -> &[&str] {
        &["**/Cargo.toml"]
    }

    fn parse_manifest(&self, path: &Path, source: &str) -> Option<PackageDecl> {
        parse_cargo_manifest(&path.to_string_lossy().replace('\\', "/"), source)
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
        let source = ast.source.as_bytes();
        let methods = Methods::collect(ast.tree.root_node(), source, &prefix);
        let mut out = Vec::new();
        walk(
            ast.tree.root_node(),
            source,
            &prefix,
            &self.config,
            &methods,
            &mut out,
        );
        for method in &methods.all {
            if method.body.is_some() {
                push_method(&mut out, method, methods.path(method), false);
            }
        }
        out
    }

    fn extract_references(&self, ast: &FileAst) -> Vec<RefDecl> {
        let prefix = module_prefix(&ast.path);
        let crate_root = crate_root(&ast.path);
        let source = ast.source.as_bytes();
        let scope = build_scope(ast.tree.root_node(), source, &prefix, &crate_root);
        let field_types = collect_field_types(ast.tree.root_node(), source);
        let mut bindings = Bindings::default();
        let mut value_types = Bindings::default();
        let root = ast.tree.root_node();
        collect_bindings(
            root,
            source,
            &root.byte_range(),
            &mut bindings,
            &mut value_types,
        );
        let methods = Methods::collect(root, source, &prefix);
        let mut impl_methods = HashMap::new();
        collect_impl_methods(root, source, &prefix, &methods, &mut impl_methods);
        let mut out = module_reexports(root, source, &prefix, &crate_root);
        let ctx = FileContext {
            scope,
            crate_root,
            field_types,
            bindings,
            value_types,
            methods,
            impl_methods,
        };
        collect_refs(root, source, &prefix, None, &ctx, &mut out);
        for method in &ctx.methods.all {
            if let Some(body) = method.body {
                scan_macro_calls(body, source, ctx.methods.path(method), &ctx, &mut out);
            }
        }
        out
    }

    fn extract_contract_refs(&self, ast: &FileAst) -> Vec<ContractRef> {
        let prefix = module_prefix(&ast.path);
        let source = ast.source.as_bytes();
        let methods = Methods::collect(ast.tree.root_node(), source, &prefix);
        let mut free_fns = HashSet::new();
        collect_free_fns(ast.tree.root_node(), source, &prefix, &mut free_fns);
        let mut out = Vec::new();
        collect_contracts(
            ast.tree.root_node(),
            source,
            &prefix,
            None,
            &ContractScope {
                config: &self.config,
                free_fns: &free_fns,
                methods: &methods,
            },
            &mut out,
        );
        out
    }
}

/// Derives a Rust module path from a file path relative to the crate root, e.g.
/// `src/payment/service.rs` -> `payment::service`, `src/lib.rs` -> `` (crate root).
/// Approximate: doesn't follow `#[path = "..."]` or `mod` declarations that diverge from
/// the filesystem layout — good enough for the structural blast-radius this tool computes,
/// not a claim of full module-resolution correctness.
fn module_prefix(rel_path: &str) -> String {
    let path = rel_path.replace('\\', "/");
    let path = path.strip_prefix("src/").unwrap_or(&path);
    let path = path.strip_suffix(".rs").unwrap_or(path);
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if matches!(segments.last(), Some(&"lib") | Some(&"main") | Some(&"mod")) {
        segments.pop();
    }
    segments.join("::")
}

/// The package a `Cargo.toml` declares, or `None` for a virtual workspace manifest (no
/// `[package]`) or one that doesn't parse. `[dependencies]`, `[build-dependencies]` and
/// `[dev-dependencies]` all count, including their `[target.'cfg(..)'.*]` forms.
fn parse_cargo_manifest(rel_path: &str, source: &str) -> Option<PackageDecl> {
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
fn collect_dependencies(table: &toml::Table, out: &mut Vec<PackageDependency>) {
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

fn join_dir(dir: &str, path: &str) -> String {
    let path = path.trim_start_matches("./");
    if dir.is_empty() {
        path.to_string()
    } else {
        format!("{dir}/{path}")
    }
}

/// The module path `crate::` means in a file: the crate root its `src/` directory is
/// indexed under (`apps::gateway::src` for `apps/gateway/src/bridge.rs`, `` for a
/// top-level `src/`). A file outside any `src/` — an integration test, an example, or a
/// binary whose manifest puts it somewhere else (`crates/core/main.rs`) — doesn't say where
/// its crate starts, so `crate` stays as written for the linker to place.
fn crate_root(rel_path: &str) -> String {
    let path = rel_path.replace('\\', "/");
    if path.starts_with("src/") {
        return String::new();
    }
    match path.rfind("/src/") {
        Some(end) => path[..end + "/src".len()].replace('/', "::"),
        None => "crate".to_string(),
    }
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

/// An `impl` block's type name without its generic parameter list: `Container` for both
/// `impl Container` and `impl<T> Container<T>` (a `generic_type` node whose own `type`
/// field is the plain name) — the qualified path should identify the type, not restate
/// its generics at every impl site.
fn impl_type_name<'a>(impl_item: Node, source: &'a [u8]) -> Option<&'a str> {
    let type_node = impl_item.child_by_field_name("type")?;
    if type_node.kind() == "generic_type" {
        type_node
            .child_by_field_name("type")?
            .utf8_text(source)
            .ok()
    } else {
        type_node.utf8_text(source).ok()
    }
}

/// A function in an `impl` block.
struct Method<'t> {
    /// The path its type and name give it, which other functions here may share.
    base: String,
    /// What tells it from those: the trait it implements (`From<String>`), the type as the
    /// `impl` writes it (`Wrapper<u8>`), or the macro the `impl` is written in (`from_impl!`).
    label: String,
    type_name: &'t str,
    /// The type of its one parameter, when the trait it implements has type arguments and
    /// so can be implemented once for each.
    parameter: Option<String>,
    node: Node<'t>,
    end_line: usize,
    /// The tokens of its body, for one inside a macro.
    body: Option<Node<'t>>,
}

/// The functions of a file's `impl` blocks, by where each one starts.
///
/// Rust lets one type have many functions of one name, each from another trait
/// (`Display::fmt`, `Debug::fmt`) or another version of the same one (`From<String>`,
/// `From<&str>`). Those get their label added to their path, as `Body::from[From<String>]`.
struct Methods<'t> {
    all: Vec<Method<'t>>,
    by_start: HashMap<usize, usize>,
    paths: Vec<String>,
}

impl<'t> Methods<'t> {
    fn collect(root: Node<'t>, source: &'t [u8], prefix: &str) -> Self {
        let mut all = Vec::new();
        collect_methods(root, source, prefix, &mut all);
        let mut labels: HashMap<&str, HashSet<&str>> = HashMap::new();
        for method in &all {
            labels
                .entry(&method.base)
                .or_default()
                .insert(&method.label);
        }
        let paths = all
            .iter()
            .map(|m| {
                let alone = labels.get(m.base.as_str()).is_none_or(|l| l.len() == 1);
                if alone {
                    m.base.clone()
                } else {
                    format!("{}[{}]", m.base, m.label)
                }
            })
            .collect();
        let by_start = all
            .iter()
            .enumerate()
            .map(|(i, m)| (m.node.start_byte(), i))
            .collect();
        Self {
            all,
            by_start,
            paths,
        }
    }

    fn at(&self, function: Node) -> Option<&Method<'t>> {
        self.all.get(*self.by_start.get(&function.start_byte())?)
    }

    fn path<'a>(&'a self, method: &'a Method) -> &'a str {
        self.by_start
            .get(&method.node.start_byte())
            .and_then(|i| self.paths.get(*i))
            .unwrap_or(&method.base)
    }

    /// The path of `function`, which is `name` under `prefix` unless it is one of these.
    fn path_of(&self, function: Node, prefix: &str, name: &str) -> String {
        match self.at(function) {
            Some(method) => self.path(method).to_string(),
            None => join_path(prefix, name),
        }
    }
}

fn collect_methods<'t>(node: Node<'t>, source: &'t [u8], prefix: &str, out: &mut Vec<Method<'t>>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "impl_item" => collect_impl(child, source, prefix, out),
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    collect_methods(body, source, &join_path(prefix, name), out);
                }
            }
            "macro_definition" => {
                if let Some(name) = field_text(child, "name", source) {
                    collect_macro_impls(child, source, prefix, name, out);
                }
            }
            _ => {}
        }
    }
}

fn collect_impl<'t>(item: Node<'t>, source: &'t [u8], prefix: &str, out: &mut Vec<Method<'t>>) {
    let (Some(type_name), Some(type_node), Some(body)) = (
        impl_type_name(item, source),
        item.child_by_field_name("type"),
        item.child_by_field_name("body"),
    ) else {
        return;
    };
    let implemented = item.child_by_field_name("trait");
    let label = implemented.unwrap_or(type_node).utf8_text(source);
    let label = normalized_type(label.unwrap_or(type_name));
    let has_versions = implemented.is_some_and(|t| t.kind() == "generic_type");
    let mut cursor = body.walk();
    for function in body.children(&mut cursor) {
        if function.kind() != "function_item" {
            continue;
        }
        let Some(name) = field_text(function, "name", source) else {
            continue;
        };
        let parameter = function
            .child_by_field_name("parameters")
            .filter(|parameters| has_versions && parameters.named_child_count() == 1)
            .and_then(|parameters| parameters.named_child(0)?.child_by_field_name("type"))
            .and_then(|declared| concrete_type(declared, source));
        out.push(Method {
            base: join_path(&join_path(prefix, type_name), name),
            label: label.clone(),
            type_name,
            parameter,
            node: function,
            end_line: function.end_position().row + 1,
            body: None,
        });
    }
}

/// Finds the `impl` blocks a `macro_rules!` holds for a type it names outright
/// (`impl From<$ty> for Body { .. }`). A macro's body is flat tokens rather than items, so
/// they are read off those: `impl`, the last `for` before the block, a type, the block.
fn collect_macro_impls<'t>(
    node: Node<'t>,
    source: &'t [u8],
    prefix: &str,
    macro_name: &str,
    out: &mut Vec<Method<'t>>,
) {
    let mut cursor = node.walk();
    let tokens: Vec<Node<'t>> = node.children(&mut cursor).collect();
    let text = |at: usize| tokens.get(at).and_then(|t| t.utf8_text(source).ok());
    for (at, token) in tokens.iter().enumerate() {
        collect_macro_impls(*token, source, prefix, macro_name, out);
        if token.kind() != "impl" {
            continue;
        }
        let Some(block) = (at..tokens.len()).find(|i| is_block(tokens[*i])) else {
            continue;
        };
        // `for<'a> Fn(&'a str)` is a bound, not what the `impl` is for.
        let Some(mut named) = (at..block)
            .rev()
            .find(|i| tokens[*i].kind() == "for" && text(i + 1) != Some("<"))
            .map(|i| i + 1)
        else {
            continue;
        };
        while text(named + 1) == Some("::") {
            named += 2;
        }
        let Some(type_name) = text(named).filter(|_| tokens[named].kind() == "identifier") else {
            continue;
        };
        collect_macro_methods(tokens[block], source, |name, node, body| Method {
            base: join_path(&join_path(prefix, type_name), name),
            label: format!("{macro_name}!"),
            type_name,
            parameter: None,
            node,
            end_line: body.end_position().row + 1,
            body: Some(body),
        })
        .into_iter()
        .for_each(|method| out.push(method));
    }
}

/// Each `fn name(..) { .. }` among the tokens of an `impl` block, from its `fn` to its body.
fn collect_macro_methods<'t>(
    block: Node<'t>,
    source: &'t [u8],
    method: impl Fn(&'t str, Node<'t>, Node<'t>) -> Method<'t>,
) -> Vec<Method<'t>> {
    let mut cursor = block.walk();
    let tokens: Vec<Node<'t>> = block.children(&mut cursor).collect();
    let starts = (0..tokens.len()).filter(|i| tokens[*i].kind() == "fn");
    starts
        .filter_map(|at| {
            let name = tokens.get(at + 1).filter(|t| t.kind() == "identifier")?;
            let body = tokens[at..].iter().find(|t| is_block(**t))?;
            Some(method(name.utf8_text(source).ok()?, tokens[at], *body))
        })
        .collect()
}

/// Whether a macro token is a `{ .. }` group.
fn is_block(token: Node) -> bool {
    token.kind() == "token_tree" && token.child(0).is_some_and(|c| c.kind() == "{")
}

fn push_method(out: &mut Vec<SymbolDecl>, method: &Method, path: &str, is_test: bool) {
    out.push(SymbolDecl {
        kind: NodeKind::Function,
        qualified_path: path.to_string(),
        line: method.node.start_position().row + 1,
        end_line: method.end_line,
        is_test,
        is_generated: false,
        is_default_export: false,
        is_abstract: false,
        method: Some(MethodShape {
            owner: method.type_name.to_string(),
            signature: method.parameter.clone(),
        }),
    });
}

/// A type as written, without what two spellings of it can differ in: spaces, lifetimes and
/// the path in front of a name. `&'static str` is `&str`, `std::borrow::Cow<'a, str>` is
/// `Cow<str>`. Holds no space and no `::`, so it can stand inside a symbol's path.
fn normalized_type(text: &str) -> String {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        if is_word(first) {
            let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            // `dyn Error`
            if out.ends_with(is_word) {
                out.push('_');
            }
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else if first == '\'' {
            rest = rest[1..].trim_start_matches(is_word);
        } else if let Some(after) = rest.strip_prefix("::") {
            out.truncate(out.trim_end_matches(is_word).len());
            rest = after;
        } else {
            if !(first == ',' && out.ends_with('<')) {
                out.push(first);
            }
            rest = &rest[first.len_utf8()..];
        }
        rest = rest.trim_start();
    }
    out.replace("<>", "")
}

/// `normalized_type` of a type that names one: not `impl Trait`, `Self`, or a generic
/// parameter of the function or `impl` around it.
fn concrete_type(declared: Node, source: &[u8]) -> Option<String> {
    let text = normalized_type(declared.utf8_text(source).ok()?);
    let words: HashSet<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .collect();
    if ["Self", "impl", "_", "$"].iter().any(|w| words.contains(w)) || text.contains("impl_") {
        return None;
    }
    let mut around = declared.parent();
    while let Some(node) = around {
        if let Some(parameters) = node.child_by_field_name("type_parameters") {
            let mut cursor = parameters.walk();
            let is_generic = parameters
                .named_children(&mut cursor)
                .filter_map(|p| field_text(p, "name", source))
                .any(|name| words.contains(name));
            if is_generic {
                return None;
            }
        }
        around = node.parent();
    }
    Some(text)
}

/// The type of a value handed to a call, when the code states it: a literal, a constructed
/// value, or a local whose own type is known (`locals`).
fn argument_type(value: Node, source: &[u8], locals: &Bindings) -> Option<String> {
    match value.kind() {
        "string_literal" | "raw_string_literal" => {
            let is_bytes = value.utf8_text(source).ok()?.starts_with('b');
            (!is_bytes).then(|| "&str".to_string())
        }
        "unit_expression" => Some("()".to_string()),
        "macro_invocation" => {
            (field_text(value, "macro", source)? == "format").then(|| "String".to_string())
        }
        "reference_expression" => {
            let of = argument_type(value.child_by_field_name("value")?, source, locals)?;
            Some(format!("&{of}"))
        }
        "identifier" => {
            let name = value.utf8_text(source).ok()?;
            locals.get(name, value.start_byte())??.to_string().into()
        }
        "call_expression" => {
            let function = value.child_by_field_name("function")?;
            let name = match function.kind() {
                "field_expression" => {
                    let method = field_text(function, "field", source)?;
                    return (method == "to_string").then(|| "String".to_string());
                }
                // `Cents(5)`
                "identifier" => function.utf8_text(source).ok()?,
                _ => expression_type_name(value, source)?,
            };
            stated_type(name)
        }
        "struct_expression" => stated_type(expression_type_name(value, source)?),
        _ => None,
    }
}

/// A type known only by the name in front of a construction. The standard library's are
/// mostly generic (`Vec::new()`) or built into something else (`Some(5)`, `Path::new`).
fn stated_type(name: &str) -> Option<String> {
    let is_plain = name == "String" || !STD_TYPES.contains(&name);
    (is_plain && starts_uppercase(name) && name != "Self").then(|| name.to_string())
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

/// Contract identity strings are bare, project-wide-unique names (`"PaymentCreated"`,
/// `"payments"`, `"POST /payments"`) — never module-prefixed, unlike regular symbols —
/// so a consuming file elsewhere can reference the same contract by writing the same
/// bare name without needing to know which module declared it.
fn push_contract(out: &mut Vec<SymbolDecl>, kind: ContractKind, name: &str, node: Node) {
    out.push(SymbolDecl {
        kind: NodeKind::Contract(kind),
        qualified_path: name.to_string(),
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_test: false,
        is_generated: false,
        is_default_export: false,
        is_abstract: false,
        method: None,
    });
}

/// Indexes each of an enum's variants as its own `Field`-kind symbol, qualified
/// `<enum_prefix>::<VariantName>` — so a match arm's `Enum::Variant` pattern (see
/// `emit_variant_refs`) has a real node to resolve against via `Resolver`'s "last two
/// segments" tier, which is what lets `--change "remove variant Enum::Variant"` compute
/// a real blast radius instead of only working at whole-enum granularity.
fn push_enum_variants(
    out: &mut Vec<SymbolDecl>,
    enum_prefix: &str,
    enum_item: Node,
    source: &[u8],
) {
    let mut cursor = enum_item.walk();
    for child in enum_item.children(&mut cursor) {
        if child.kind() != "enum_variant_list" {
            continue;
        }
        let mut variant_cursor = child.walk();
        for variant in child.children(&mut variant_cursor) {
            if variant.kind() != "enum_variant" {
                continue;
            }
            let mut name_cursor = variant.walk();
            let name_node = variant
                .children(&mut name_cursor)
                .find(|n| n.kind() == "identifier");
            if let Some(name_node) = name_node {
                if let Ok(name) = name_node.utf8_text(source) {
                    push(out, NodeKind::Field, enum_prefix, name, variant, false);
                }
            }
        }
    }
}

fn has_test_attribute(function_item: Node, source: &[u8]) -> bool {
    let mut sibling = function_item.prev_sibling();
    while let Some(node) = sibling {
        match node.kind() {
            "attribute_item" => {
                if is_test_attribute(node, source) {
                    return true;
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = node.prev_sibling();
    }
    false
}

fn is_test_attribute(attribute_item: Node, source: &[u8]) -> bool {
    let mut cursor = attribute_item.walk();
    for child in attribute_item.children(&mut cursor) {
        // The `attribute` node's inner path (`test`, `tokio::test`) isn't exposed as a
        // named field in this grammar — its own text IS the path, with no `#[...]`
        // wrapper or arguments to strip for the bare attributes this checks for.
        if child.kind() == "attribute" {
            if let Ok(path) = child.utf8_text(source) {
                return matches!(path, "test" | "tokio::test" | "async_std::test");
            }
        }
    }
    false
}

/// Walks top-level items and `impl`/inline-`mod` bodies, extracting one `SymbolDecl` per
/// function, struct, enum, and trait — plus, when config says so, an additional bare-
/// named `Contract` declaration for a type that's an event (per `event_strategy`). Does
/// not descend into function/struct/enum bodies — nested items inside a function are out
/// of scope for this phase.
fn walk(
    node: Node,
    source: &[u8],
    prefix: &str,
    config: &DetectorConfig,
    methods: &Methods,
    out: &mut Vec<SymbolDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    let is_test = has_test_attribute(child, source);
                    match methods.at(child) {
                        Some(method) => push_method(out, method, methods.path(method), is_test),
                        None => push(out, NodeKind::Function, prefix, name, child, is_test),
                    }
                }
            }
            "struct_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    if config.event_strategy == EventStrategy::NamingConvention
                        && name.ends_with(config.event_naming_suffix.as_str())
                    {
                        push_contract(out, ContractKind::Event, name, child);
                    }
                }
            }
            "enum_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Type, prefix, name, child, false);
                    if config.event_strategy == EventStrategy::NamingConvention
                        && name.ends_with(config.event_naming_suffix.as_str())
                    {
                        push_contract(out, ContractKind::Event, name, child);
                    }
                    let enum_prefix = join_path(prefix, name);
                    push_enum_variants(out, &enum_prefix, child, source);
                }
            }
            "trait_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    push(out, NodeKind::Trait, prefix, name, child, false);
                }
            }
            "impl_item" => {
                if config.event_strategy == EventStrategy::MarkerTrait {
                    if let Some(trait_node) = child.child_by_field_name("trait") {
                        if let Some(trait_name) = last_identifier_text(trait_node, source) {
                            if trait_name == config.event_marker_trait {
                                if let Some(type_name) = impl_type_name(child, source) {
                                    push_contract(out, ContractKind::Event, type_name, child);
                                }
                            }
                        }
                    }
                }
                if let (Some(type_name), Some(body)) = (
                    impl_type_name(child, source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, type_name);
                    walk(body, source, &new_prefix, config, methods, out);
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    walk(body, source, &new_prefix, config, methods, out);
                }
            }
            _ => {}
        }
    }
}

/// The rightmost identifier-like leaf in an expression: `validate` for `validate()`,
/// `charge` for `self.charge()` (a `field_expression`), `method` for `Type::method()` (a
/// `scoped_identifier`), `PaymentCreated` for `events::PaymentCreated { .. }` or
/// `&PaymentCreated`. Structural, not type-aware — it doesn't know what `self` or `Type`
/// resolve to, only the name written, which is exactly what the linker needs to match
/// against known symbol/contract names.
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

/// Everything one file says about itself that a call site in it can be resolved against:
/// its imports and own declarations (`FileScope`), plus the declared type of each struct
/// field, which is what makes `self.service.charge()` resolvable rather than a guess.
struct FileContext<'t> {
    scope: FileScope,
    /// What `crate::` means in this file — see `crate_root`.
    crate_root: String,
    /// Each struct field's declared type as path segments — `["semantic", "Engine"]`
    /// for `semantic: semantic::Engine` — so the module the type lives in survives.
    field_types: HashMap<String, Vec<String>>,
    /// What each `let` and parameter holds, as the type's path segments joined by `::`.
    bindings: Bindings,
    /// The same, with the whole type as `normalized_type` writes it: `&str`, `Vec<u8>`.
    value_types: Bindings,
    /// The functions of this file's `impl` blocks.
    methods: Methods<'t>,
    /// Each method declared in an `impl` block here, by qualified path, mapped to the
    /// impl's type — what `self` is inside that method.
    impl_methods: HashMap<String, String>,
}

/// Records every `impl` method in the file under the same qualified path `collect_refs`
/// gives it (the impl's type appended to the enclosing module prefix).
fn collect_impl_methods(
    node: Node,
    source: &[u8],
    prefix: &str,
    methods: &Methods,
    impl_methods: &mut HashMap<String, String>,
) {
    for method in methods.all.iter().filter(|m| m.body.is_some()) {
        impl_methods.insert(methods.path(method).into(), method.type_name.into());
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "impl_item" => {
                if let (Some(type_name), Some(body)) = (
                    impl_type_name(child, source),
                    child.child_by_field_name("body"),
                ) {
                    let impl_prefix = join_path(prefix, type_name);
                    let mut inner = body.walk();
                    for item in body.children(&mut inner) {
                        if item.kind() != "function_item" {
                            continue;
                        }
                        if let Some(name) = field_text(item, "name", source) {
                            let path = methods.path_of(item, &impl_prefix, name);
                            impl_methods.insert(path, type_name.into());
                        }
                    }
                    collect_impl_methods(body, source, &impl_prefix, methods, impl_methods);
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let inner = join_path(prefix, name);
                    collect_impl_methods(body, source, &inner, methods, impl_methods);
                }
            }
            _ => collect_impl_methods(child, source, prefix, methods, impl_methods),
        }
    }
}

/// `name` on the type whose `impl` the function `from` sits in — what `self.name()` and
/// `Self::name()` mean there. `None` outside an `impl`.
///
/// Rust lets a type's inherent methods live in any module of its crate (`impl Session`
/// split across `session.rs` and `session_auth.rs`), so a name this file's own `impl`
/// blocks don't declare is looked for in the whole crate.
fn own_member(name: &str, from: &str, ctx: &FileContext) -> Option<(String, RefTarget)> {
    let type_name = ctx.impl_methods.get(from)?;
    let member = format!("{type_name}::{name}");
    let suffix = format!("::{member}");
    let here = ctx
        .impl_methods
        .keys()
        .map(|path| path.split_once('[').map_or(path.as_str(), |(path, _)| path))
        .any(|path| path == member || path.ends_with(&suffix));
    let module = if here {
        ctx.scope.module()
    } else {
        &ctx.crate_root
    };
    Some((member, RefTarget::Module(module.to_string())))
}

/// One reference per name a `use` (or `extern crate .. as ..`) at this file's top level
/// brings in, in the form the linker follows an import through (see `Reexports` in
/// `impact_core::linker`). Private ones count too: a child module sees them through
/// `super::`, which is how most test modules reach what they test. A Rust file has no
/// module scope to be called from, so none of them becomes an edge of its own.
fn module_reexports(root: Node, source: &[u8], prefix: &str, crate_root: &str) -> Vec<RefDecl> {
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
fn declared_modules(root: Node, source: &[u8]) -> HashSet<String> {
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
fn build_scope(root: Node, source: &[u8], prefix: &str, crate_root: &str) -> FileScope {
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

fn bind_import(name: Imported, scope: &mut FileScope) {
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
fn collect_inner_fns(node: Node, source: &[u8], out: &mut Vec<String>) {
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
fn collect_nested_uses(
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
struct Imported {
    local: String,
    original: String,
    module: String,
}

/// Walks one `use` tree, accumulating the module path in `path` and recording each leaf
/// (a plain name, an `as` alias, or a `*`) against the module it came from.
///
/// `crate::` becomes the file's crate root and `self::` its own module, so neither can be
/// mistaken for a dependency of the same name (see `PackageDecl`). `super::` climbs one
/// segment out of the current module, which is as far as a purely structural reading can
/// honestly go. `use store::{self}` brings in the module itself, under its own name.
fn collect_use(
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
struct UseModule<'a> {
    /// This file's own module (`self::`, and the parent of `super::`).
    prefix: &'a str,
    /// This file's crate root (`crate::`).
    crate_root: &'a str,
    /// The modules declared beside the `use` (see `declared_modules`).
    modules: &'a HashSet<String>,
}

fn push_segments(path: &mut Vec<String>, module: &str) {
    path.extend(
        module
            .split("::")
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    );
}

/// Appends a `use` path's segments to `path`, replacing a leading `crate`, `self` or
/// `super` with the module it stands for.
fn extend_use_path(node: Node, source: &[u8], module: &UseModule, path: &mut Vec<String>) {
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

/// Maps each struct field name in this file to its declared type name, so a call through
/// a field (`self.service.charge()`) can be resolved via the type's own import rather
/// than falling back to the field name alone.
///
/// Keyed by field name across the whole file rather than per struct, because the struct at
/// a call site often isn't knowable (`s.field` on an untyped closure parameter). A name two
/// structs give different types is therefore no evidence, and is left out.
fn collect_field_types(root: Node, source: &[u8]) -> HashMap<String, Vec<String>> {
    let mut found = HashMap::new();
    collect_field_types_inner(root, source, &mut found);
    found
        .into_iter()
        .filter_map(|(name, declared)| Some((name, declared?)))
        .collect()
}

fn collect_field_types_inner(
    node: Node,
    source: &[u8],
    out: &mut HashMap<String, Option<Vec<String>>>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "field_declaration" {
            if let (Some(name), Some(type_node)) = (
                field_text(child, "name", source),
                child.child_by_field_name("type"),
            ) {
                let declared = base_type_segments(type_node, source);
                let agrees = out.get(name).is_none_or(|known| *known == declared);
                out.insert(name.to_string(), declared.filter(|_| agrees));
            }
            continue;
        }
        collect_field_types_inner(child, source, out);
    }
}

/// Records what each `let` and parameter in this file holds, where the code says so
/// plainly: an annotation (`let s: PaymentService = ...`, `route: &Router`), a struct
/// literal, a unit struct, or an associated-function call (`PaymentService::new()`). That
/// covers how a receiver acquires its type in most Rust call sites without doing type
/// inference — anything less obvious is recorded as unknown, and its method calls stay
/// `Opaque`.
///
/// `values` gets the same names with their whole types, for telling apart what a call may
/// be given (see `argument_type`).
fn collect_bindings(
    node: Node,
    source: &[u8],
    scope: &Range<usize>,
    out: &mut Bindings,
    values: &mut Bindings,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                collect_bindings(child, source, &child.byte_range(), out, values);
                continue;
            }
            "parameter" | "let_declaration" => {
                let name = child
                    .child_by_field_name("pattern")
                    .and_then(|p| binding_name(p, source));
                if let Some(name) = name {
                    let declared = child
                        .child_by_field_name("type")
                        .and_then(|t| base_type_segments(t, source))
                        .map(|segments| segments.join("::"))
                        .or_else(|| {
                            let value = child.child_by_field_name("value")?;
                            let name = expression_type_name(value, source)?;
                            Some(match constructed_in(value, source) {
                                Some(module) => format!("{module}::{name}"),
                                None => name.to_string(),
                            })
                        });
                    out.add(name, scope.clone(), child.start_byte(), declared);
                    let whole = match child.child_by_field_name("type") {
                        Some(declared) => concrete_type(declared, source),
                        None => child
                            .child_by_field_name("value")
                            .and_then(|value| argument_type(value, source, values)),
                    };
                    values.add(name, scope.clone(), child.start_byte(), whole);
                }
            }
            _ => {}
        }
        collect_bindings(child, source, scope, out, values);
    }
}

/// The name a simple pattern binds: `route`, `mut route`, `ref route`.
fn binding_name<'a>(pattern: Node, source: &'a [u8]) -> Option<&'a str> {
    match pattern.kind() {
        "identifier" => pattern.utf8_text(source).ok(),
        "mut_pattern" | "ref_pattern" => {
            let mut cursor = pattern.walk();
            let inner = pattern
                .named_children(&mut cursor)
                .find(|c| c.kind() == "identifier")?;
            inner.utf8_text(source).ok()
        }
        _ => None,
    }
}

/// The type an initializer expression obviously produces, or `None` when saying would
/// mean guessing.
fn expression_type_name<'a>(value: Node, source: &'a [u8]) -> Option<&'a str> {
    match value.kind() {
        // `PaymentService { .. }`
        "struct_expression" => value
            .child_by_field_name("name")
            .and_then(|n| base_type_name(n, source)),
        // `PaymentService::new(...)` — the qualifier names the type.
        "call_expression" => {
            let function = value.child_by_field_name("function")?;
            if function.kind() != "scoped_identifier" {
                return None;
            }
            let mut segments = Vec::new();
            path_segments(function.child_by_field_name("path")?, source, &mut segments);
            let last = segments.last()?;
            starts_uppercase(last).then(|| {
                // Borrowed from the source rather than the owned `segments`, so the
                // returned name outlives this function.
                function
                    .child_by_field_name("path")
                    .and_then(|p| rightmost_identifier(p, source))
            })?
        }
        // A bare unit struct: `let handler = PaymentHandler;`
        "identifier" | "type_identifier" => value
            .utf8_text(source)
            .ok()
            .filter(|text| starts_uppercase(text)),
        _ => None,
    }
}

/// The module a construction names its type through: `cookie` for
/// `cookie::CookieJar::new()`.
fn constructed_in(value: Node, source: &[u8]) -> Option<String> {
    let mut segments = Vec::new();
    match value.kind() {
        "call_expression" => {
            let function = value.child_by_field_name("function")?;
            path_segments(function.child_by_field_name("path")?, source, &mut segments);
        }
        "struct_expression" => {
            path_segments(value.child_by_field_name("name")?, source, &mut segments);
        }
        _ => {}
    }
    segments.pop();
    // `Shape::Circle { .. }` is a variant of a type, not a type in a module.
    let is_module = segments.last().is_some_and(|last| !starts_uppercase(last));
    is_module.then(|| segments.join("::"))
}

fn starts_uppercase(text: &str) -> bool {
    text.chars().next().is_some_and(char::is_uppercase)
}

/// The last identifier in a path node, borrowed from the source text.
fn rightmost_identifier<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if node.kind() == "scoped_identifier" {
        return node
            .child_by_field_name("name")
            .and_then(|n| rightmost_identifier(n, source));
    }
    node.utf8_text(source).ok()
}

/// The bare type name inside whatever wrappers a field declaration uses — `PaymentService`
/// for `PaymentService`, `&PaymentService`, `Arc<PaymentService>`, `Option<PaymentService>`.
/// The first `type_identifier` in the subtree is that name for every shape this handles;
/// a generic container's own name is a `type_identifier` too, so `Arc<T>` yields `Arc`
/// only when it has no inner named type, which resolves to nothing and is harmless.
fn base_type_name<'a>(node: Node, source: &'a [u8]) -> Option<&'a str> {
    if node.kind() == "generic_type" {
        if let Some(arguments) = node.child_by_field_name("type_arguments") {
            if let Some(inner) = base_type_name(arguments, source) {
                return Some(inner);
            }
        }
    }
    if node.kind() == "type_identifier" {
        return node.utf8_text(source).ok();
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(found) = base_type_name(child, source) {
            return Some(found);
        }
    }
    None
}

/// Generic types that hand out what they hold: smart pointers, locks and their guards,
/// `Option`, and the shared-state extractors of axum and actix.
const WRAPPERS: &[&str] = &[
    "Arc",
    "Box",
    "Cell",
    "Cow",
    "Data",
    "Extension",
    "LazyLock",
    "Mutex",
    "MutexGuard",
    "OnceCell",
    "OnceLock",
    "Option",
    "Pin",
    "Rc",
    "Ref",
    "RefCell",
    "RefMut",
    "RwLock",
    "RwLockReadGuard",
    "RwLockWriteGuard",
    "State",
];

/// `base_type_name` with the type's own path kept: `["semantic", "Engine"]` for
/// `Arc<semantic::Engine>`, `["Engine"]` for `&Engine`.
///
/// Only wrappers whose methods are mostly their content's are looked through. A call on a
/// `Vec<Item>` or a `Deserializer<Value>` is a call on the container.
fn base_type_segments(node: Node, source: &[u8]) -> Option<Vec<String>> {
    if node.kind() == "generic_type" {
        let mut outer = Vec::new();
        path_segments(node, source, &mut outer);
        if !outer.last().is_some_and(|t| WRAPPERS.contains(&t.as_str())) {
            return Some(outer);
        }
        if let Some(arguments) = node.child_by_field_name("type_arguments") {
            if let Some(inner) = base_type_segments(arguments, source) {
                return Some(inner);
            }
        }
    }
    match node.kind() {
        "type_identifier" => return node.utf8_text(source).ok().map(|t| vec![t.to_string()]),
        "scoped_type_identifier" => {
            let mut segments = Vec::new();
            if let Some(path) = node.child_by_field_name("path") {
                path_segments(path, source, &mut segments);
            }
            let name = node.child_by_field_name("name")?.utf8_text(source).ok()?;
            segments.push(name.to_string());
            return Some(segments);
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(found) = base_type_segments(child, source) {
            return Some(found);
        }
    }
    None
}

/// Where a field's declared type lives. A bare type name resolves through this file's
/// imports and declarations; a path (`semantic::Engine`) names its module outright, and
/// that module's leading segment resolves the same way — a `mod semantic;` here or a
/// `use crate::service::semantic;` — before the rest of the path is appended to it.
fn field_type_target(segments: &[String], ctx: &FileContext) -> RefTarget {
    let Some((type_name, module)) = segments.split_last() else {
        return RefTarget::Opaque;
    };
    let Some(first) = module.first() else {
        return ctx.scope.qualified(type_name);
    };
    if matches!(first.as_str(), "crate" | "self" | "super") {
        return qualifier_target(module, ctx);
    }
    match ctx.scope.qualified(first) {
        RefTarget::Module(base) => RefTarget::Module(prepend_module(&base, &module.join("::"))),
        _ => RefTarget::Module(module.join("::")),
    }
}

/// The name and target of a call, given its callee expression.
///
/// The shapes that carry evidence: a bare name the file imports or declares, a path
/// (`crate::repo::save`, `PaymentService::charge`) whose qualifier normalizes to a module,
/// `self.method()`, and a method on something whose type this file declares — a field, a
/// parameter, a `let` (see `receiver_type`). Anything else, a chained call say, is
/// `Opaque`, because the receiver's type needs the type inference this adapter deliberately
/// doesn't do.
fn callee_ref(
    func: Node,
    from: &str,
    source: &[u8],
    ctx: &FileContext,
) -> Option<(String, RefTarget)> {
    match func.kind() {
        // `foo::<T>()` — the turbofish wraps the real callee one level down.
        "generic_function" => callee_ref(func.child_by_field_name("function")?, from, source, ctx),
        "scoped_identifier" => {
            let name = field_text(func, "name", source)?;
            match func.child_by_field_name("path") {
                Some(qualifier) => Some(type_qualified_ref(qualifier, name, from, source, ctx)),
                None => Some((name.to_string(), RefTarget::Opaque)),
            }
        }
        "field_expression" => {
            let name = field_text(func, "field", source)?;
            let receiver = func.child_by_field_name("value")?;
            Some(method_ref(receiver, name, from, source, ctx))
        }
        "identifier" => {
            let name = func.utf8_text(source).ok()?;
            Some(bare_ref(name, ctx))
        }
        _ => {
            let name = last_identifier_text(func, source)?;
            Some((name.to_string(), RefTarget::Opaque))
        }
    }
}

/// A bare name, recorded the way the module it comes from spells it.
fn bare_ref(name: &str, ctx: &FileContext) -> (String, RefTarget) {
    let original = ctx.scope.original_name(name);
    match ctx.scope.bare(name) {
        // Nothing stands in front of the name, so it can't be a method.
        RefTarget::Module(module) => (format!("::{original}"), RefTarget::Module(module)),
        target => (original.to_string(), target),
    }
}

/// `receiver.name()`: the method of the receiver's type, when this file says what that is.
fn method_ref(
    receiver: Node,
    name: &str,
    from: &str,
    source: &[u8],
    ctx: &FileContext,
) -> (String, RefTarget) {
    if receiver.kind() == "self" {
        return own_member(name, from, ctx).unwrap_or_else(|| (name.to_string(), ctx.scope.own()));
    }
    match receiver_type(receiver, source, ctx) {
        Some(segments) => typed_member_ref(&segments, name, from, ctx),
        None => untyped_method(name),
    }
}

/// A method call on something of unknown type.
fn untyped_method(name: &str) -> (String, RefTarget) {
    let target = if STD_METHODS.contains(&name) {
        RefTarget::Builtin
    } else {
        RefTarget::Opaque
    };
    (name.to_string(), target)
}

/// The path segments of a receiver's type: a `let` or parameter's own, or a field's.
///
/// The field's owner doesn't have to be `self`: in `app.blocking(|s| s.semantic.search())`
/// the closure parameter `s` has no type this adapter can read, but the field name alone
/// still finds the declaration (see `collect_field_types` for why a name is enough).
fn receiver_type(receiver: Node, source: &[u8], ctx: &FileContext) -> Option<Vec<String>> {
    match receiver.kind() {
        "identifier" => binding_type(receiver.utf8_text(source).ok()?, receiver, ctx),
        "field_expression" => ctx
            .field_types
            .get(field_text(receiver, "field", source)?)
            .cloned(),
        _ => None,
    }
}

/// The type the name `name`, read at `at`, was bound to. A name no binding covers can still
/// be a `static` or an imported type.
fn binding_type(name: &str, at: Node, ctx: &FileContext) -> Option<Vec<String>> {
    match ctx.bindings.get(name, at.start_byte()) {
        Some(bound) => bound.map(|t| t.split("::").map(str::to_string).collect()),
        None => ctx.scope.knows(name).then(|| vec![name.to_string()]),
    }
}

/// `name` as a member of the type at `segments`.
fn typed_member_ref(
    segments: &[String],
    name: &str,
    from: &str,
    ctx: &FileContext,
) -> (String, RefTarget) {
    let Some((type_name, module)) = segments.split_last() else {
        return untyped_method(name);
    };
    if type_name == "Self" {
        return own_member(name, from, ctx).unwrap_or_else(|| untyped_method(name));
    }
    let original = ctx.scope.original_name(type_name);
    if !module.is_empty() {
        return match field_type_target(segments, ctx) {
            target @ RefTarget::Module(_) => (format!("{type_name}::{name}"), target),
            _ => untyped_method(name),
        };
    }
    match type_target(type_name, ctx) {
        Some(target) => (format!("{original}::{name}"), target),
        // A generic parameter or a standard type: a trait of this project may still give
        // it the method.
        None => untyped_method(name),
    }
}

/// Where a type named without a path comes from: an import, this file, or this file's only
/// glob import (`use super::*;`).
fn type_target(type_name: &str, ctx: &FileContext) -> Option<RefTarget> {
    match ctx.scope.qualified(type_name) {
        RefTarget::Module(module) => Some(RefTarget::Module(module)),
        _ if STD_TYPES.contains(&type_name) || type_name.len() == 1 => None,
        _ => ctx
            .scope
            .only_wildcard()
            .map(|module| RefTarget::Module(module.to_string())),
    }
}

/// Types every Rust file has without importing them, or that are imported from `std` often
/// enough that a project's own `impl` for one says nothing about a call on it.
const STD_TYPES: &[&str] = &[
    "String", "Vec", "Option", "Result", "Box", "Rc", "Arc", "Cell", "RefCell", "Mutex", "RwLock",
    "HashMap", "HashSet", "BTreeMap", "BTreeSet", "VecDeque", "Cow", "Path", "PathBuf", "OsStr",
    "OsString", "Duration", "Instant", "Some", "None", "Ok", "Err",
];

/// Methods of the standard library's everyday types and traits.
const STD_METHODS: &[&str] = &[
    "all",
    "and_then",
    "any",
    "append",
    "arg",
    "args",
    "as_bytes",
    "as_deref",
    "as_mut",
    "as_ref",
    "as_slice",
    "as_str",
    "borrow",
    "borrow_mut",
    "bytes",
    "chain",
    "chars",
    "clear",
    "clone",
    "cloned",
    "cmp",
    "collect",
    "contains",
    "contains_key",
    "copied",
    "count",
    "drain",
    "elapsed",
    "ends_with",
    "entry",
    "enumerate",
    "eq",
    "err",
    "exists",
    "expect",
    "extend",
    "file_name",
    "filter",
    "filter_map",
    "find",
    "find_map",
    "first",
    "flat_map",
    "flatten",
    "flush",
    "fmt",
    "fold",
    "for_each",
    "get",
    "get_mut",
    "hash",
    "insert",
    "into",
    "into_inner",
    "into_iter",
    "is_empty",
    "is_err",
    "is_none",
    "is_ok",
    "is_some",
    "iter",
    "iter_mut",
    "join",
    "keys",
    "last",
    "len",
    "lines",
    "lock",
    "map",
    "map_err",
    "matches",
    "max",
    "min",
    "next",
    "ok",
    "ok_or",
    "ok_or_else",
    "or_else",
    "parent",
    "parse",
    "peek",
    "poll",
    "pop",
    "position",
    "push",
    "push_str",
    "read",
    "read_to_string",
    "recv",
    "remove",
    "replace",
    "resize",
    "retain",
    "rev",
    "send",
    "skip",
    "sort",
    "sort_by",
    "spawn",
    "split",
    "splitn",
    "starts_with",
    "stderr",
    "stdin",
    "stdout",
    "sum",
    "swap",
    "take",
    "to_owned",
    "to_string",
    "to_vec",
    "trim",
    "truncate",
    "try_from",
    "try_into",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
    "values",
    "wait",
    "with_capacity",
    "write",
    "write_all",
    "zip",
];

/// Flattens a path expression into its segments: `["crate", "repo"]` for `crate::repo`,
/// `["Router"]` for `Router::<()>`.
fn path_segments(node: Node, source: &[u8], out: &mut Vec<String>) {
    if matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier") {
        if let Some(path) = node.child_by_field_name("path") {
            path_segments(path, source, out);
        }
        if let Some(name) = node.child_by_field_name("name") {
            path_segments(name, source, out);
        }
        return;
    }
    if node.kind() == "generic_type" {
        if let Some(inner) = node.child_by_field_name("type") {
            path_segments(inner, source, out);
        }
        return;
    }
    if let Ok(text) = node.utf8_text(source) {
        out.push(text.to_string());
    }
}

/// Turns a call's qualifier segments into a module, normalizing the crate-relative
/// prefixes this adapter's `module_prefix` doesn't use (`crate::`, `self::`, `super::`)
/// and letting an imported or locally-declared leading name win over reading the whole
/// qualifier as a path — `PaymentService::charge()` names a type, not a module, and only
/// this file's `use` says where that type lives.
///
/// A qualifier that resolves to no module in this project (`std::mem::swap`, `Vec::new`)
/// deliberately yields a `Module` that matches nothing, so the linker drops the edge
/// rather than falling back to the name alone.
fn qualifier_target(segments: &[String], ctx: &FileContext) -> RefTarget {
    let Some(first) = segments.first() else {
        return RefTarget::Opaque;
    };
    let rest = || segments[1..].join("::");
    match first.as_str() {
        "crate" => RefTarget::Module(prepend_module(&ctx.crate_root, &rest())),
        "self" => RefTarget::Module(prepend_module(ctx.scope.module(), &rest())),
        "super" => {
            // Each leading `super` climbs one module: `super::super::format` from
            // `api::rows` is the crate root's `format`.
            let mut parent: Vec<&str> = ctx
                .scope
                .module()
                .split("::")
                .filter(|s| !s.is_empty())
                .collect();
            let climbs = segments.iter().take_while(|s| *s == "super").count();
            parent.truncate(parent.len().saturating_sub(climbs));
            RefTarget::Module(prepend_module(
                &parent.join("::"),
                &segments[climbs..].join("::"),
            ))
        }
        _ => match ctx.scope.qualified(first) {
            // `body::Body`, where `body` was imported from (or declared in) `base`.
            RefTarget::Module(base) if starts_uppercase(first) => RefTarget::Module(base),
            RefTarget::Module(base) => {
                let path = [
                    &[ctx.scope.original_name(first).to_string()],
                    &segments[1..],
                ]
                .concat();
                RefTarget::Module(prepend_module(&base, &path.join("::")))
            }
            _ => RefTarget::Module(segments.join("::")),
        },
    }
}

fn prepend_module(base: &str, rest: &str) -> String {
    match (base.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (false, true) => base.to_string(),
        (false, false) => format!("{base}::{rest}"),
    }
}

/// The name and target of a name found in a macro's flat token stream. There's no parse
/// tree to read here (see `scan_macro_calls`), only the tokens in front of the name: a `::`
/// run is a path qualifier, a `.` makes it a method call on the token before it, and
/// neither means a bare name.
fn macro_ref(ident: Node, from: &str, source: &[u8], ctx: &FileContext) -> (String, RefTarget) {
    let name = ident.utf8_text(source).unwrap_or_default();
    let mut segments: Vec<String> = Vec::new();
    let mut previous = ident.prev_sibling();
    while let Some(separator) = previous {
        match separator.utf8_text(source) {
            Ok("::") => {}
            Ok(".") if segments.is_empty() => {
                return separator
                    .prev_sibling()
                    .map(|receiver| macro_method_ref(receiver, name, from, source, ctx))
                    .unwrap_or_else(|| untyped_method(name));
            }
            _ => break,
        }
        let Some(segment) = separator.prev_sibling() else {
            break;
        };
        // `Query::<T>::from_request`: the tokens between the angle brackets aren't part of
        // the path.
        if segment.utf8_text(source) == Ok(">") {
            let mut opening = segment.prev_sibling();
            while let Some(token) = opening.filter(|t| t.utf8_text(source) != Ok("<")) {
                opening = token.prev_sibling();
            }
            previous = opening.and_then(|t| t.prev_sibling());
            if previous.is_some_and(|p| p.utf8_text(source) == Ok("::")) {
                continue;
            }
            break;
        }
        let Ok(text) = segment.utf8_text(source) else {
            break;
        };
        segments.push(text.to_string());
        previous = segment.prev_sibling();
    }

    if segments.is_empty() {
        return bare_ref(name, ctx);
    }
    segments.reverse();
    path_ref(&segments, name, from, ctx)
}

/// `receiver.name` inside a macro: `self.name`, `binding.name`, or `anything.field.name`.
fn macro_method_ref(
    receiver: Node,
    name: &str,
    from: &str,
    source: &[u8],
    ctx: &FileContext,
) -> (String, RefTarget) {
    let Ok(text) = receiver.utf8_text(source) else {
        return untyped_method(name);
    };
    let is_field = receiver
        .prev_sibling()
        .is_some_and(|p| p.utf8_text(source) == Ok("."));
    if text == "self" && !is_field {
        return own_member(name, from, ctx).unwrap_or_else(|| (name.to_string(), ctx.scope.own()));
    }
    let segments = if is_field {
        ctx.field_types.get(text).cloned()
    } else {
        binding_type(text, receiver, ctx)
    };
    match segments {
        Some(segments) => typed_member_ref(&segments, name, from, ctx),
        None => untyped_method(name),
    }
}

/// Walks the same item shapes as `walk`, but descends into function bodies (which `walk`
/// deliberately doesn't) to find `call_expression`s, recording each as a `RefDecl` from
/// the enclosing function. `current_fn` is `None` outside any function body, so a call
/// expression found there (e.g. in a `const` initializer) is silently unattributed
/// rather than mis-attributed.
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
            "function_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    // A function inside a function is no symbol of its own (see `walk`): what
                    // it calls, the function around it depends on.
                    let qualified = current_fn
                        .map_or_else(|| ctx.methods.path_of(child, prefix, name), str::to_string);
                    for signature in ["parameters", "return_type"] {
                        if let Some(types) = child.child_by_field_name(signature) {
                            emit_type_refs(types, source, &qualified, ctx, out);
                        }
                    }
                    if let Some(body) = child.child_by_field_name("body") {
                        collect_refs(body, source, prefix, Some(&qualified), ctx, out);
                    }
                }
            }
            "call_expression" => {
                if let (Some(from), Some(func)) =
                    (current_fn, child.child_by_field_name("function"))
                {
                    if let Some((mut to_name, to_target)) = callee_ref(func, from, source, ctx) {
                        // `Body::from(text)`: which `From` this is, the argument says.
                        let is_associated = func.kind() == "scoped_identifier"
                            && matches!(to_target, RefTarget::Module(_))
                            && !to_name.starts_with("::");
                        if let Some(argument) = child
                            .child_by_field_name("arguments")
                            .filter(|arguments| is_associated && arguments.named_child_count() == 1)
                            .and_then(|arguments| arguments.named_child(0))
                            .and_then(|a| argument_type(a, source, &ctx.value_types))
                        {
                            to_name = format!("{to_name}({argument})");
                        }
                        out.push(RefDecl {
                            from_qualified_path: from.to_string(),
                            to_name,
                            kind: EdgeKind::Calls,
                            to_target,
                        });
                    }
                }
                // A chained call hides a whole call in its callee rather than its
                // arguments: `build().charge()` calls `build` too. A path callee
                // (`ClientMessage::Ping(..)`) hides nothing but its own qualifier, which
                // the call edge above already accounts for.
                if let Some(callee) = child
                    .child_by_field_name("function")
                    .filter(|callee| !is_path_callee(*callee))
                {
                    collect_refs(callee, source, prefix, current_fn, ctx, out);
                }
                if let Some(args) = child.child_by_field_name("arguments") {
                    collect_refs(args, source, prefix, current_fn, ctx, out);
                }
            }
            "impl_item" => {
                if let (Some(type_name), Some(body)) = (
                    impl_type_name(child, source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, type_name);
                    collect_refs(body, source, &new_prefix, current_fn, ctx, out);
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    collect_refs(body, source, &new_prefix, current_fn, ctx, out);
                }
            }
            "macro_invocation" => {
                // Macro arguments (`assert!(handler.charge())`, `assert_eq!(...)`,
                // `vec![...]`) are NOT parsed into `call_expression`/`field_expression`
                // nodes — tree-sitter can't know what a macro does with its tokens, so a
                // macro's `token_tree` is a flat, unstructured token sequence. Ordinary
                // recursion here would find nothing, silently missing calls, which is
                // wrong given how common `assert!(some_call())` is in tests specifically
                // — the one place this tool most needs to see through. So macro bodies
                // get their own scan instead of the structured `call_expression` walk.
                if let Some(from) = current_fn {
                    let mut mc = child.walk();
                    for grandchild in child.children(&mut mc) {
                        if grandchild.kind() == "token_tree" {
                            scan_macro_calls(grandchild, source, from, ctx, out);
                        }
                    }
                }
            }
            // An import inside a function body names a path without using it.
            "use_declaration" => {}
            // A path used as a value rather than called: a unit variant
            // (`ClientMessage::Leave`), a variant or associated function handed on as a
            // value (`.map(ClientMessage::Ping)`), or the pattern of an `if let`/`let`.
            "scoped_identifier" => {
                if let Some(from) = current_fn {
                    emit_path_ref(child, source, from, ctx, out);
                }
            }
            // A bare name handed on as a value — `.map(render_row)`, `let f = render_row;`.
            // Only a name this file imports or declares counts: a local or parameter that
            // happens to share a function's name resolves nowhere here and is dropped.
            "identifier" if is_value_position(child) => {
                if let (Some(from), Ok(name)) = (current_fn, child.utf8_text(source)) {
                    let is_local = ctx.bindings.get(name, child.start_byte()).is_some();
                    if let ((to_name, to_target @ RefTarget::Module(_)), false) =
                        (bare_ref(name, ctx), is_local)
                    {
                        out.push(RefDecl {
                            from_qualified_path: from.to_string(),
                            to_name,
                            kind: EdgeKind::References,
                            to_target,
                        });
                    }
                }
            }
            // A struct-variant literal (`ClientMessage::Join { room }`) or pattern outside
            // a match arm (`if let ClientMessage::Join { room } = msg`). The name is a
            // `scoped_type_identifier`, not a call, so nothing else would see it; the
            // fields can still hold calls, so everything but the name is walked as usual.
            "struct_expression" | "struct_pattern" => {
                let name_field = if child.kind() == "struct_expression" {
                    "name"
                } else {
                    "type"
                };
                let name = child.child_by_field_name(name_field);
                if let (Some(from), Some(name)) = (current_fn, name) {
                    emit_type_refs(name, source, from, ctx, out);
                }
                let mut fields = child.walk();
                for field in child.children(&mut fields) {
                    if Some(field) != name {
                        collect_refs(field, source, prefix, current_fn, ctx, out);
                    }
                }
            }
            // A type named inside a body: a `let` annotation, a generic argument, a cast.
            "type_identifier" | "scoped_type_identifier" => {
                if let Some(from) = current_fn {
                    emit_type_refs(child, source, from, ctx, out);
                }
            }
            "match_pattern" => {
                // `Enum::Variant` (and `Enum::Variant(..)`) inside a match arm's pattern
                // parses as a `scoped_identifier` — its whole text is exactly the
                // `Enum::Variant` shape `Resolver`'s "last two segments" tier resolves,
                // so this needs no special-casing beyond finding those nodes. A pattern
                // has no calls to find, but the guard after it does.
                let guard = child.child_by_field_name("condition");
                if let Some(from) = current_fn {
                    let mut parts = child.walk();
                    for part in child.children(&mut parts) {
                        if Some(part) != guard {
                            emit_variant_refs(part, source, from, ctx, out);
                        }
                    }
                }
                // Walked from the pattern, not from the guard, whose own node may be the
                // call itself.
                if guard.is_some() {
                    collect_refs(child, source, prefix, current_fn, ctx, out);
                }
            }
            _ => {
                collect_refs(child, source, prefix, current_fn, ctx, out);
            }
        }
    }
}

/// Finds every `scoped_identifier` (`Enum::Variant`) within a match arm's pattern and
/// records it as a `References` edge from the enclosing function — including inside an
/// or-pattern (`Pending | Failed(_)`), which just means more than one match here. Stops
/// descending once it matches one, since a `scoped_identifier`'s own children (the two
/// `identifier`s either side of `::`) aren't further patterns to find.
fn emit_variant_refs(
    node: Node,
    source: &[u8],
    from: &str,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    // A struct-variant pattern (`ClientMessage::Join { room }`) names its variant with a
    // `scoped_type_identifier` instead — the same `Enum::Variant` text either way.
    if matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier") {
        if let Ok(text) = node.utf8_text(source) {
            // `Self::Failed` inside the enum's own `impl`.
            if let Some((to_name, to_target)) = text
                .strip_prefix("Self::")
                .and_then(|name| own_member(name, from, ctx))
            {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name,
                    kind: EdgeKind::References,
                    to_target,
                });
                return;
            }
            out.push(RefDecl {
                from_qualified_path: from.to_string(),
                to_name: text.to_string(),
                kind: EdgeKind::References,
                // An `Enum::Variant` pattern already names its own scope — that *is* the
                // evidence, and it resolves on the linker's last-two-segments tier.
                to_target: RefTarget::Unscoped,
            });
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        emit_variant_refs(child, source, from, ctx, out);
    }
}

/// Records a path that names something without calling it (`ClientMessage::Leave`,
/// `ClientMessage::Join { .. }`) as a `References` edge from the enclosing function,
/// resolved through the file's imports exactly like a call to the same path would be —
/// so `use proto::ClientMessage` ties it to that crate's enum, and a path that resolves
/// outside the project (`u32::MAX`, `std::f64::consts::PI`) drops out in the linker.
fn emit_path_ref(path: Node, source: &[u8], from: &str, ctx: &FileContext, out: &mut Vec<RefDecl>) {
    let (Some(qualifier), Some(name)) = (
        path.child_by_field_name("path"),
        path.child_by_field_name("name")
            .and_then(|n| n.utf8_text(source).ok()),
    ) else {
        return;
    };
    let (to_name, to_target) = type_qualified_ref(qualifier, name, from, source, ctx);
    out.push(RefDecl {
        from_qualified_path: from.to_string(),
        to_name,
        kind: EdgeKind::References,
        to_target,
    });
}

/// The name and target for a path whose qualifier is `qualifier` and whose last segment
/// is `name` — `store_core::Store` and `open` for `store_core::Store::open`.
///
/// When the qualifier ends in a type (an uppercase segment), the type stays with the name
/// (`Store::open`) and only the segments before it become the module. A path names a type
/// where it's visible, which isn't necessarily where it's declared: `pub use store::*;` at
/// a crate root lets `store_core::Store` reach a type indexed under `store_core`'s `store`
/// module, so reading `Store` as a module segment would demand a module run the
/// declaration's path doesn't have. The linker matches a type-qualified name anywhere under
/// its module (see `Resolver::in_module`), which keeps the type as evidence without
/// requiring it to sit directly in the module the path spells out.
fn type_qualified_ref(
    qualifier: Node,
    name: &str,
    from: &str,
    source: &[u8],
    ctx: &FileContext,
) -> (String, RefTarget) {
    let mut segments = Vec::new();
    path_segments(qualifier, source, &mut segments);
    path_ref(&segments, name, from, ctx)
}

/// `type_qualified_ref` for a qualifier already split into segments.
fn path_ref(segments: &[String], name: &str, from: &str, ctx: &FileContext) -> (String, RefTarget) {
    match segments {
        [only] if only == "Self" => {
            own_member(name, from, ctx).unwrap_or_else(|| (name.to_string(), RefTarget::Opaque))
        }
        [type_name] if starts_uppercase(type_name) => {
            let original = ctx.scope.original_name(type_name);
            let member = format!("{original}::{name}");
            match type_target(type_name, ctx) {
                Some(target) => (member, target),
                None if STD_TYPES.contains(&type_name.as_str()) => (member, RefTarget::Builtin),
                None => (member, RefTarget::Opaque),
            }
        }
        [module @ .., type_name] if !module.is_empty() && starts_uppercase(type_name) => (
            format!("{type_name}::{name}"),
            qualifier_target(module, ctx),
        ),
        _ => (format!("::{name}"), qualifier_target(segments, ctx)),
    }
}

/// Records every type a signature or type expression names as a `References` edge from
/// `from` — so a function that only takes an imported struct as a parameter still depends
/// on the file declaring it. Only a name an import or a same-file declaration stands
/// behind counts: `String`, `Vec` or a generic parameter `T` resolves nowhere in this
/// file, and matching those by name alone would tie every signature to any project type
/// that happens to share the name.
fn emit_type_refs(
    node: Node,
    source: &[u8],
    from: &str,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    match node.kind() {
        "type_identifier" => {
            let Ok(name) = node.utf8_text(source) else {
                return;
            };
            if let (to_name, to_target @ RefTarget::Module(_)) = bare_ref(name, ctx) {
                out.push(RefDecl {
                    from_qualified_path: from.to_string(),
                    to_name,
                    kind: EdgeKind::References,
                    to_target,
                });
            }
        }
        "scoped_type_identifier" => emit_path_ref(node, source, from, ctx, out),
        _ => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                emit_type_refs(child, source, from, ctx, out);
            }
        }
    }
}

/// Whether an identifier stands where a value is passed on rather than bound or
/// dereferenced: a call argument, or the initializer of a `let`. A receiver (`ids.iter()`)
/// or a pattern (`let ids = ..`) names a local, never the function a signature change
/// would break.
fn is_value_position(identifier: Node) -> bool {
    let Some(parent) = identifier.parent() else {
        return false;
    };
    match parent.kind() {
        "arguments" => true,
        "let_declaration" => parent
            .child_by_field_name("value")
            .is_some_and(|value| value == identifier),
        _ => false,
    }
}

/// Whether a call's callee is a plain path (`Type::method`, `module::func::<T>`), which
/// holds no nested call for `collect_refs` to find.
fn is_path_callee(callee: Node) -> bool {
    match callee.kind() {
        "scoped_identifier" => true,
        "generic_function" => callee
            .child_by_field_name("function")
            .is_some_and(|inner| inner.kind() == "scoped_identifier"),
        _ => false,
    }
}

/// Scans a macro's flat token sequence for `name(` / `name.method(` shapes: any
/// identifier-like token immediately followed (as its next sibling) by a
/// parenthesized `token_tree` is treated as a call to that name. Recurses into nested
/// token trees (nested macro/call arguments) to catch calls at any depth.
fn scan_macro_calls(
    node: Node,
    source: &[u8],
    from: &str,
    ctx: &FileContext,
    out: &mut Vec<RefDecl>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "identifier" {
            if let Some(reference) = macro_value_ref(child, source, from, ctx) {
                out.push(reference);
            }
        }
        if matches!(child.kind(), "identifier" | "field_identifier") {
            if let Some(sibling) = child.next_sibling() {
                if sibling.kind() == "token_tree"
                    && sibling.child(0).is_some_and(|c| c.kind() == "(")
                {
                    let (to_name, to_target) = macro_ref(child, from, source, ctx);
                    out.push(RefDecl {
                        from_qualified_path: from.to_string(),
                        to_name,
                        kind: EdgeKind::Calls,
                        to_target,
                    });
                }
            }
        }
        scan_macro_calls(child, source, from, ctx, out);
    }
}

/// A name inside a macro's flat tokens that is handed on as a value rather than called —
/// `format!("{:?}", ids.map(format::render_row))`. The last segment of a `::` path counts
/// whatever it resolves to (the qualifier is the evidence, as with a call); a bare name
/// counts only when this file imports or declares it, since a macro's tokens are full of
/// locals. A name followed by `(` is a call (`scan_macro_calls` has it), one followed by
/// `::` or `!` is a qualifier or a macro, and one after `.` is a field or method.
fn macro_value_ref(ident: Node, source: &[u8], from: &str, ctx: &FileContext) -> Option<RefDecl> {
    let name = ident.utf8_text(source).ok()?;
    if ctx.bindings.get(name, ident.start_byte()).is_some() {
        return None;
    }
    if let Some(next) = ident.next_sibling() {
        let opens_call =
            next.kind() == "token_tree" && next.child(0).is_some_and(|c| c.kind() == "(");
        if opens_call || matches!(next.utf8_text(source), Ok("::" | "!")) {
            return None;
        }
    }
    let after_path = match ident.prev_sibling().map(|p| p.utf8_text(source)) {
        Some(Ok(".")) => return None,
        Some(Ok("::")) => true,
        _ => false,
    };
    let (to_name, to_target) = macro_ref(ident, from, source, ctx);
    if !after_path && !matches!(to_target, RefTarget::Module(_)) {
        return None;
    }
    Some(RefDecl {
        from_qualified_path: from.to_string(),
        to_name,
        kind: EdgeKind::References,
        to_target,
    })
}

const HTTP_VERBS: &[&str] = &["get", "post", "put", "delete", "patch", "head", "options"];

/// Strips the surrounding quotes from a Rust string literal's raw source text. Doesn't
/// handle escape sequences — route paths and SQL in practice don't need them.
fn string_literal_text(node: Node, source: &[u8]) -> Option<String> {
    if node.kind() != "string_literal" {
        return None;
    }
    let text = node.utf8_text(source).ok()?;
    Some(text.trim_matches('"').to_string())
}

fn first_string_literal(node: Node, source: &[u8]) -> Option<String> {
    if let Some(text) = string_literal_text(node, source) {
        return Some(text);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(text) = first_string_literal(child, source) {
            return Some(text);
        }
    }
    None
}

/// A `.route(path, verb(handler))` axum registration call, if `call` is one: the HTTP
/// verb (uppercased) and path from the first two arguments, plus the handler's bare name
/// from the verb call's own argument.
fn axum_route_call(call: Node, source: &[u8]) -> Option<(String, String, String)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "field_expression" {
        return None;
    }
    let field = field_text(function, "field", source)?;
    if field != "route" {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let path_arg = arguments.named_child(0)?;
    let path = string_literal_text(path_arg, source)?;

    let verb_call = arguments.named_child(1)?;
    if verb_call.kind() != "call_expression" {
        return None;
    }
    // `post(..)` or the same verb through its path, `axum::routing::post(..)`.
    let verb_fn = verb_call.child_by_field_name("function")?;
    let verb = last_identifier_text(verb_fn, source)?.to_lowercase();
    if !HTTP_VERBS.contains(&verb.as_str()) {
        return None;
    }
    let verb_args = verb_call.child_by_field_name("arguments")?;
    let handler_arg = verb_args.named_child(0)?;
    let handler = last_identifier_text(handler_arg, source)?.to_string();

    Some((verb.to_uppercase(), path, handler))
}

fn extract_table_refs(sql: &str) -> Vec<(String, ContractRole)> {
    let tokens: Vec<&str> = sql
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        let role = match tokens[i].to_uppercase().as_str() {
            "FROM" | "JOIN" => Some(ContractRole::Reads),
            "INTO" | "UPDATE" => Some(ContractRole::Writes),
            _ => None,
        };
        if let Some(role) = role {
            if let Some(table) = tokens.get(i + 1) {
                out.push((table.to_string(), role));
            }
        }
    }
    out
}

/// What `collect_contracts` reads besides the tree: the detector settings, and the
/// qualified path of every free function this file declares (see `collect_free_fns`).
struct ContractScope<'a> {
    config: &'a DetectorConfig,
    free_fns: &'a HashSet<String>,
    methods: &'a Methods<'a>,
}

/// Records the qualified path of every free function in the file — module-level, inside
/// any inline `mod`, but not an `impl` method or a function nested in another's body.
/// A route's handler named by a bare identifier is one of these when the router sits
/// beside it, and naming it by that path keeps the route off every same-named method
/// elsewhere (`post(search)` vs. a dozen `Store::search`s).
fn collect_free_fns(node: Node, source: &[u8], prefix: &str, out: &mut HashSet<String>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    out.insert(join_path(prefix, name));
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    collect_free_fns(body, source, &join_path(prefix, name), out);
                }
            }
            _ => {}
        }
    }
}

/// Walks the same item shapes as `collect_refs`, looking for contract relationships:
/// axum route registrations (API), event struct construction and typed parameters
/// (EVENTS), and `sqlx` query macros (DATABASE). Each candidate is emitted regardless of
/// whether it turns out to be real — e.g. every typed function parameter is offered as a
/// possible event consumer — and the linker's exact-match-only contract resolution is
/// what actually filters out the ones that aren't, so this adapter doesn't need to know
/// in advance which type names are events.
fn collect_contracts(
    node: Node,
    source: &[u8],
    prefix: &str,
    current_fn: Option<&str>,
    scope: &ContractScope,
    out: &mut Vec<ContractRef>,
) {
    let config = scope.config;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_item" => {
                if let Some(name) = field_text(child, "name", source) {
                    let qualified = scope.methods.path_of(child, prefix, name);
                    if let Some(params) = child.child_by_field_name("parameters") {
                        collect_param_events(params, source, &qualified, out);
                    }
                    if let Some(body) = child.child_by_field_name("body") {
                        collect_contracts(body, source, prefix, Some(&qualified), scope, out);
                    }
                }
            }
            "call_expression" => {
                if config.api_frameworks.iter().any(|f| f == "axum") {
                    if let Some((verb, path, handler)) = axum_route_call(child, source) {
                        let local = join_path(prefix, &handler);
                        out.push(ContractRef {
                            contract_kind: ContractKind::ApiRoute,
                            contract_id: format!("{verb} {path}"),
                            symbol_name: if scope.free_fns.contains(&local) {
                                local
                            } else {
                                handler
                            },
                            role: ContractRole::Produces,
                        });
                    }
                }
                // The callee holds the rest of a method chain: in
                // `Router::new().route(a).route(b).with_state(s)` every `.route` but the
                // outermost call sits inside the next call's `function` field.
                if let Some(function) = child.child_by_field_name("function") {
                    collect_contracts(function, source, prefix, current_fn, scope, out);
                }
                if let Some(args) = child.child_by_field_name("arguments") {
                    collect_contracts(args, source, prefix, current_fn, scope, out);
                }
            }
            "struct_expression" => {
                if let Some(from) = current_fn {
                    if let Some(name_node) = child.child_by_field_name("name") {
                        if let Some(name) = last_identifier_text(name_node, source) {
                            out.push(ContractRef {
                                contract_kind: ContractKind::Event,
                                contract_id: name.to_string(),
                                symbol_name: from.to_string(),
                                role: ContractRole::Produces,
                            });
                        }
                    }
                }
            }
            "macro_invocation" => {
                if let (Some(from), Some(macro_path)) =
                    (current_fn, field_text(child, "macro", source))
                {
                    let macro_name = macro_path.rsplit("::").next().unwrap_or(macro_path);
                    if config.database_macros.iter().any(|m| m == macro_name) {
                        if let Some(sql) = first_string_literal(child, source) {
                            for (table, role) in extract_table_refs(&sql) {
                                out.push(ContractRef {
                                    contract_kind: ContractKind::Table,
                                    contract_id: table,
                                    symbol_name: from.to_string(),
                                    role,
                                });
                            }
                        }
                    }
                }
            }
            "impl_item" => {
                if let (Some(type_name), Some(body)) = (
                    impl_type_name(child, source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, type_name);
                    collect_contracts(body, source, &new_prefix, current_fn, scope, out);
                }
            }
            "mod_item" => {
                if let (Some(name), Some(body)) = (
                    field_text(child, "name", source),
                    child.child_by_field_name("body"),
                ) {
                    let new_prefix = join_path(prefix, name);
                    collect_contracts(body, source, &new_prefix, current_fn, scope, out);
                }
            }
            _ => {
                collect_contracts(child, source, prefix, current_fn, scope, out);
            }
        }
    }
}

/// Offers every typed parameter of a function as a possible event consumer — see
/// `collect_contracts`' doc comment for why over-offering is safe.
fn collect_param_events(
    parameters: Node,
    source: &[u8],
    qualified_fn: &str,
    out: &mut Vec<ContractRef>,
) {
    let mut cursor = parameters.walk();
    for param in parameters.named_children(&mut cursor) {
        if param.kind() != "parameter" {
            continue;
        }
        let Some(type_node) = param.child_by_field_name("type") else {
            continue;
        };
        let Some(name) = last_identifier_text(type_node, source) else {
            continue;
        };
        out.push(ContractRef {
            contract_kind: ContractKind::Event,
            contract_id: name.to_string(),
            symbol_name: qualified_fn.to_string(),
            role: ContractRole::Consumes,
        });
    }
}
