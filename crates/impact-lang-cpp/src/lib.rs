//! A C++ `LanguageAdapter`: classes and structs, functions, constructors, variables set by a
//! call, and test blocks (`extract_symbols`), and what they call and hand on
//! (`extract_references`, see `references`). No contract detection: `extract_contract_refs`
//! always returns nothing.
//!
//! Three things set C++ apart:
//!
//! - **A function is declared in one file and defined in another.** `void bar();` in a class
//!   isn't indexed, but the default values it has for parameters count; `void Foo::bar() { ... }` in a `.cpp` file is, as a member of `Foo`.
//! - **`#include` pastes text and names nothing**, so which file a name comes from is for the
//!   linker to find (see `impact_core::visible`).
//! - **Macros.** The parser has no preprocessor. The ones that hide the declaration they
//!   stand in are taken out first (see `macros`), and blocks opened by one, `TEST_F(Suite,
//!   Name) { ... }` and `TEST_CASE("title") { ... }`, are symbols named by what is between
//!   the parentheses.

mod macros;
mod references;
mod values;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use impact_core::{
    ContractRef, FileAst, LanguageAdapter, MethodShape, Mode, NodeKind, ParameterShape, RefDecl,
    SymbolDecl, MODULE_SCOPE,
};
use tree_sitter::Node;

/// The file extensions this adapter claims, the same as in `file_globs`.
const CPP_EXTENSIONS: &[&str] = &[".cpp", ".cc", ".cxx", ".c++", ".hpp", ".hh", ".hxx", ".h"];

const HEADERS: &[&str] = &[".hpp", ".hh", ".hxx", ".h"];

#[derive(Default)]
pub struct CppAdapter;

impl CppAdapter {
    fn language() -> tree_sitter::Language {
        tree_sitter_cpp::LANGUAGE.into()
    }
}

impl LanguageAdapter for CppAdapter {
    fn language_id(&self) -> &'static str {
        "cpp"
    }

    fn file_globs(&self) -> &[&str] {
        &[
            "**/*.cpp", "**/*.cc", "**/*.cxx", "**/*.c++", "**/*.hpp", "**/*.hh", "**/*.hxx",
            "**/*.h",
        ]
    }

    /// The tree is of a text with some macros taken out, which leaves every offset as it is
    /// in `source`.
    fn parse_file(&self, path: &Path, source: &str) -> anyhow::Result<FileAst> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&Self::language())?;
        let mut parse = |text: &str| {
            parser
                .parse(text, None)
                .ok_or_else(|| anyhow::anyhow!("tree-sitter failed to parse {}", path.display()))
        };
        let readable = macros::readable(source);
        let mut tree = parse(&readable)?;
        if tree.root_node().has_error() {
            // Taking more out can lose something, so only the reading with the fewest errors
            // is kept.
            let plain = macros::without_modifiers(&readable);
            let flat = macros::without_conditional_directives(&readable);
            let both = macros::without_conditional_directives(&plain);
            let mut errors = error_count(&tree);
            for text in [plain, flat, both] {
                let other = parse(&text)?;
                let count = error_count(&other);
                if count < errors {
                    (tree, errors) = (other, count);
                }
            }
        }
        Ok(FileAst {
            path: path.to_string_lossy().replace('\\', "/"),
            source: source.to_string(),
            tree,
        })
    }

    fn extract_symbols(&self, ast: &FileAst) -> Vec<SymbolDecl> {
        // What code outside every function belongs to: `BENCHMARK(BM_Fill);`.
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
        let (mut outline, held) = outline(ast);
        // A template is where it is declared, not where the same file makes a special case.
        let whole: HashSet<String> = outline
            .iter()
            .filter(|d| d.kind == NodeKind::Type && !d.is_partial)
            .map(|d| d.path.clone())
            .collect();
        outline.retain(|d| !d.is_partial || !whole.contains(&d.path));
        let declared = outline.into_iter().chain(held).map(|declared| SymbolDecl {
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
                is_partial: declared.is_partial,
                is_local: declared.is_local,
                mode: mode(declared.node),
                owner: declared.owner,
                takes: declared
                    .takes
                    .map(|t| t.into_iter().map(|p| p.shape).collect()),
            }),
        });
        std::iter::once(module).chain(declared).collect()
    }

    fn extract_references(&self, ast: &FileAst) -> Vec<RefDecl> {
        references::extract(ast, &outline(ast).0)
    }

    fn extract_contract_refs(&self, _ast: &FileAst) -> Vec<ContractRef> {
        Vec::new()
    }
}

/// The number of `ERROR` and `MISSING` nodes in `tree`: how much of the file the parser had
/// to guess at.
fn error_count(tree: &tree_sitter::Tree) -> usize {
    let mut count = 0;
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if node.is_error() || node.is_missing() {
            count += 1;
        }
        if node.has_error() && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return count;
            }
        }
    }
}

/// Something a file declares, outside any function.
struct Declared<'t> {
    node: Node<'t>,
    kind: NodeKind,
    path: String,
    /// The type it is a member of. For what is defined as `shop::Open` it can turn out to be
    /// a namespace.
    owner: Option<String>,
    /// What a function takes.
    takes: Option<Vec<Parameter>>,
    is_test: bool,
    /// Whether it makes a special case of a template: `struct Writer<int>`.
    is_partial: bool,
    /// Whether only its file can use it.
    is_local: bool,
    /// Whether it only says that there is such a function.
    is_prototype: bool,
}

struct Parameter {
    shape: ParameterShape,
    type_name: String,
}

/// Every declaration of a file that is indexed, those that only hold a value apart.
fn outline(ast: &FileAst) -> (Vec<Declared<'_>>, Vec<Declared<'_>>) {
    let mut outline = Outline {
        source: &ast.source,
        is_header: HEADERS.iter().any(|ext| ast.path.ends_with(ext)),
        found: Vec::new(),
        held: Vec::new(),
    };
    let prefix = module_prefix(&ast.path);
    outline.declarations(ast.tree.root_node(), &prefix, None);
    let mut found = outline.found;
    tell_overloads_apart(&mut found);
    found.retain(|declared| !declared.is_prototype);
    (found, outline.held)
}

struct Outline<'t> {
    source: &'t str,
    is_header: bool,
    found: Vec<Declared<'t>>,
    /// The members that only hold a value.
    held: Vec<Declared<'t>>,
}

impl<'t> Outline<'t> {
    /// `owner` is the type around them.
    fn declarations(&mut self, around: Node<'t>, prefix: &str, owner: Option<&str>) {
        for node in named_children(around) {
            match node.kind() {
                "function_definition" => self.function(node, prefix, owner),
                "class_specifier" | "struct_specifier" | "union_specifier" => {
                    self.class(node, prefix, owner);
                }
                "namespace_definition" => {
                    let name = node.child_by_field_name("name");
                    let inner = match name {
                        Some(name) => join_path(prefix, &without_spaces(text(name, self.source))),
                        None => prefix.to_string(),
                    };
                    if let Some(body) = node.child_by_field_name("body") {
                        self.declarations(body, &inner, None);
                    }
                }
                "declaration" | "field_declaration" | "type_definition" => {
                    if let Some(of) = node.child_by_field_name("type") {
                        if matches!(of.kind(), "class_specifier" | "struct_specifier") {
                            self.class(of, prefix, owner);
                        }
                    }
                    self.variables(node, prefix, owner);
                }
                // What they hold is as good as declared around them.
                "template_declaration"
                | "linkage_specification"
                | "declaration_list"
                | "friend_declaration"
                | "preproc_if"
                | "preproc_ifdef"
                | "preproc_else"
                | "preproc_elif"
                | "preproc_elifdef"
                | "ERROR" => self.declarations(node, prefix, owner),
                _ => {}
            }
        }
    }

    /// Whether it is `static` or in a namespace without a name, outside a header and a class.
    fn is_local(&self, declaration: Node) -> bool {
        let is_static = child_of_kind(declaration, "storage_class_specifier")
            .is_some_and(|s| text(s, self.source) == "static");
        let mut around = declaration.parent();
        let mut is_free = true;
        let mut is_unnamed = false;
        while let Some(node) = around {
            is_free &= node.kind() != "field_declaration_list";
            is_unnamed |=
                node.kind() == "namespace_definition" && node.child_by_field_name("name").is_none();
            around = node.parent();
        }
        !self.is_header && (is_unnamed || (is_static && is_free))
    }

    fn class(&mut self, node: Node<'t>, prefix: &str, owner: Option<&str>) {
        // Only naming a class, as in `class Cache;`, isn't declaring it.
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        let Some(name) = node.child_by_field_name("name") else {
            return self.declarations(body, prefix, owner);
        };
        let written = text(name, self.source);
        let own = segments(written).join("::");
        let path = join_path(prefix, &own);
        self.found.push(Declared {
            node,
            kind: NodeKind::Type,
            path: path.clone(),
            owner: owner.map(str::to_string),
            takes: None,
            is_test: false,
            is_partial: written.trim_end().ends_with('>'),
            is_local: self.is_local(node),
            is_prototype: false,
        });
        self.declarations(body, &path, Some(last_segment(&own)));
    }

    fn function(&mut self, node: Node<'t>, prefix: &str, owner: Option<&str>) {
        let Some(declarator) = node
            .child_by_field_name("declarator")
            .and_then(function_declarator)
        else {
            return;
        };
        let Some(name) = declarator.child_by_field_name("declarator") else {
            return;
        };
        if let Some(block) = self.block(node, name, declarator, owner) {
            self.found.push(Declared {
                path: join_path(prefix, &block),
                is_test: macros::is_test_name(text(name, self.source)),
                node,
                kind: NodeKind::Function,
                owner: None,
                takes: None,
                is_partial: false,
                is_local: false,
                is_prototype: false,
            });
            return;
        }
        let is_deleted = child_of_kind(node, "delete_method_clause").is_some();
        self.named(node, declarator, prefix, owner, is_deleted);
    }

    fn named(
        &mut self,
        node: Node<'t>,
        declarator: Node<'t>,
        prefix: &str,
        owner: Option<&str>,
        is_prototype: bool,
    ) {
        let Some(name) = declarator.child_by_field_name("declarator") else {
            return;
        };
        let is_named = matches!(
            name.kind(),
            "qualified_identifier"
                | "identifier"
                | "field_identifier"
                | "destructor_name"
                | "operator_name"
                | "template_function"
        );
        if !is_named {
            return;
        }
        let own = segments(text(name, self.source));
        let outer = own.len().checked_sub(2).map(|at| own[at].clone());
        let is_friend = node
            .parent()
            .is_some_and(|p| p.kind() == "friend_declaration");
        let owner = outer.or(owner.filter(|_| !is_friend).map(str::to_string));
        let is_whole = own.len() == 1 && owner.is_some();
        self.found.push(Declared {
            node,
            kind: NodeKind::Function,
            path: join_path(prefix, &own.join("::")),
            takes: Some(parameters(declarator, self.source, is_whole)),
            owner,
            is_test: false,
            is_partial: false,
            is_local: self.is_local(node),
            is_prototype,
        });
    }

    /// The name of a block a macro opens: `BlockTest.Empty` for `TEST_F(BlockTest, Empty)`,
    /// and the title for `TEST_CASE("title")`.
    fn block(
        &self,
        node: Node,
        name: Node,
        declarator: Node,
        owner: Option<&str>,
    ) -> Option<String> {
        let opener = text(name, self.source);
        let is_block = name.kind() == "identifier"
            && node.child_by_field_name("type").is_none()
            && owner != Some(opener)
            && macros::is_macro_name(opener);
        if !is_block {
            return None;
        }
        let given = arguments_of_block(declarator, self.source);
        let title = given.iter().find_map(|a| {
            let title = a.strip_prefix('"')?;
            Some(title.split('"').next().unwrap_or(title).to_string())
        });
        let name = match title {
            _ if !macros::is_test_name(opener) => format!("{opener}({})", given.join(",")),
            Some(title) if !title.is_empty() => title,
            _ if given.is_empty() => opener.to_string(),
            _ => given[..given.len().min(2)].join("."),
        };
        // `::` separates the parts of a path.
        Some(name.replace("::", ":"))
    }

    /// The variables of a declaration that code sets, and the functions it says there are.
    fn variables(&mut self, node: Node<'t>, prefix: &str, owner: Option<&str>) {
        let of = node.child_by_field_name("type");
        let mut cursor = node.walk();
        let declarators: Vec<Node> = node
            .children_by_field_name("declarator", &mut cursor)
            .collect();
        for declarator in declarators {
            if let Some(function) = function_declarator(declarator) {
                self.named(node, function, prefix, owner, true);
                continue;
            }
            let value = match declarator.kind() {
                "init_declarator" => declarator.child_by_field_name("value"),
                _ => node.child_by_field_name("default_value"),
            };
            let is_set = value.is_some_and(|value| {
                let is_constructed = matches!(value.kind(), "argument_list" | "initializer_list")
                    && of.is_some_and(is_class_name);
                is_constructed || contains_call(value)
            });
            let is_field = node.kind() == "field_declaration" && owner.is_some();
            let Some(name) = declared_name(declarator).filter(|_| is_set || is_field) else {
                continue;
            };
            let own = segments(text(name, self.source));
            let outer = own.len().checked_sub(2).map(|at| own[at].clone());
            let (found, kind) = match is_set {
                true => (&mut self.found, NodeKind::Field),
                false => (&mut self.held, NodeKind::Value),
            };
            found.push(Declared {
                node: declarator,
                kind,
                path: join_path(prefix, &own.join("::")),
                owner: outer.or(owner.map(str::to_string)),
                takes: None,
                is_test: false,
                is_partial: false,
                is_local: false,
                is_prototype: false,
            });
        }
    }
}

/// Functions can share a name when they take different things. Each gets the types of what it
/// takes behind its name: `Read[(int,int)]`.
fn tell_overloads_apart(found: &mut [Declared]) {
    let taken: Vec<Option<String>> = found
        .iter()
        .map(|declared| {
            let types = declared.takes.as_ref()?.iter();
            let types: Vec<&str> = types.map(|p| p.type_name.as_str()).collect();
            Some(format!("({})", types.join(",")))
        })
        .collect();
    // Those that take the same are told apart by what stands behind that: `begin[() const]`.
    let mut modes: HashMap<(String, Option<String>), HashSet<Mode>> = HashMap::new();
    for (declared, taken) in found.iter().zip(&taken) {
        let same = (declared.path.clone(), taken.clone());
        modes.entry(same).or_default().insert(mode(declared.node));
    }
    let taken: Vec<Option<String>> = found
        .iter()
        .zip(taken)
        .map(|(declared, taken)| {
            let same = (declared.path.clone(), taken);
            let is_shared = modes.get(&same).is_some_and(|modes| modes.len() > 1);
            let behind = match mode(declared.node) {
                _ if !is_shared => "",
                Mode::Const => " const",
                Mode::Lvalue => " &",
                Mode::ConstLvalue => " const&",
                Mode::Rvalue => " &&",
                Mode::Plain | Mode::Async => "",
            };
            Some(format!("{}{behind}", same.1?))
        })
        .collect();
    let mut signatures: HashMap<String, HashSet<&Option<String>>> = HashMap::new();
    for (declared, taken) in found.iter().zip(&taken) {
        let shared = signatures.entry(declared.path.clone()).or_default();
        shared.insert(taken);
    }
    for (declared, taken) in found.iter_mut().zip(&taken) {
        let is_shared = signatures.get(&declared.path).is_some_and(|s| s.len() > 1);
        if let Some(taken) = taken.as_ref().filter(|_| is_shared) {
            declared.path = format!("{}[{taken}]", declared.path);
        }
    }
}

/// What stands behind the parameters of a member function: `int size() const;`.
fn mode(declaration: Node) -> Mode {
    let declarator = declaration.child_by_field_name("declarator");
    let Some(function) = declarator.and_then(function_declarator) else {
        return Mode::Plain;
    };
    let is_const = child_of_kind(function, "type_qualifier").is_some();
    let reference = child_of_kind(function, "ref_qualifier");
    match reference.map(|r| r.end_byte() - r.start_byte()) {
        Some(2) => Mode::Rvalue,
        Some(_) if is_const => Mode::ConstLvalue,
        Some(_) => Mode::Lvalue,
        None if is_const => Mode::Const,
        None => Mode::Plain,
    }
}

/// What a function takes. `is_whole` is whether nothing else can declare it, so that a
/// parameter without a default value here has none.
fn parameters(declarator: Node, source: &str, is_whole: bool) -> Vec<Parameter> {
    let Some(list) = declarator.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut cursor = list.walk();
    for child in list.children(&mut cursor) {
        let is_variadic = matches!(child.kind(), "..." | "variadic_parameter_declaration");
        let is_optional = match child.kind() {
            "optional_parameter_declaration" => Some(true),
            _ if is_whole => Some(false),
            _ => None,
        };
        let is_parameter = matches!(
            child.kind(),
            "parameter_declaration"
                | "optional_parameter_declaration"
                | "variadic_parameter_declaration"
                | "..."
        );
        let type_name = parameter_type(child, source);
        if !is_parameter || type_name == "void" {
            continue;
        }
        found.push(Parameter {
            shape: ParameterShape {
                label: "_".to_string(),
                is_optional,
                is_variadic,
                is_async: false,
                is_function: false,
            },
            type_name,
        });
    }
    found
}

/// `const Slice&` for `const Slice &key = Slice()`.
fn parameter_type(parameter: Node, source: &str) -> String {
    let end = parameter
        .child_by_field_name("default_value")
        .and_then(|value| value.prev_sibling())
        .map_or(parameter.end_byte(), |equals| equals.start_byte());
    let name = parameter
        .child_by_field_name("declarator")
        .and_then(declared_name)
        .map_or(end..end, |name| name.byte_range());
    let part = |range: std::ops::Range<usize>| source.get(range).unwrap_or_default();
    let written = [
        part(parameter.start_byte()..name.start),
        part(name.end..end),
    ]
    .concat();
    let mut out = String::new();
    for word in written.split_whitespace() {
        let is_apart = |c: char| c.is_alphanumeric() || c == '_';
        if out.ends_with(|c| is_apart(c) || c == '>') && word.starts_with(is_apart) {
            out.push(' ');
        }
        out.push_str(word);
    }
    // `::` separates the parts of a path.
    out.replace("::", ".")
}

/// The arguments of the macro opening a block, as they are written. The tree doesn't have
/// them.
fn arguments_of_block(declarator: Node, source: &str) -> Vec<String> {
    let Some(list) = declarator.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let inside = text(list, source);
    let inside = inside.strip_prefix('(').unwrap_or(inside);
    let inside = inside.strip_suffix(')').unwrap_or(inside);
    let mut found = vec![String::new()];
    let (mut depth, mut is_quoted, mut is_escaped) = (0_usize, false, false);
    for c in inside.chars() {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => is_quoted = !is_quoted,
            _ if is_quoted => {}
            '(' | '<' | '{' => depth += 1,
            ')' | '>' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                found.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(last) = found.last_mut() {
            last.push(c);
        }
    }
    found
        .iter()
        .map(|a| a.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|a| !a.is_empty())
        .collect()
}

/// The part of a declarator that has the parameters, inside those saying that a pointer or a
/// reference is returned. Not that of a variable holding a function: `int (*run)(int)`.
fn function_declarator(node: Node) -> Option<Node> {
    if node.kind() == "function_declarator" {
        let name = node.child_by_field_name("declarator")?;
        return (name.kind() != "parenthesized_declarator").then_some(node);
    }
    let is_result = matches!(node.kind(), "pointer_declarator" | "reference_declarator");
    let inner = node.child_by_field_name("declarator");
    // The grammar doesn't name the one inside a reference.
    let inner = inner.or_else(|| node.named_child(0))?;
    is_result.then(|| function_declarator(inner)).flatten()
}

/// The name a declarator gives to what it declares.
fn declared_name(declarator: Node) -> Option<Node> {
    match declarator.kind() {
        "identifier" | "field_identifier" | "qualified_identifier" => Some(declarator),
        _ => {
            let inner = declarator.child_by_field_name("declarator");
            let is_wrapper = matches!(
                declarator.kind(),
                "reference_declarator" | "parenthesized_declarator" | "variadic_declarator"
            );
            let unnamed = || named_children(declarator).into_iter().rfind(|_| is_wrapper);
            declared_name(inner.or_else(unnamed)?)
        }
    }
}

/// Whether a type can be a class of the project, and not `int` or `auto`.
fn is_class_name(of: Node) -> bool {
    matches!(
        of.kind(),
        "type_identifier" | "qualified_identifier" | "template_type"
    )
}

fn contains_call(node: Node) -> bool {
    match node.kind() {
        "call_expression" | "new_expression" => true,
        // Its code runs when it is called.
        "lambda_expression" => false,
        _ => named_children(node).into_iter().any(contains_call),
    }
}

/// The parts of a qualified name without template arguments: `Table`, `Table` for
/// `Table<K, V>::Table`.
fn segments(written: &str) -> Vec<String> {
    // An operator can have `<` in its name.
    let (named, operator) = match written.find("operator") {
        Some(at) if !written[at + 8..].starts_with(|c: char| c.is_alphanumeric() || c == '_') => {
            written.split_at(at)
        }
        _ => (written, ""),
    };
    let mut depth = 0_usize;
    let mut plain = String::new();
    for c in named.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 && !c.is_whitespace() => plain.push(c),
            _ => {}
        }
    }
    let mut found: Vec<String> = plain
        .split("::")
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.strip_prefix("template")
                .filter(|_| written.contains("template "))
                .unwrap_or(s)
        })
        .map(str::to_string)
        .collect();
    if !operator.is_empty() {
        found.push(without_spaces(operator));
    }
    found
}

fn without_spaces(written: &str) -> String {
    written.split_whitespace().collect()
}

fn last_segment(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// Derives a module path from a file path relative to the project root, e.g.
/// `src/payment/service.cpp` -> `src::payment::service`. The namespaces in the file come
/// behind it.
fn module_prefix(rel_path: &str) -> String {
    let path = CPP_EXTENSIONS
        .iter()
        .find_map(|ext| rel_path.strip_suffix(ext))
        .unwrap_or(rel_path);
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
        .filter(|c| c.kind() != "comment")
        .collect();
    found
}

fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    named_children(node).into_iter().find(|c| c.kind() == kind)
}
