//! A Kotlin `LanguageAdapter` (Java is explicitly out of scope): types, functions and the
//! properties that run code (`extract_symbols`), and what every file declares and uses
//! (`extract_references`, see `references`). No contract detection: `extract_contract_refs`
//! always returns nothing.
//!
//! What a Kotlin call means depends on types declared in other files, so this only writes
//! each file down. `impact_core::typed` puts the files together.
//!
//! The grammar gives most parts of a declaration no field name, so they are found by their
//! kind and their place instead.
//!
//! Tests are recognized by an annotation whose last segment is `Test`, as JUnit's and
//! `kotlin.test`'s are.

mod references;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use impact_core::typed::DeclarationKind;
use impact_core::{
    ContractRef, FileAst, LanguageAdapter, MethodShape, NodeKind, RefDecl, SymbolDecl,
};
use tree_sitter::Node;

#[derive(Default)]
pub struct KotlinAdapter;

impl KotlinAdapter {
    fn language() -> tree_sitter::Language {
        tree_sitter_kotlin_ng::LANGUAGE.into()
    }
}

impl LanguageAdapter for KotlinAdapter {
    fn language_id(&self) -> &'static str {
        "kotlin"
    }

    fn file_globs(&self) -> &[&str] {
        &["**/*.kt"]
    }

    fn parse_file(&self, path: &Path, source: &str) -> anyhow::Result<FileAst> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&Self::language())?;
        let tree = parser
            .parse(
                with_plain_strings(&with_plain_conditions(&without_context_parameters(source)))
                    .as_ref(),
                None,
            )
            .ok_or_else(|| anyhow::anyhow!("tree-sitter failed to parse {}", path.display()))?;
        Ok(FileAst {
            path: path.to_string_lossy().replace('\\', "/"),
            source: source.to_string(),
            tree,
        })
    }

    fn extract_symbols(&self, ast: &FileAst) -> Vec<SymbolDecl> {
        outline(ast)
            .into_iter()
            .filter_map(|declared| {
                let kind = declared.symbol?;
                Some(SymbolDecl {
                    kind,
                    qualified_path: declared.path,
                    line: declared.node.start_position().row + 1,
                    end_line: declared.node.end_position().row + 1,
                    is_test: kind == NodeKind::Function
                        && has_test_annotation(declared.node, ast.source.as_bytes()),
                    is_generated: false,
                    is_default_export: false,
                    is_abstract: false,
                    method: declared.is_variant.then_some(MethodShape::default()),
                })
            })
            .collect()
    }

    fn extract_references(&self, ast: &FileAst) -> Vec<RefDecl> {
        references::extract(ast, &outline(ast))
    }

    fn extract_contract_refs(&self, _ast: &FileAst) -> Vec<ContractRef> {
        Vec::new()
    }
}

/// `source` with each `context(session: Session)` in front of a declaration blanked out,
/// which the grammar doesn't know and loses the declarations around it over. Everything
/// else stays where it is.
fn without_context_parameters(source: &str) -> Cow<'_, str> {
    const DECLARATIONS: &[&str] = &[
        "@",
        "abstract",
        "class",
        "fun",
        "infix",
        "inline",
        "internal",
        "open",
        "operator",
        "override",
        "private",
        "protected",
        "public",
        "suspend",
        "tailrec",
        "val",
        "var",
    ];
    let mut hidden = Vec::new();
    let mut at = 0;
    for line in source.split_inclusive('\n') {
        let start = at + line.len() - line.trim_start().len();
        at += line.len();
        if !line.trim_start().starts_with("context(") {
            continue;
        }
        let mut depth = 0;
        let end = source[start..].find(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            c == ')' && depth == 0
        });
        let Some(end) = end.map(|end| start + end + 1) else {
            continue;
        };
        let behind = source[end..].trim_start();
        if DECLARATIONS.iter().any(|word| behind.starts_with(word)) {
            hidden.push(start..end);
        }
    }
    if hidden.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut shown = String::with_capacity(source.len());
    let mut from = 0;
    for range in hidden {
        shown.push_str(&source[from..range.start]);
        let blank = source[range.clone()].bytes();
        shown.extend(blank.map(|b| if b == b'\n' { '\n' } else { ' ' }));
        from = range.end;
    }
    shown.push_str(&source[from..]);
    Cow::Owned(shown)
}

/// `source` with the guards of a `when` written as one more condition, which the grammar
/// knows: `is Box if full ->` as `is Box ,  full ->`, and `else if full ->` as `full ->`.
/// Everything else stays where it is.
fn with_plain_conditions(source: &str) -> Cow<'_, str> {
    let mut shown: Option<String> = None;
    for (at, _) in source
        .match_indices("if ")
        .chain(source.match_indices("if("))
    {
        let before = source[..at].trim_end();
        let line = source[..at].rsplit('\n').next().unwrap_or("");
        let is_code = !line.contains("//") && line.matches('"').count().is_multiple_of(2);
        // Behind a type or a value, where no `if` can begin.
        let is_behind = before.ends_with(|c: char| {
            c.is_alphanumeric() || matches!(c, '_' | ')' | ']' | '>' | '?' | '"' | '\'')
        }) && !before.ends_with("->")
            && !source[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
        if !is_code || !is_behind || !is_guard(&source[at + 2..]) {
            continue;
        }
        let shown = shown.get_or_insert_with(|| source.to_string());
        let start = before.strip_suffix("else").map(str::len);
        match start {
            Some(start)
                if !before[..start].ends_with(|c: char| c.is_alphanumeric() || c == '_') =>
            {
                let blank: String = source[start..at + 2]
                    .chars()
                    .map(|c| if c == '\n' { '\n' } else { ' ' })
                    .collect();
                shown.replace_range(start..at + 2, &blank);
            }
            _ => shown.replace_range(at..at + 2, ", "),
        }
    }
    shown.map_or(Cow::Borrowed(source), Cow::Owned)
}

/// Whether the condition `behind` starts with leads straight to a `->`.
fn is_guard(behind: &str) -> bool {
    let mut depth = 0;
    let mut in_string = false;
    let mut last = ' ';
    for (at, c) in behind.char_indices() {
        match c {
            '"' if last != '\\' => in_string = !in_string,
            _ if in_string => {}
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return false,
            ')' | ']' | '}' => depth -= 1,
            '>' if depth == 0 && last == '-' => {
                return !behind[..at].split_whitespace().any(|word| word == "else");
            }
            ';' if depth == 0 => return false,
            '\n' if depth == 0 => {
                let goes_on = ["&&", "||", "->"];
                let next = behind[at..].trim_start();
                let so_far = behind[..at].trim_end();
                if !goes_on
                    .iter()
                    .any(|o| so_far.ends_with(o) || next.starts_with(o))
                {
                    return false;
                }
            }
            _ => {}
        }
        last = c;
    }
    false
}

/// `source` with every `$$"..."` turned into the plain string that means the same, which is
/// the only kind the grammar knows. Everything else stays where it is.
fn with_plain_strings(source: &str) -> Cow<'_, str> {
    let dollars = |from: usize| source[from..].bytes().take_while(|b| *b == b'$').count();
    let mut hidden = Vec::new();
    let mut at = 0;
    while let Some(found) = source[at..].find("$$") {
        let start = at + found;
        let count = dollars(start);
        at = start + count;
        let rest = &source[at..];
        let quote = match (rest.starts_with("\"\"\""), rest.starts_with('"')) {
            (true, _) => "\"\"\"",
            (false, true) => "\"",
            _ => continue,
        };
        hidden.extend(start..at);
        at += quote.len();
        while at < source.len() && !source[at..].starts_with(quote) {
            match source.as_bytes()[at] {
                b'\\' if quote.len() == 1 => at += 2,
                b'$' => {
                    let run = dollars(at);
                    let shown = usize::from(run >= count);
                    hidden.extend(at..at + run - shown);
                    at += run;
                }
                _ => at += 1,
            }
            while at < source.len() && !source.is_char_boundary(at) {
                at += 1;
            }
        }
        at = (at + quote.len()).min(source.len());
    }
    if hidden.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut hidden = hidden.into_iter().peekable();
    let shown = source.char_indices().map(|(i, c)| {
        // Only ever a `$`, which is as long as a space.
        match hidden.next_if_eq(&i) {
            Some(_) => ' ',
            None => c,
        }
    });
    Cow::Owned(shown.collect())
}

/// Something a file declares, outside any function.
pub(crate) struct Declared<'t> {
    pub node: Node<'t>,
    pub name: String,
    pub path: String,
    pub kind: DeclarationKind,
    /// The index of the type it is in, which always comes before it.
    pub owner: Option<u32>,
    /// What it is indexed as, if it is.
    symbol: Option<NodeKind>,
    /// Whether its path had to be told from that of another one.
    is_variant: bool,
}

/// Every declaration of a file that has a name of its own.
fn outline(ast: &FileAst) -> Vec<Declared<'_>> {
    let mut outline = Outline {
        source: &ast.source,
        found: Vec::new(),
    };
    outline.declarations(ast.tree.root_node(), None, &module_prefix(&ast.path));
    let mut found = outline.found;
    tell_overloads_apart(&mut found, &ast.source);
    found
}

struct Outline<'t> {
    source: &'t str,
    found: Vec<Declared<'t>>,
}

impl<'t> Outline<'t> {
    fn add(
        &mut self,
        node: Node<'t>,
        name: &str,
        path: String,
        kind: DeclarationKind,
        owner: Option<u32>,
        symbol: Option<NodeKind>,
    ) -> u32 {
        self.found.push(Declared {
            node,
            name: name.trim_matches('`').to_string(),
            path,
            kind,
            owner,
            symbol,
            is_variant: false,
        });
        self.found.len() as u32 - 1
    }

    fn declarations(&mut self, around: Node<'t>, owner: Option<u32>, prefix: &str) {
        for node in named_children(around) {
            let name = match node.kind() {
                "enum_entry" => child_of_kind(node, "identifier"),
                "type_alias" => node.child_by_field_name("type"),
                _ => node.child_by_field_name("name"),
            };
            let name = name.map(|n| text(n, self.source));
            match (node.kind(), name) {
                ("function_declaration", Some(name)) => {
                    let path = join_path(prefix, name);
                    let symbol = Some(NodeKind::Function);
                    self.add(node, name, path, DeclarationKind::Function, owner, symbol);
                }
                ("class_declaration" | "object_declaration" | "enum_entry", Some(name)) => {
                    let path = join_path(prefix, name);
                    let kind = match node.kind() {
                        "class_declaration" => DeclarationKind::Type,
                        _ => DeclarationKind::Object,
                    };
                    let symbol = match node.kind() {
                        "enum_entry" => NodeKind::Value,
                        _ => NodeKind::Type,
                    };
                    let index = self.add(node, name, path.clone(), kind, owner, Some(symbol));
                    self.members(node, index, &path);
                }
                // Its members go by its owner's name.
                ("companion_object", name) => {
                    let name = name.unwrap_or("Companion");
                    let path = join_path(prefix, name);
                    let kind = DeclarationKind::Companion;
                    let index = self.add(node, name, path, kind, owner, None);
                    self.members(node, index, prefix);
                }
                ("type_alias", Some(name)) => {
                    let path = join_path(prefix, name);
                    self.add(node, name, path, DeclarationKind::Alias, owner, None);
                }
                ("property_declaration", _) => {
                    let is_held = owner.is_some() && receiver_type(node).is_none();
                    let symbol = match runs_code(node) {
                        true => Some(NodeKind::Field),
                        false => is_held.then_some(NodeKind::Value),
                    };
                    for name in bound_names(node) {
                        let name = text(name, self.source);
                        let path = join_path(prefix, name);
                        self.add(node, name, path, DeclarationKind::Value, owner, symbol);
                    }
                }
                // A declaration the parser stumbled over still has the ones after it.
                ("ERROR", _) => self.declarations(node, owner, prefix),
                _ => {}
            }
        }
    }

    fn members(&mut self, node: Node<'t>, index: u32, prefix: &str) {
        for parameter in constructor_parameters(node) {
            if is_property(parameter) {
                if let Some(name) = child_of_kind(parameter, "identifier") {
                    let name = text(name, self.source);
                    let path = join_path(prefix, name);
                    let kind = DeclarationKind::Value;
                    let symbol = Some(NodeKind::Value);
                    self.add(parameter, name, path, kind, Some(index), symbol);
                }
            }
        }
        for body in ["class_body", "enum_class_body"] {
            if let Some(body) = child_of_kind(node, body) {
                self.declarations(body, Some(index), prefix);
            }
        }
    }
}

/// Kotlin lets functions share a name when they take different things. Each gets what it
/// takes behind its name: `close[Cart.(String)]`.
fn tell_overloads_apart(found: &mut [Declared], source: &str) {
    let mut count: HashMap<String, usize> = HashMap::new();
    let is_counted = |d: &&Declared| d.symbol.is_some_and(|kind| kind != NodeKind::Value);
    for declared in found.iter().filter(is_counted) {
        *count.entry(declared.path.clone()).or_default() += 1;
    }
    for declared in found.iter_mut() {
        let is_shared = count.get(&declared.path).is_some_and(|n| *n > 1);
        if !is_shared || declared.kind != DeclarationKind::Function {
            continue;
        }
        let without_spaces = |node: Node| -> String {
            let written = text(node, source);
            written.chars().filter(|c| !c.is_whitespace()).collect()
        };
        let receiver = receiver_type(declared.node)
            .map(|r| format!("{}.", without_spaces(r)))
            .unwrap_or_default();
        let parameters: Vec<String> = function_parameters(declared.node)
            .into_iter()
            .filter_map(|(parameter, _)| type_child(parameter))
            .map(without_spaces)
            .collect();
        let taken = format!("{receiver}({})", parameters.join(","));
        // `::` separates the parts of a path, and `[` starts this one.
        declared.path = format!("{}[{}]", declared.path, taken.replace(['[', ']'], ""));
        declared.is_variant = true;
    }
}

/// Derives a module path from a file path relative to the project root, e.g.
/// `src/payment/Service.kt` -> `payment::Service`. The package a file declares needn't
/// match its folder, so that is written down separately.
fn module_prefix(rel_path: &str) -> String {
    let path = rel_path.strip_prefix("src/").unwrap_or(rel_path);
    let path = path.strip_suffix(".kt").unwrap_or(path);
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

pub(crate) fn text<'a>(node: Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or_default()
}

pub(crate) fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .filter(|c| !matches!(c.kind(), "line_comment" | "block_comment"))
        .collect();
    found
}

pub(crate) fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

pub(crate) fn is_type(node: Node) -> bool {
    matches!(
        node.kind(),
        "user_type"
            | "nullable_type"
            | "non_nullable_type"
            | "function_type"
            | "parenthesized_type"
            | "dynamic"
    )
}

pub(crate) fn type_child(node: Node) -> Option<Node> {
    named_children(node).into_iter().find(|c| is_type(*c))
}

/// The type in front of an extension's name.
pub(crate) fn receiver_type(declaration: Node) -> Option<Node> {
    named_children(declaration)
        .into_iter()
        .take_while(|c| {
            !matches!(
                c.kind(),
                "identifier"
                    | "variable_declaration"
                    | "multi_variable_declaration"
                    | "function_value_parameters"
            )
        })
        .find(|c| is_type(*c))
}

/// The parameters of a function, each with its default value.
pub(crate) fn function_parameters(function: Node) -> Vec<(Node, Option<Node>)> {
    let Some(list) = child_of_kind(function, "function_value_parameters") else {
        return Vec::new();
    };
    let mut found: Vec<(Node, Option<Node>)> = Vec::new();
    for child in named_children(list) {
        match child.kind() {
            "parameter" => found.push((child, None)),
            "parameter_modifiers" => {}
            _ => {
                if let Some((_, default)) = found.last_mut() {
                    *default = Some(child);
                }
            }
        }
    }
    found
}

pub(crate) fn constructor_parameters(class: Node) -> Vec<Node> {
    child_of_kind(class, "primary_constructor")
        .and_then(|c| child_of_kind(c, "class_parameters"))
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.kind() == "class_parameter")
        .collect()
}

/// Whether a constructor's parameter also is a property.
fn is_property(parameter: Node) -> bool {
    ["val", "var"]
        .iter()
        .any(|word| child_of_kind(parameter, word).is_some())
}

/// The names a property declaration gives, more than one when it takes a value apart.
pub(crate) fn bound_names(property: Node) -> Vec<Node> {
    let variables = match child_of_kind(property, "multi_variable_declaration") {
        Some(several) => named_children(several),
        None => child_of_kind(property, "variable_declaration")
            .into_iter()
            .collect(),
    };
    variables
        .into_iter()
        .filter_map(|v| child_of_kind(v, "identifier"))
        .collect()
}

/// Whether reading a property or setting it up runs any function. Only such a property is
/// indexed: it is what the calls in it belong to, and this isn't about cataloguing
/// constants (`val LIMIT = 10`).
fn runs_code(property: Node) -> bool {
    named_children(property)
        .into_iter()
        .any(|part| match part.kind() {
            "getter" | "setter" => child_of_kind(part, "function_body").is_some(),
            "property_delegate" => true,
            "modifiers" => false,
            _ => contains_call(part),
        })
}

fn contains_call(node: Node) -> bool {
    node.kind() == "call_expression" || named_children(node).into_iter().any(contains_call)
}

/// `@Test`, also written out (`@org.junit.jupiter.api.Test`) or with arguments.
fn has_test_annotation(function: Node, source: &[u8]) -> bool {
    let annotations = child_of_kind(function, "modifiers")
        .map(named_children)
        .unwrap_or_default();
    annotations
        .into_iter()
        .filter(|m| m.kind() == "annotation")
        .any(|annotation| {
            let written = annotation.utf8_text(source).unwrap_or_default();
            let name = written.split('(').next().unwrap_or_default();
            let last = name.rsplit(['.', '@', ':']).next().unwrap_or_default();
            last.trim() == "Test"
        })
}
