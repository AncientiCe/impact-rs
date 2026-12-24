//! A Swift `LanguageAdapter`: types, protocols, functions, initializers, and the properties that run
//! code (`extract_symbols`), and what they call, read and hand on (`extract_references`, see
//! `references`). No contract detection: `extract_contract_refs` always returns nothing.
//!
//! `import` names a whole module, never a symbol, and everything a module declares is in
//! sight throughout it, so which file a name is declared in is for the linker to find (see
//! `impact_core::visible`).
//!
//! Tests are recognized by XCTest's convention, a `test`-prefixed method of a class that
//! inherits `XCTestCase` (the prefix alone would be too ordinary a word), and by Swift
//! Testing's `@Test`.

mod references;
mod values;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use impact_core::{
    ContractRef, FileAst, LanguageAdapter, MethodShape, Mode, NodeKind, ParameterShape, RefDecl,
    SymbolDecl, MODULE_SCOPE,
};
use tree_sitter::Node;

#[derive(Default)]
pub struct SwiftAdapter;

impl SwiftAdapter {
    fn language() -> tree_sitter::Language {
        tree_sitter_swift::LANGUAGE.into()
    }
}

impl LanguageAdapter for SwiftAdapter {
    fn language_id(&self) -> &'static str {
        "swift"
    }

    fn file_globs(&self) -> &[&str] {
        &["**/*.swift"]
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
        // What the statements of a `main.swift` belong to, and those the parser lost the
        // function around.
        let module = SymbolDecl {
            kind: NodeKind::Module,
            qualified_path: module_scope(&ast.path),
            line: 1,
            end_line: 1,
            is_test: false,
            is_generated: false,
            is_default_export: false,
            is_abstract: false,
            method: None,
        };
        let mut outline = outline(ast);
        // A type is where it is declared, not where the same file adds to it.
        let whole: HashSet<String> = outline
            .iter()
            .filter(|d| d.kind == NodeKind::Type && !is_extension(d.node))
            .map(|d| d.path.clone())
            .collect();
        outline.retain(|d| !is_extension(d.node) || !whole.contains(&d.path));
        let declared = outline.into_iter().map(|declared| SymbolDecl {
            kind: declared.kind,
            qualified_path: declared.path,
            line: declared.node.start_position().row + 1,
            end_line: declared.node.end_position().row + 1,
            is_test: declared.is_test,
            is_generated: false,
            is_default_export: false,
            is_abstract: false,
            method: Some(MethodShape {
                signature: None,
                is_partial: is_extension(declared.node),
                is_local: is_private(declared.node, &ast.source),
                owner: declared.owner,
                mode: mode(declared.node),
                takes: declared
                    .takes
                    .map(|t| t.into_iter().map(|p| p.shape).collect()),
            }),
        });
        let mut found: Vec<SymbolDecl> = std::iter::once(module).chain(declared).collect();
        held(
            ast.tree.root_node(),
            &module_prefix(&ast.path),
            None,
            &ast.source,
            &mut found,
        );
        found
    }

    fn extract_references(&self, ast: &FileAst) -> Vec<RefDecl> {
        references::extract(ast, &outline(ast))
    }

    fn extract_contract_refs(&self, _ast: &FileAst) -> Vec<ContractRef> {
        Vec::new()
    }
}

/// The properties of a type that only hold a value, and the cases of an enum.
fn held(
    around: Node,
    prefix: &str,
    owner: Option<&str>,
    source: &str,
    found: &mut Vec<SymbolDecl>,
) {
    for node in named_children(around) {
        let mut cursor = node.walk();
        let names: Vec<Node> = match node.kind() {
            "class_declaration" => {
                let name = declared_name(node, source);
                if let (Some(name), Some(body)) = (name, node.child_by_field_name("body")) {
                    let path = join_path(prefix, &name.replace('.', "::"));
                    held(body, &path, Some(last_name(name)), source, found);
                }
                continue;
            }
            "ERROR" => {
                held(node, prefix, owner, source, found);
                continue;
            }
            "enum_entry" => node.children_by_field_name("name", &mut cursor).collect(),
            "property_declaration" if !runs_code(node) => node
                .children_by_field_name("name", &mut cursor)
                .flat_map(identifiers)
                .collect(),
            _ => continue,
        };
        let Some(owner) = owner else {
            continue;
        };
        found.extend(names.into_iter().map(|name| SymbolDecl {
            kind: NodeKind::Value,
            qualified_path: join_path(prefix, text(name, source)),
            line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
            is_test: false,
            is_generated: false,
            is_default_export: false,
            is_abstract: false,
            method: Some(MethodShape {
                is_local: is_private(node, source),
                owner: Some(owner.to_string()),
                ..MethodShape::default()
            }),
        }));
    }
}

/// Something a file declares, outside any function.
struct Declared<'t> {
    node: Node<'t>,
    kind: NodeKind,
    path: String,
    /// The type it is a member of.
    owner: Option<String>,
    /// What a function takes.
    takes: Option<Vec<Parameter<'t>>>,
    is_test: bool,
}

struct Parameter<'t> {
    shape: ParameterShape,
    /// What the function itself calls it.
    name: &'t str,
    /// Its type.
    of: Option<Node<'t>>,
    type_name: String,
}

/// Every declaration of a file that is indexed.
fn outline(ast: &FileAst) -> Vec<Declared<'_>> {
    let mut outline = Outline {
        source: &ast.source,
        found: Vec::new(),
    };
    let prefix = module_prefix(&ast.path);
    outline.declarations(ast.tree.root_node(), &prefix, None, false);
    let mut found = outline.found;
    tell_overloads_apart(&mut found);
    found
}

struct Outline<'t> {
    source: &'t str,
    found: Vec<Declared<'t>>,
}

impl<'t> Outline<'t> {
    /// `is_test_case` is whether the type around them inherits `XCTestCase`.
    fn declarations(
        &mut self,
        around: Node<'t>,
        prefix: &str,
        owner: Option<&str>,
        is_test_case: bool,
    ) {
        for node in named_children(around) {
            let mut add = |kind: NodeKind, name: &str, takes: Option<Vec<Parameter<'t>>>| {
                let is_named_test = is_test_case && name.starts_with("test");
                self.found.push(Declared {
                    node,
                    kind,
                    path: join_path(prefix, name),
                    owner: owner.map(str::to_string),
                    is_test: takes.is_some()
                        && (is_named_test || has_test_attribute(node, self.source)),
                    takes,
                });
            };
            match node.kind() {
                "function_declaration" => {
                    if let Some(name) = declared_name(node, self.source) {
                        let takes = parameters(node, self.source);
                        add(NodeKind::Function, name, Some(takes));
                    }
                }
                "init_declaration" => {
                    let takes = parameters(node, self.source);
                    add(NodeKind::Function, "init", Some(takes));
                }
                "deinit_declaration" => add(NodeKind::Function, "deinit", Some(Vec::new())),
                "subscript_declaration" => {
                    let takes = parameters(node, self.source);
                    add(NodeKind::Function, "subscript", Some(takes));
                }
                "class_declaration" => {
                    let Some(name) = declared_name(node, self.source) else {
                        continue;
                    };
                    let path = name.replace('.', "::");
                    add(NodeKind::Type, &path, None);
                    if let Some(body) = node.child_by_field_name("body") {
                        let is_test_case = supertypes(node, self.source).contains(&"XCTestCase");
                        let own = last_name(name);
                        self.declarations(body, &join_path(prefix, &path), Some(own), is_test_case);
                    }
                }
                "protocol_declaration" => {
                    if let Some(name) = declared_name(node, self.source) {
                        add(NodeKind::Trait, name, None);
                    }
                }
                "property_declaration" if runs_code(node) => {
                    if let Some(name) = declared_name(node, self.source) {
                        add(NodeKind::Field, name, None);
                    }
                }
                // A declaration the parser stumbled over still has the ones after it.
                "ERROR" => self.declarations(node, prefix, owner, is_test_case),
                _ => {}
            }
        }
    }
}

/// Swift lets functions share a name when a call tells them apart. Each gets what it is
/// called with behind its name, `index[(of:in:)]`, and the types too where that isn't enough.
fn tell_overloads_apart(found: &mut [Declared]) {
    let labels = |p: &Parameter| format!("{}:", p.shape.label);
    let types = |p: &Parameter| format!("{}: {}", p.shape.label, p.type_name);
    // What each is called with, without the types, with them, and with whether it is
    // asynchronous.
    let taken: Vec<[Option<String>; 3]> = found
        .iter()
        .map(|d| {
            let typed = taken(d, types, ", ");
            let whole = typed.as_ref().map(|typed| match mode(d.node) {
                Mode::Async => format!("{typed} async"),
                _ => typed.clone(),
            });
            [taken(d, labels, ""), typed, whole]
        })
        .collect();
    let mut signatures: HashMap<&str, Vec<&[Option<String>; 3]>> = HashMap::new();
    for (declared, own) in found.iter().zip(&taken) {
        let shared = signatures.entry(&declared.path).or_default();
        // The same function can be written once for each platform.
        if !shared.contains(&own) {
            shared.push(own);
        }
    }
    let paths: Vec<Option<String>> = found
        .iter()
        .zip(&taken)
        .map(|(declared, own)| {
            let shared = signatures.get(declared.path.as_str())?;
            if shared.len() < 2 {
                return None;
            }
            let is_alone = |form: &usize| {
                let same = shared.iter().filter(|other| other[*form] == own[*form]);
                same.count() == 1
            };
            let form = (0..own.len()).find(is_alone).unwrap_or(own.len() - 1);
            let taken = own[form].as_ref()?;
            Some(format!("{}[{taken}]", declared.path))
        })
        .collect();
    for (declared, path) in found.iter_mut().zip(paths) {
        if let Some(path) = path {
            declared.path = path;
        }
    }
}

fn taken(of: &Declared, show: impl Fn(&Parameter) -> String, between: &str) -> Option<String> {
    let shown: Vec<String> = of.takes.as_ref()?.iter().map(show).collect();
    Some(format!("({})", shown.join(between)))
}

/// The parameters of a function. The grammar puts a default value behind its parameter,
/// not in it.
fn parameters<'t>(function: Node<'t>, source: &'t str) -> Vec<Parameter<'t>> {
    let mut found: Vec<Parameter> = Vec::new();
    let mut cursor = function.walk();
    let is_subscript = function.kind() == "subscript_declaration";
    for child in function.children(&mut cursor) {
        // Not by the grammar's name for a default value, which it can fail to read.
        if text(child, source).starts_with('=') {
            if let Some(parameter) = found.last_mut() {
                parameter.shape.is_optional = Some(true);
            }
        }
        if child.kind() != "parameter" {
            continue;
        }
        let names: Vec<Node> = named_children(child)
            .into_iter()
            .filter(|c| c.kind() == "simple_identifier")
            .collect();
        let Some(label) = names.first() else {
            continue;
        };
        let label = match is_subscript && names.len() == 1 {
            true => "_",
            false => text(*label, source),
        };
        let of = named_children(child)
            .into_iter()
            .rfind(|c| c.kind() != "simple_identifier");
        let type_name = of
            .map(|c| text(c, source).split_whitespace().collect::<Vec<_>>())
            .unwrap_or_default();
        let is_variadic = text(child, source).trim_end().ends_with("...")
            || child.next_sibling().is_some_and(|n| n.kind() == "...");
        found.push(Parameter {
            shape: ParameterShape {
                label: label.trim_matches('`').to_string(),
                is_optional: Some(false),
                is_variadic,
                is_function: holds_function(child),
                is_async: is_asynchronous(child, source),
            },
            name: names.last().map_or("", |name| text(*name, source)),
            of,
            // `::` separates the parts of a path.
            type_name: type_name.join(" ").replace("::", "."),
        });
    }
    found
}

/// Whether a property does more than hold a value: it is computed, watched, or set to what a
/// call gives. Only those are indexed.
fn runs_code(property: Node) -> bool {
    named_children(property).into_iter().any(|child| {
        matches!(child.kind(), "computed_property" | "willset_didset_block") || contains_call(child)
    })
}

/// Whether a function's declaration says `async`, which the grammar has no name for.
fn mode(function: Node) -> Mode {
    let mut cursor = function.walk();
    let is_async = function
        .children(&mut cursor)
        .any(|child| child.kind() == "async");
    match is_async {
        true => Mode::Async,
        false => Mode::Plain,
    }
}

/// Whether a parameter takes an asynchronous function: `(Row) async -> Void`.
fn is_asynchronous(parameter: Node, source: &str) -> bool {
    let written = text(parameter, source).split("->").next();
    let words = written.unwrap_or_default().split_whitespace();
    holds_function(parameter) && words.skip(1).any(|word| word == "async")
}

fn holds_function(node: Node) -> bool {
    node.kind() == "function_type" || named_children(node).into_iter().any(holds_function)
}

fn contains_call(node: Node) -> bool {
    is_call(node) || named_children(node).into_iter().any(contains_call)
}

/// Whether Swift Testing runs this: `@Test("a title") func adds()`.
fn has_test_attribute(declaration: Node, source: &str) -> bool {
    child_of_kind(declaration, "modifiers")
        .map(named_children)
        .into_iter()
        .flatten()
        .filter(|m| m.kind() == "attribute")
        .filter_map(|m| child_of_kind(m, "user_type"))
        .any(|name| matches!(text(name, source), "Test" | "Testing.Test"))
}

fn is_private(declaration: Node, source: &str) -> bool {
    child_of_kind(declaration, "modifiers")
        .map(named_children)
        .into_iter()
        .flatten()
        .any(|m| matches!(text(m, source), "private" | "fileprivate"))
}

/// `extension Cart`, which the grammar takes for a class of that name.
fn is_extension(declaration: Node) -> bool {
    declaration.kind() == "class_declaration"
        && declaration
            .child_by_field_name("declaration_kind")
            .is_some_and(|k| k.kind() == "extension")
}

/// Whether it is a call, and not a subscript, which the grammar gives the same shape.
fn is_call(node: Node) -> bool {
    match node.kind() {
        "constructor_expression" => true,
        "call_expression" => !child_of_kind(node, "call_suffix")
            .and_then(|suffix| child_of_kind(suffix, "value_arguments"))
            .and_then(|arguments| arguments.child(0))
            .is_some_and(|first| first.kind() == "["),
        _ => false,
    }
}

/// The name of a type, `Outer.Inner` in `extension Outer.Inner<Int>`, of a function, or of
/// the first thing a property declares.
fn declared_name<'a>(declaration: Node, source: &'a str) -> Option<&'a str> {
    let name = declaration.child_by_field_name("name")?;
    let name = match name.kind() {
        "pattern" => first_identifier(name)?,
        _ => name,
    };
    let written = text(name, source);
    let written = written.split('<').next().filter(|w| !w.is_empty());
    Some(written.unwrap_or(text(name, source)).trim())
}

fn first_identifier(node: Node) -> Option<Node> {
    if node.kind() == "simple_identifier" {
        return Some(node);
    }
    named_children(node).into_iter().find_map(first_identifier)
}

/// Every name a pattern binds: `(x, y)`.
fn identifiers(pattern: Node) -> Vec<Node> {
    if pattern.kind() == "simple_identifier" {
        return vec![pattern];
    }
    let parts = named_children(pattern).into_iter();
    parts.flat_map(identifiers).collect()
}

/// The classes and protocols a type's declaration names, each by its last name.
fn supertypes<'a>(declaration: Node, source: &'a str) -> Vec<&'a str> {
    named_children(declaration)
        .into_iter()
        .filter(|c| c.kind() == "inheritance_specifier")
        .filter_map(|c| c.child_by_field_name("inherits_from"))
        .map(|c| last_name(text(c, source)))
        .collect()
}

/// `Inner` in `Outer.Inner<Int>`.
fn last_name(written: &str) -> &str {
    let name = written.split('<').next().unwrap_or(written);
    name.rsplit('.').next().unwrap_or(name).trim()
}

/// Derives a module path from a file path relative to the project root, e.g.
/// `Sources/Payment/Service.swift` -> `Sources::Payment::Service`. Doesn't follow Swift
/// Package Manager's targets.
fn module_prefix(rel_path: &str) -> String {
    let path = rel_path.strip_suffix(".swift").unwrap_or(rel_path);
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    segments.join("::")
}

fn module_scope(rel_path: &str) -> String {
    join_path(&module_prefix(rel_path), MODULE_SCOPE)
}

fn join_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}::{name}")
    }
}

fn text<'a>(node: Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or_default()
}

fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .filter(|c| !matches!(c.kind(), "comment" | "multiline_comment"))
        .collect();
    found
}

fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    named_children(node).into_iter().find(|c| c.kind() == kind)
}
