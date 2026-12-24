//! What a Go file's code uses: calls, functions passed around as values, and imported
//! types, each with the expression in front of it written out so that the linker can follow
//! its type through the other files of the project (see `impact_core::directories`).

use std::collections::HashMap;

use impact_core::{EdgeKind, RefDecl, RefTarget, EXTERNAL, IMPORTED};
use tree_sitter::Node;

use crate::{
    declared_name, embedded_type_name, field_text, join_path, named_children,
    package_level_bindings, package_module, receiver_type_name, type_specs,
};

/// Go's predeclared functions that give back something of the type they are given.
const SAME_TYPE_BUILTINS: &[&str] = &["append", "make", "max", "min", "new"];

const OTHER_BUILTINS: &[&str] = &[
    "cap", "clear", "close", "complex", "copy", "delete", "imag", "len", "panic", "print",
    "println", "real", "recover",
];

const PREDECLARED_VALUES: &[&str] = &["_", "false", "iota", "nil", "true"];

const PREDECLARED_TYPES: &[&str] = &[
    "any",
    "bool",
    "byte",
    "comparable",
    "complex128",
    "complex64",
    "error",
    "float32",
    "float64",
    "int",
    "int16",
    "int32",
    "int64",
    "int8",
    "rune",
    "string",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintptr",
];

/// An expression or type as the linker reads it: `Open().Log` in the module `store::*`.
#[derive(Debug, Clone)]
struct Expression {
    module: String,
    text: String,
}

impl Expression {
    fn external() -> Self {
        Self {
            module: EXTERNAL.to_string(),
            text: String::new(),
        }
    }

    /// This, inside a `[]` or `()`: the type of something holding or returning it.
    fn inside(self, wrapper: &str) -> Self {
        Self {
            text: format!("{wrapper}{}", self.text),
            ..self
        }
    }

    /// An element (`[]`) of this, or the result (`()`) of calling it.
    fn taken(self, operation: &str) -> Option<Self> {
        let text = match self.text.strip_prefix(operation) {
            Some(rest) => rest.to_string(),
            None if self.is_wrapped() => return None,
            None => format!("{}{operation}", self.text),
        };
        Some(Self { text, ..self })
    }

    fn member(self, name: &str) -> Option<Self> {
        (!self.is_wrapped()).then(|| Self {
            text: format!("{}.{name}", self.text),
            ..self
        })
    }

    /// The function this names, for its result number `index` instead of the first.
    fn result(self, index: usize) -> Option<Self> {
        let is_name = self
            .text
            .ends_with(|c: char| c.is_alphanumeric() || c == '_');
        match index {
            0 => self.taken("()"),
            _ if self.module == EXTERNAL => Some(self),
            _ if is_name && !self.is_wrapped() => Some(Self {
                text: format!("{}#{index}()", self.text),
                ..self
            }),
            _ => None,
        }
    }

    /// This, given some of the project's own types to work with.
    fn given_types(self) -> Self {
        let at = self.text.find(['.', '(', '{']).unwrap_or(self.text.len());
        let (name, rest) = self.text.split_at(at);
        Self {
            text: format!("{name}?{rest}"),
            ..self
        }
    }

    fn is_wrapped(&self) -> bool {
        self.text.starts_with(['[', '('])
    }
}

pub(crate) fn extract(root: Node, source: &[u8], prefix: &str) -> Vec<RefDecl> {
    let mut references = References {
        source,
        prefix,
        package: join_path(&package_module(prefix), "*"),
        imports: HashMap::new(),
        dot_imports: Vec::new(),
        locals: Vec::new(),
        from: String::new(),
        literal: None,
        out: Vec::new(),
    };
    references.collect_imports(root);
    let mut cursor = root.walk();
    for declaration in root.children(&mut cursor) {
        references.declaration(declaration);
        references.locals.clear();
    }
    references.out
}

struct References<'a> {
    source: &'a [u8],
    prefix: &'a str,
    /// The module every file of this one's directory is in.
    package: String,
    /// The name each import goes by here, and its path.
    imports: HashMap<String, String>,
    /// The packages whose names are used without one (`import . "x"`).
    dot_imports: Vec<String>,
    /// What each name declared around the current position holds, innermost last. `None`
    /// when that isn't stated.
    locals: Vec<(String, Option<Expression>)>,
    /// The symbol the code being walked belongs to.
    from: String,
    /// The type of the composite literal being walked.
    literal: Option<Expression>,
    out: Vec<RefDecl>,
}

impl<'a> References<'a> {
    fn text(&self, node: Node) -> &'a str {
        node.utf8_text(self.source).unwrap_or_default()
    }

    fn collect_imports(&mut self, node: Node) {
        for child in named_children(node) {
            match child.kind() {
                "import_declaration" | "import_spec_list" => self.collect_imports(child),
                "import_spec" => {
                    let Some(path) = child.child_by_field_name("path") else {
                        continue;
                    };
                    let path = self.text(path).trim_matches(['"', '`']);
                    let module = format!("{IMPORTED}::{}", path.replace('/', "::"));
                    match field_text(child, "name", self.source) {
                        Some("_") => {}
                        Some(".") => self.dot_imports.push(module),
                        Some(alias) => {
                            self.imports.insert(alias.to_string(), module);
                        }
                        None => {
                            self.imports.insert(package_name(path).to_string(), module);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn declaration(&mut self, node: Node) {
        match node.kind() {
            "function_declaration" => {
                if let Some(name) = field_text(node, "name", self.source) {
                    self.from = join_path(self.prefix, name);
                    self.function(node, name);
                }
            }
            "method_declaration" => {
                let Some(receiver) = node.child_by_field_name("receiver") else {
                    return;
                };
                if let (Some(owner), Some(name)) = (
                    receiver_type_name(receiver, self.source),
                    field_text(node, "name", self.source),
                ) {
                    self.from = join_path(&join_path(self.prefix, owner), name);
                    self.declare_receiver(receiver, owner);
                    self.function(node, &format!("{owner}::{name}"));
                }
            }
            "type_declaration" => {
                for spec in type_specs(node) {
                    if let Some(name) = field_text(spec, "name", self.source) {
                        self.from = join_path(self.prefix, name);
                        self.type_spec(spec, name);
                        self.locals.clear();
                    }
                }
            }
            "var_declaration" | "const_declaration" => {
                for (name, spec) in package_level_bindings(node, self.source) {
                    self.from = join_path(self.prefix, name);
                    for field in ["type", "value"] {
                        if let Some(part) = spec.child_by_field_name(field) {
                            self.visit(part);
                        }
                    }
                }
                self.package_variables(node);
            }
            _ => {}
        }
    }

    /// States that `name` of this package holds `held`.
    fn state(&mut self, name: &str, held: Option<Expression>) {
        if let Some(held) = held {
            self.out.push(RefDecl {
                from_qualified_path: join_path(&self.package, name),
                to_name: held.text,
                kind: EdgeKind::HasType,
                to_target: RefTarget::Module(held.module),
            });
        }
    }

    fn state_results(&mut self, name: &str, function: Node) {
        for (index, result) in self.results(function).into_iter().enumerate() {
            let name = match index {
                0 => name.to_string(),
                _ => format!("{name}#{index}"),
            };
            self.state(&name, result.map(|r| r.inside("()")));
        }
    }

    /// The types of a function's results, each name of a shared type counted.
    fn results(&self, function: Node) -> Vec<Option<Expression>> {
        let Some(result) = function.child_by_field_name("result") else {
            return Vec::new();
        };
        if result.kind() != "parameter_list" {
            return vec![self.type_of(result)];
        }
        let mut found = Vec::new();
        for parameter in named_children(result) {
            let Some(node) = parameter.child_by_field_name("type") else {
                continue;
            };
            let held = self.type_of(node);
            let mut cursor = parameter.walk();
            let names = parameter
                .children_by_field_name("name", &mut cursor)
                .count();
            found.extend(std::iter::repeat_n(held, names.max(1)));
        }
        found
    }

    fn type_spec(&mut self, spec: Node, name: &str) {
        self.declare_type_parameters(spec);
        let Some(definition) = spec.child_by_field_name("type") else {
            return;
        };
        self.type_references(definition);
        match definition.kind() {
            "struct_type" => {
                for list in named_children(definition) {
                    for field in named_children(list) {
                        let Some(node) = field.child_by_field_name("type") else {
                            continue;
                        };
                        let held = self.type_of(node);
                        let mut cursor = field.walk();
                        let names: Vec<Node> =
                            field.children_by_field_name("name", &mut cursor).collect();
                        for field_name in &names {
                            let field_name = self.text(*field_name);
                            self.state(&format!("{name}::{field_name}"), held.clone());
                        }
                        if names.is_empty() {
                            if let Some(embedded) = embedded_type_name(node, self.source) {
                                self.state(&format!("{name}::{embedded}"), held.clone());
                            }
                            self.state(name, held);
                        }
                    }
                }
            }
            "interface_type" => {
                for element in named_children(definition) {
                    match element.kind() {
                        "method_elem" => {
                            if let Some(method) = field_text(element, "name", self.source) {
                                self.state_results(&format!("{name}::{method}"), element);
                            }
                        }
                        "type_elem" => {
                            if let [only] = named_children(element)[..] {
                                // One that can't be named still has methods of its own.
                                let held = self.type_of(only);
                                self.state(name, held.or_else(|| Some(Expression::external())));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                let held = self.type_of(definition);
                self.state(name, held);
            }
        }
    }

    fn package_variables(&mut self, node: Node) {
        for child in named_children(node) {
            match child.kind() {
                "var_spec_list" => self.package_variables(child),
                "var_spec" | "const_spec" => {
                    for (name, held) in self.bound_by_spec(child) {
                        self.state(name, held);
                    }
                }
                _ => {}
            }
        }
    }

    fn function(&mut self, node: Node, name: &str) {
        self.declare_type_parameters(node);
        self.state_results(name, node);
        self.function_parts(node);
    }

    /// The parameters, results and body of a function, declared or literal.
    fn function_parts(&mut self, node: Node) {
        for field in ["parameters", "result"] {
            if let Some(part) = node.child_by_field_name(field) {
                self.type_references(part);
                self.declare_parameters(part);
            }
        }
        if let Some(body) = node.child_by_field_name("body") {
            self.visit(body);
        }
    }

    fn declare(&mut self, name: &str, held: Option<Expression>) {
        self.locals.push((name.to_string(), held));
    }

    fn declare_receiver(&mut self, receiver: Node, owner: &str) {
        for parameter in named_children(receiver) {
            let held = Expression {
                module: self.package.clone(),
                text: format!("{owner}{{}}"),
            };
            if let Some(name) = field_text(parameter, "name", self.source) {
                self.declare(name, Some(held));
            }
            // `func (l *List[T])` names the type's parameters.
            if let Some(node) = parameter.child_by_field_name("type") {
                self.declare_type_arguments(node);
            }
        }
    }

    fn declare_type_arguments(&mut self, node: Node) {
        for child in named_children(node) {
            if child.kind() == "type_arguments" {
                for argument in named_children(child) {
                    self.declare(self.text(argument), None);
                }
            } else {
                self.declare_type_arguments(child);
            }
        }
    }

    fn declare_type_parameters(&mut self, node: Node) {
        let Some(list) = node.child_by_field_name("type_parameters") else {
            return;
        };
        for parameter in named_children(list) {
            let mut cursor = parameter.walk();
            for name in parameter.children_by_field_name("name", &mut cursor) {
                self.declare(self.text(name), None);
            }
        }
    }

    fn declare_parameters(&mut self, list: Node) {
        for parameter in named_children(list) {
            let Some(node) = parameter.child_by_field_name("type") else {
                continue;
            };
            let held = self.type_of(node);
            let held = match parameter.kind() {
                "variadic_parameter_declaration" => held.map(|h| h.inside("[]")),
                "parameter_declaration" => held,
                _ => continue,
            };
            let mut cursor = parameter.walk();
            for name in parameter.children_by_field_name("name", &mut cursor) {
                self.declare(self.text(name), held.clone());
            }
        }
    }

    fn local(&self, name: &str) -> Option<&Option<Expression>> {
        self.locals
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, held)| held)
    }

    /// The module an import goes by the name `node` here, if one does.
    fn imported(&self, node: Node) -> Option<&String> {
        let name = self.text(node);
        matches!(node.kind(), "identifier" | "package_identifier")
            .then(|| self.imports.get(name))
            .flatten()
            .filter(|_| self.local(name).is_none())
    }

    fn type_of(&self, node: Node) -> Option<Expression> {
        let value_of = |module: &str, name: &str| Expression {
            module: module.to_string(),
            text: format!("{name}{{}}"),
        };
        match node.kind() {
            "type_identifier" | "identifier" => {
                let name = self.text(node);
                if self.local(name).is_some() {
                    None
                } else if PREDECLARED_TYPES.contains(&name) {
                    Some(Expression::external())
                } else {
                    Some(value_of(&self.package, name))
                }
            }
            "qualified_type" => {
                let module = self.imported(node.child_by_field_name("package")?)?;
                Some(value_of(module, field_text(node, "name", self.source)?))
            }
            "generic_type" => {
                let held = self.type_of(node.child_by_field_name("type")?)?;
                let arguments = node.child_by_field_name("type_arguments");
                let is_given = arguments.is_some_and(|a| self.names_a_type(a));
                Some(if is_given { held.given_types() } else { held })
            }
            "pointer_type" | "parenthesized_type" | "type_elem" => {
                self.type_of(node.named_child(0)?)
            }
            "slice_type" | "array_type" | "implicit_length_array_type" => Some(
                self.type_of(node.child_by_field_name("element")?)?
                    .inside("[]"),
            ),
            "map_type" | "channel_type" => Some(
                self.type_of(node.child_by_field_name("value")?)?
                    .inside("[]"),
            ),
            "function_type" => match self.results(node).into_iter().next() {
                Some(result) => Some(result?.inside("()")),
                None => Some(Expression::external()),
            },
            _ => None,
        }
    }

    /// What the expression `node` is, as far as this file says.
    fn value_of(&self, node: Node) -> Option<Expression> {
        match node.kind() {
            "identifier" => {
                let name = self.text(node);
                if let Some(held) = self.local(name) {
                    return held.clone();
                }
                let known = PREDECLARED_VALUES.contains(&name) || self.imports.contains_key(name);
                if PREDECLARED_TYPES.contains(&name) {
                    return Some(Expression::external());
                }
                (!known).then(|| Expression {
                    module: self.package.clone(),
                    text: name.to_string(),
                })
            }
            "selector_expression" => {
                let operand = node.child_by_field_name("operand")?;
                let field = field_text(node, "field", self.source)?;
                match self.imported(operand) {
                    Some(module) => Some(Expression {
                        module: module.clone(),
                        text: field.to_string(),
                    }),
                    None => self.value_of(operand)?.member(field),
                }
            }
            "call_expression" => self.result_of(node, 0),
            "index_expression" => self
                .value_of(node.child_by_field_name("operand")?)?
                .taken("[]"),
            "slice_expression" => self.value_of(node.child_by_field_name("operand")?),
            "parenthesized_expression" => self.value_of(node.named_child(0)?),
            "unary_expression" => {
                let operand = self.value_of(node.child_by_field_name("operand")?)?;
                match self.text(node.child_by_field_name("operator")?) {
                    "&" | "*" => Some(operand),
                    "<-" => operand.taken("[]"),
                    _ => None,
                }
            }
            // `Convert[In, Out](x)` reads the same whether `Convert` is a type or a function.
            "type_conversion_expression" if instantiated(node).is_some() => {
                self.value_of(instantiated(node)?)?.taken("()")
            }
            "type_instantiation_expression" => self.value_of(instantiated(node)?),
            // The name of a function (or type) in front of its type arguments.
            "type_identifier" => Some(Expression {
                module: self.package.clone(),
                text: self.text(node).to_string(),
            })
            .filter(|held| self.local(&held.text).is_none()),
            "qualified_type" => Some(Expression {
                module: self.imported(node.child_by_field_name("package")?)?.clone(),
                text: declared_name(node, self.source)?.to_string(),
            }),
            "composite_literal" | "type_assertion_expression" | "type_conversion_expression" => {
                self.type_of(node.child_by_field_name("type")?)
            }
            "func_literal" => match self.results(node).into_iter().next() {
                Some(result) => Some(result?.inside("()")),
                None => Some(Expression::external()),
            },
            "interpreted_string_literal"
            | "raw_string_literal"
            | "int_literal"
            | "float_literal"
            | "imaginary_literal"
            | "rune_literal" => Some(Expression::external()),
            _ => None,
        }
    }

    /// The result number `index` of a call.
    fn result_of(&self, call: Node, index: usize) -> Option<Expression> {
        let function = call.child_by_field_name("function")?;
        if let Some(builtin) = self.builtin(function) {
            if !SAME_TYPE_BUILTINS.contains(&builtin) {
                return Some(Expression::external());
            }
            let first = call.child_by_field_name("arguments")?.named_child(0)?;
            return if matches!(builtin, "make" | "new") {
                self.type_of(first)
            } else {
                self.value_of(first)
            };
        }
        let called = self.value_of(function)?;
        // Only a function called by its package's name can be from outside the project
        // without something in front of it saying so.
        let is_imported = function
            .child_by_field_name("operand")
            .is_some_and(|operand| self.imported(operand).is_some());
        let is_given = is_imported
            && (call
                .child_by_field_name("type_arguments")
                .is_some_and(|a| self.names_a_type(a))
                || call.child_by_field_name("arguments").is_some_and(|a| {
                    named_children(a)
                        .into_iter()
                        .filter_map(|argument| self.value_of(argument))
                        .any(|held| held.is_wrapped() && held.module != EXTERNAL)
                }));
        let result = called.result(index)?;
        Some(if is_given {
            result.given_types()
        } else {
            result
        })
    }

    /// Whether any of a generic's arguments isn't one of Go's own types.
    fn names_a_type(&self, arguments: Node) -> bool {
        named_children(arguments).into_iter().any(|a| {
            self.type_of(
                a.named_child(0)
                    .filter(|_| a.kind() == "type_elem")
                    .unwrap_or(a),
            )
            .is_none_or(|held| held.module != EXTERNAL)
        })
    }

    fn builtin(&self, function: Node) -> Option<&'a str> {
        let name = self.text(function);
        let is_builtin = function.kind() == "identifier"
            && (SAME_TYPE_BUILTINS.contains(&name) || OTHER_BUILTINS.contains(&name))
            && self.local(name).is_none();
        is_builtin.then_some(name)
    }

    /// Pairs each name on the left of a declaration with what it is given.
    fn bound<'n>(&self, names: &[Node<'n>], values: &[Node]) -> Vec<(&'a str, Option<Expression>)> {
        let held = |index: usize| match values {
            // `s, err := Open()`, and `v, ok := m[k]` where the second is a bool.
            [only] if names.len() > 1 => match only.kind() {
                "call_expression" => self.result_of(*only, index),
                _ if index == 0 => self.value_of(*only),
                _ => Some(Expression::external()),
            },
            _ => values.get(index).and_then(|value| self.value_of(*value)),
        };
        names
            .iter()
            .enumerate()
            .filter(|(_, name)| name.kind() == "identifier")
            .map(|(index, name)| (self.text(*name), held(index)))
            .collect()
    }

    fn bound_by_spec(&self, spec: Node) -> Vec<(&'a str, Option<Expression>)> {
        let mut cursor = spec.walk();
        let names: Vec<Node> = spec.children_by_field_name("name", &mut cursor).collect();
        if let Some(node) = spec.child_by_field_name("type") {
            let held = self.type_of(node);
            return names
                .iter()
                .map(|name| (self.text(*name), held.clone()))
                .collect();
        }
        let values = spec
            .child_by_field_name("value")
            .map(named_children)
            .unwrap_or_default();
        self.bound(&names, &values)
    }

    fn declare_all(&mut self, bound: Vec<(&str, Option<Expression>)>) {
        for (name, held) in bound {
            self.declare(name, held);
        }
    }

    fn visit_children(&mut self, node: Node) {
        for child in named_children(node) {
            self.visit(child);
        }
    }

    fn visit_literal(&mut self, node: Node, made: Option<Expression>) {
        let around = std::mem::replace(&mut self.literal, made);
        self.visit_children(node);
        self.literal = around;
    }

    fn visit_field(&mut self, node: Node, field: &str) {
        if let Some(child) = node.child_by_field_name(field) {
            self.visit(child);
        }
    }

    /// Walks code in the order it is written, which is the order Go's scopes work in: a
    /// name means what the nearest declaration in front of it says.
    fn visit(&mut self, node: Node) {
        let around = self.locals.len();
        match node.kind() {
            "block"
            | "if_statement"
            | "for_statement"
            | "expression_switch_statement"
            | "select_statement"
            | "expression_case"
            | "default_case"
            | "communication_case" => {
                self.visit_children(node);
                self.locals.truncate(around);
            }
            "type_switch_statement" => {
                self.type_switch(node);
                self.locals.truncate(around);
            }
            "func_literal" => {
                self.function_parts(node);
                self.locals.truncate(around);
            }
            "short_var_declaration" => {
                self.visit_field(node, "right");
                let side = |field| node.child_by_field_name(field).map(named_children);
                let names = side("left").unwrap_or_default();
                let values = side("right").unwrap_or_default();
                self.declare_all(self.bound(&names, &values));
            }
            "var_spec" | "const_spec" => {
                self.visit_field(node, "type");
                self.visit_field(node, "value");
                self.declare_all(self.bound_by_spec(node));
            }
            "range_clause" => self.range(node),
            "receive_statement" => {
                self.visit_field(node, "right");
                let names = node.child_by_field_name("left").map(named_children);
                let value = node.child_by_field_name("right");
                match (names, value) {
                    (Some(names), Some(value)) if declares(node) => {
                        self.declare_all(self.bound(&names, &[value]));
                    }
                    _ => self.visit_field(node, "left"),
                }
            }
            "type_spec" | "type_alias" => {
                if let Some(name) = field_text(node, "name", self.source) {
                    self.declare(name, None);
                }
                self.visit_field(node, "type");
            }
            // The name of a parameter or type parameter isn't a use of anything.
            "parameter_declaration" | "variadic_parameter_declaration" => {
                self.visit_field(node, "type");
            }
            "keyed_element" => {
                // `Server{Handler: h}` names a field, and a function can't be a map's key.
                let is_name = |child: &Node| {
                    child.kind() == "literal_element"
                        && matches!(named_children(*child)[..], [only] if only.kind() == "identifier")
                };
                for (index, child) in named_children(node).into_iter().enumerate() {
                    if index > 0 || !is_name(&child) {
                        self.visit(child);
                        continue;
                    }
                    let made = self.literal.clone();
                    if let Some(set) = made.and_then(|m| m.member(self.text(child))) {
                        if set.module != EXTERNAL {
                            let to = RefTarget::Module(set.module);
                            self.push(EdgeKind::References, set.text, to);
                        }
                    }
                }
            }
            "composite_literal" => {
                let made = node.child_by_field_name("type");
                let made = made.and_then(|made| self.type_of(made));
                self.visit_literal(node, made);
            }
            // `[]Server{{Handler: h}}` leaves out the type of what it holds.
            "literal_element"
                if node
                    .named_child(0)
                    .is_some_and(|c| c.kind() == "literal_value") =>
            {
                let made = self.literal.clone().and_then(|m| m.taken("[]"));
                self.visit_literal(node, made);
            }
            "type_conversion_expression" | "type_instantiation_expression"
                if instantiated(node).is_some() =>
            {
                let kind = match node.kind() {
                    "type_conversion_expression" => EdgeKind::Calls,
                    _ => EdgeKind::References,
                };
                if let Some(name) = instantiated(node) {
                    self.refer(name, kind);
                }
                self.visit_children(node);
            }
            "qualified_type" => self.type_references(node),
            "call_expression" => self.call(node),
            "identifier" => self.mention(node),
            "selector_expression" => {
                self.mention(node);
                self.operand(node);
            }
            _ => self.visit_children(node),
        }
    }

    fn call(&mut self, node: Node) {
        if let Some(function) = node.child_by_field_name("function") {
            match function.kind() {
                // A package can declare its own `min`. If this one doesn't, this finds nothing.
                "identifier" => self.refer(function, EdgeKind::Calls),
                "selector_expression" => {
                    self.refer(function, EdgeKind::Calls);
                    self.operand(function);
                }
                "type_instantiation_expression" => {
                    if let Some(name) = instantiated(function) {
                        self.refer(name, EdgeKind::Calls);
                    }
                    self.visit(function);
                }
                _ => self.visit(function),
            }
        }
        self.visit_field(node, "type_arguments");
        self.visit_field(node, "arguments");
    }

    /// What is in front of a selector's dot, unless it is only a package's name.
    fn operand(&mut self, selector: Node) {
        if let Some(operand) = selector.child_by_field_name("operand") {
            if self.imported(operand).is_none() {
                self.visit(operand);
            }
        }
    }

    /// A function or method used without being called: passed on, stored, compared.
    fn mention(&mut self, node: Node) {
        self.refer(node, EdgeKind::References);
    }

    fn refer(&mut self, node: Node, kind: EdgeKind) {
        let is_name = node.kind() == "identifier";
        if is_name && self.local(self.text(node)).is_some() {
            return;
        }
        match self.value_of(node) {
            Some(held) if held.module == EXTERNAL => {}
            Some(held) => {
                if is_name {
                    for module in self.dot_imports.clone() {
                        self.push(kind, held.text.clone(), RefTarget::Module(module));
                    }
                }
                self.push(kind, held.text, RefTarget::Module(held.module));
            }
            // A method of something whose type isn't stated here.
            None if kind == EdgeKind::Calls => {
                if let Some(name) = field_text(node, "field", self.source) {
                    self.push(kind, name.to_string(), RefTarget::Opaque);
                }
            }
            None => {}
        }
    }

    fn push(&mut self, kind: EdgeKind, to_name: String, to_target: RefTarget) {
        self.out.push(RefDecl {
            from_qualified_path: self.from.clone(),
            to_name,
            kind,
            to_target,
        });
    }

    fn range(&mut self, node: Node) {
        self.visit_field(node, "right");
        if !declares(node) {
            self.visit_field(node, "left");
            return;
        }
        let names = node
            .child_by_field_name("left")
            .map(named_children)
            .unwrap_or_default();
        let element = node
            .child_by_field_name("right")
            .and_then(|right| self.value_of(right))
            .and_then(|held| held.taken("[]"));
        for (index, name) in names.into_iter().enumerate() {
            // The first is a position or key, except for a channel's only one.
            let held = (index == 1).then(|| element.clone()).flatten();
            self.declare(self.text(name), held);
        }
    }

    /// `switch v := x.(type)`: `v` has the type of each case naming just one.
    fn type_switch(&mut self, node: Node) {
        self.visit_field(node, "initializer");
        self.visit_field(node, "value");
        let alias = node
            .child_by_field_name("alias")
            .and_then(|alias| named_children(alias).first().copied())
            .map(|name| self.text(name));
        for case in named_children(node) {
            if !matches!(case.kind(), "type_case" | "default_case") {
                continue;
            }
            let around = self.locals.len();
            let mut cursor = case.walk();
            let types: Vec<Node> = case.children_by_field_name("type", &mut cursor).collect();
            let held = match types.iter().filter(|t| t.is_named()).collect::<Vec<_>>()[..] {
                [only] => self.type_of(*only),
                _ => None,
            };
            if let Some(alias) = alias {
                self.declare(alias, held);
            }
            self.visit_children(case);
            self.locals.truncate(around);
        }
    }

    /// Every imported type a type expression names (`source.Service`, also inside `*`, `[]`,
    /// `map[...]` or a generic's arguments). Renaming or moving a type breaks these the same
    /// way a call breaks on a renamed function, yet none of them is a call.
    fn type_references(&mut self, node: Node) {
        if node.kind() == "qualified_type" {
            let module = node
                .child_by_field_name("package")
                .and_then(|package| self.imported(package))
                .cloned();
            if let (Some(module), Some(name)) = (module, declared_name(node, self.source)) {
                self.push(
                    EdgeKind::References,
                    name.to_string(),
                    RefTarget::Module(module),
                );
            }
            return;
        }
        for child in named_children(node) {
            self.type_references(child);
        }
    }
}

/// The name in front of explicit type arguments, for `Convert[In, Out]` and
/// `Convert[In, Out](x)`, which the grammar reads as types.
fn instantiated(node: Node) -> Option<Node> {
    let name = node.child_by_field_name("type")?;
    match (node.kind(), name.kind()) {
        ("type_instantiation_expression", _) => Some(name),
        ("type_conversion_expression", "generic_type") => name.child_by_field_name("type"),
        _ => None,
    }
}

/// Whether a `range` or a receive declares its names (`:=`) rather than assigning them.
fn declares(node: Node) -> bool {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).any(|c| c.kind() == ":=");
    found
}

/// The name a package most likely has, from the path it is imported by: the last segment
/// but for a major version (`shop/v2`, `yaml.v3`) and the `go` people add to a repository's
/// name (`go-isatty`).
fn package_name(path: &str) -> &str {
    let is_version = |s: &str| {
        s.strip_prefix('v')
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    let mut segments = path.rsplit('/');
    let last = segments.next().unwrap_or(path);
    let name = match segments.next() {
        Some(previous) if is_version(last) => previous,
        _ => last,
    };
    let name = match name.rsplit_once('.') {
        Some((name, version)) if is_version(version) || version == "go" => name,
        _ => name,
    };
    let name = name.strip_prefix("go-").unwrap_or(name);
    name.strip_suffix("-go").unwrap_or(name)
}
