//! Writes down what a Kotlin file declares and every expression a call in it depends on, so
//! that the linker can follow their types through the project (see `impact_core::typed`).

use std::collections::HashMap;

use impact_core::typed::{
    Argument, Declaration, DeclarationKind, Expression, ExpressionId, FileDeclarations, Import,
    Parameter, Scope, TypeName, TypeParameter, Within,
};
use impact_core::{EdgeKind, FileAst, RefDecl, RefTarget};
use tree_sitter::Node;

use crate::{
    bound_names, child_of_kind, constructor_parameters, function_parameters, is_type,
    module_prefix, named_children, receiver_type, type_child, Declared,
};

pub(crate) fn extract(ast: &FileAst, outline: &[Declared]) -> Vec<RefDecl> {
    let mut references = References {
        source: &ast.source,
        file: FileDeclarations {
            file: ast.path.clone(),
            scopes: vec![Scope {
                parent: None,
                within: Within::File,
            }],
            ..FileDeclarations::default()
        },
        outline,
        members: HashMap::new(),
        locals: Vec::new(),
        local_types: Vec::new(),
        scope: 0,
        from: module_prefix(&ast.path),
        out: Vec::new(),
    };
    for (index, declared) in outline.iter().enumerate() {
        let members = references.members.entry(declared.owner).or_default();
        members.push(index as u32);
        references.file.declarations.push(Declaration {
            path: declared.path.clone(),
            name: declared.name.clone(),
            kind: declared.kind,
            owner: declared.owner,
            type_parameters: Vec::new(),
            receiver: None,
            parameters: Vec::new(),
            supertypes: Vec::new(),
            result: None,
            value: None,
            is_private: false,
            is_abstract: false,
        });
    }
    references.header(ast.tree.root_node());
    references.declarations(None);
    let References { file, mut out, .. } = references;
    out.push(RefDecl {
        from_qualified_path: module_prefix(&ast.path),
        to_name: String::new(),
        kind: EdgeKind::HasType,
        to_target: RefTarget::Declarations(Box::new(file)),
    });
    out
}

struct References<'a> {
    source: &'a str,
    file: FileDeclarations,
    outline: &'a [Declared<'a>],
    /// The declarations in each type, and in none.
    members: HashMap<Option<u32>, Vec<u32>>,
    /// What each name declared around the current position holds, innermost last.
    locals: Vec<(String, ExpressionId)>,
    /// The types declared in the function being walked, each with what stands for it
    /// elsewhere: the first type it extends.
    local_types: Vec<(String, TypeName)>,
    scope: u32,
    /// The symbol the code being walked belongs to.
    from: String,
    out: Vec<RefDecl>,
}

/// The name of an operator's function.
fn operator_function(operator: &str) -> Option<&'static str> {
    Some(match operator {
        "+" => "plus",
        "-" => "minus",
        "*" => "times",
        "/" => "div",
        "%" => "rem",
        ".." => "rangeTo",
        "..<" => "rangeUntil",
        "+=" => "plusAssign",
        "-=" => "minusAssign",
        "*=" => "timesAssign",
        "/=" => "divAssign",
        "%=" => "remAssign",
        "<" | ">" | "<=" | ">=" => "compareTo",
        "in" | "!in" => "contains",
        "!" => "not",
        "++" => "inc",
        "--" => "dec",
        _ => return None,
    })
}

impl<'a> References<'a> {
    fn text(&self, node: Node) -> &'a str {
        crate::text(node, self.source)
    }

    fn name(&self, node: Node) -> String {
        self.text(node).trim_matches('`').to_string()
    }

    // ---- declarations ----

    fn header(&mut self, root: Node) {
        for child in named_children(root) {
            let path = || {
                let path = child_of_kind(child, "qualified_identifier");
                let parts = path.map(named_children).unwrap_or_default();
                let parts: Vec<String> = parts.into_iter().map(|p| self.name(p)).collect();
                parts.join(".")
            };
            match child.kind() {
                "package_header" => self.file.package = path(),
                "import" => {
                    let path = path();
                    let alias = child_of_kind(child, "identifier").map(|alias| self.name(alias));
                    let name = match alias {
                        Some(alias) => alias,
                        None if self.text(child).trim_end().ends_with('*') => "*".to_string(),
                        None => path.rsplit('.').next().unwrap_or(&path).to_string(),
                    };
                    self.file.imports.push(Import { path, name });
                }
                _ => {}
            }
        }
    }

    fn declarations(&mut self, owner: Option<u32>) {
        for index in self.members.get(&owner).cloned().unwrap_or_default() {
            let declared = &self.outline[index as usize];
            let node = declared.node;
            let around = (self.scope, self.locals.len(), self.from.clone());
            match declared.kind {
                DeclarationKind::Function => {
                    self.from = declared.path.clone();
                    self.function(node, index);
                }
                DeclarationKind::Type | DeclarationKind::Object | DeclarationKind::Companion => {
                    if declared.kind != DeclarationKind::Companion && node.kind() != "enum_entry" {
                        self.from = declared.path.clone();
                    }
                    self.class(node, index);
                }
                DeclarationKind::Alias => {
                    self.type_parameters(node, index);
                    let result = type_child(node).map(|t| self.type_name(t));
                    self.file.declarations[index as usize].result = result;
                }
                DeclarationKind::Value => {
                    self.from = declared.path.clone();
                    match node.kind() {
                        "class_parameter" => {
                            let result = type_child(node).map(|t| self.type_name(t));
                            self.file.declarations[index as usize].result = result;
                        }
                        _ => self.property(node, index),
                    }
                }
            }
            self.scope = around.0;
            self.locals.truncate(around.1);
            self.from = around.2;
            self.local_types.clear();
        }
    }

    fn enter(&mut self, within: Within) {
        self.file.scopes.push(Scope {
            parent: Some(self.scope),
            within,
        });
        self.scope = self.file.scopes.len() as u32 - 1;
    }

    fn has_modifier(&self, node: Node, word: &str) -> bool {
        child_of_kind(node, "modifiers")
            .map(named_children)
            .unwrap_or_default()
            .into_iter()
            .any(|m| self.text(m) == word)
    }

    fn type_parameters(&mut self, node: Node, index: u32) {
        let mut found: Vec<TypeParameter> = child_of_kind(node, "type_parameters")
            .map(named_children)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|parameter| {
                Some(TypeParameter {
                    name: self.name(child_of_kind(parameter, "identifier")?),
                    bound: type_child(parameter).map(|t| self.type_name(t)),
                })
            })
            .collect();
        for constraint in child_of_kind(node, "type_constraints")
            .map(named_children)
            .unwrap_or_default()
        {
            let name = child_of_kind(constraint, "identifier").map(|n| self.name(n));
            let bound = type_child(constraint).map(|t| self.type_name(t));
            for parameter in &mut found {
                if Some(&parameter.name) == name.as_ref() && parameter.bound.is_none() {
                    parameter.bound = bound.clone();
                }
            }
        }
        self.file.declarations[index as usize].type_parameters = found;
    }

    fn function(&mut self, node: Node, index: u32) {
        self.type_parameters(node, index);
        self.enter(Within::Declaration(index));
        let (parameters, result, value) = self.function_parts(node);
        let is_private = self.has_modifier(node, "private");
        let receiver = receiver_type(node).map(|t| self.type_name(t));
        let declaration = &mut self.file.declarations[index as usize];
        declaration.is_private = is_private;
        declaration.receiver = receiver;
        declaration.parameters = parameters;
        declaration.result = result;
        declaration.value = value;
    }

    /// Walks a function's parameters and body. Gives its parameters, the type it says it
    /// returns and, failing that, what it returns.
    fn function_parts(
        &mut self,
        node: Node,
    ) -> (Vec<Parameter>, Option<TypeName>, Option<ExpressionId>) {
        let mut parameters = Vec::new();
        for (parameter, default) in function_parameters(node) {
            let Some(name) = child_of_kind(parameter, "identifier") else {
                continue;
            };
            if let Some(default) = default {
                self.value(default);
            }
            let type_name = type_child(parameter).map_or(TypeName::Unknown, |t| self.type_name(t));
            let is_variadic = parameter.prev_named_sibling().is_some_and(|m| {
                m.kind() == "parameter_modifiers" && self.text(m).contains("vararg")
            });
            let held = match is_variadic {
                true => array_of(type_name.clone()),
                false => type_name.clone(),
            };
            let name = self.name(name);
            let held = self.typed(held);
            self.locals.push((name.clone(), held));
            parameters.push(Parameter {
                name,
                type_name,
                is_optional: default.is_some(),
                is_variadic,
            });
        }
        let list = child_of_kind(node, "function_value_parameters");
        let result = named_children(node)
            .into_iter()
            .filter(|c| list.is_some_and(|l| c.start_byte() >= l.end_byte()))
            .find(|c| is_type(*c))
            .map(|t| self.type_name(t));
        let body = child_of_kind(node, "function_body");
        let value = body.and_then(|body| self.body(body, result.as_ref()));
        (
            parameters,
            result.clone(),
            value.filter(|_| result.is_none()),
        )
    }

    /// Walks a function's body, and gives what it returns if that is all it does.
    fn body(&mut self, body: Node, stated: Option<&TypeName>) -> Option<ExpressionId> {
        let inner = named_children(body).into_iter().next()?;
        if inner.kind() == "block" {
            self.block(inner);
            return None;
        }
        Some(self.value_as(inner, stated))
    }

    fn class(&mut self, node: Node, index: u32) {
        self.type_parameters(node, index);
        self.enter(Within::Declaration(index));
        let is_interface = child_of_kind(node, "interface").is_some();
        let is_abstract = is_interface
            || self.has_modifier(node, "abstract")
            || self.has_modifier(node, "sealed")
            || child_of_kind(node, "primary_constructor")
                .is_some_and(|c| self.has_modifier(c, "private"));
        let is_private = self.has_modifier(node, "private");
        let mut parameters = Vec::new();
        for parameter in constructor_parameters(node) {
            let Some(name) = child_of_kind(parameter, "identifier") else {
                continue;
            };
            let type_node = type_child(parameter);
            let type_name = type_node.map_or(TypeName::Unknown, |t| self.type_name(t));
            let default = named_children(parameter)
                .into_iter()
                .rfind(|c| type_node.is_some_and(|t| c.start_byte() >= t.end_byte()));
            if let Some(default) = default {
                self.value(default);
            }
            let is_variadic = self.has_modifier(parameter, "vararg");
            let held = self.typed(match is_variadic {
                true => array_of(type_name.clone()),
                false => type_name.clone(),
            });
            let name = self.name(name);
            self.locals.push((name.clone(), held));
            parameters.push(Parameter {
                name,
                type_name,
                is_optional: default.is_some(),
                is_variadic,
            });
        }
        let mut supertypes = self.supertypes(node);
        if node.kind() == "enum_entry" {
            if let Some(owner) = self.outline[index as usize].owner {
                supertypes.push(TypeName::Named {
                    path: vec![self.outline[owner as usize].name.clone()],
                    arguments: Vec::new(),
                });
            }
            if let Some(arguments) = child_of_kind(node, "value_arguments") {
                self.visit(arguments);
            }
        }
        let declaration = &mut self.file.declarations[index as usize];
        declaration.is_abstract = is_abstract;
        declaration.is_private = is_private;
        declaration.parameters = parameters;
        declaration.supertypes = supertypes;

        for body in ["class_body", "enum_class_body"] {
            let members = child_of_kind(node, body).map(named_children);
            for member in members.unwrap_or_default() {
                match member.kind() {
                    "anonymous_initializer" => self.visit(member),
                    "secondary_constructor" => self.secondary_constructor(member),
                    _ => {}
                }
            }
        }
        // The constructor's parameters are only there while the object is being made.
        let parameters = self
            .locals
            .split_off(self.locals.len() - self.file.declarations[index as usize].parameters.len());
        let around = self.locals.len();
        for member in self.members.get(&Some(index)).cloned().unwrap_or_default() {
            let node = self.outline[member as usize].node;
            if node.kind() == "property_declaration" {
                self.locals.extend(parameters.iter().cloned());
            }
            self.only(index, member);
            self.locals.truncate(around);
        }
    }

    /// Walks one member of a type.
    fn only(&mut self, owner: u32, member: u32) {
        let all = self.members.insert(Some(owner), vec![member]);
        self.declarations(Some(owner));
        if let Some(all) = all {
            self.members.insert(Some(owner), all);
        }
    }

    fn secondary_constructor(&mut self, node: Node) {
        let around = self.locals.len();
        self.function_parts(node);
        if let Some(call) = child_of_kind(node, "constructor_delegation_call") {
            self.visit(call);
        }
        if let Some(block) = child_of_kind(node, "block") {
            self.block(block);
        }
        self.locals.truncate(around);
    }

    /// What a type extends. Building the one that is a class is a call to it.
    fn supertypes(&mut self, node: Node) -> Vec<TypeName> {
        let mut found = Vec::new();
        for specifier in child_of_kind(node, "delegation_specifiers")
            .map(named_children)
            .unwrap_or_default()
        {
            for part in named_children(specifier) {
                match part.kind() {
                    "constructor_invocation" => {
                        if let Some(name) = type_child(part) {
                            found.push(self.type_name(name));
                            let arguments = child_of_kind(part, "value_arguments");
                            self.construct(name, arguments);
                        }
                    }
                    "explicit_delegation" => {
                        for inner in named_children(part) {
                            if is_type(inner) {
                                found.push(self.type_name(inner));
                            } else {
                                self.value(inner);
                            }
                        }
                    }
                    _ if is_type(part) => found.push(self.type_name(part)),
                    _ => {}
                }
            }
        }
        found
    }

    /// `Base(arguments)`, written as a type.
    fn construct(&mut self, name: Node, arguments: Option<Node>) {
        let TypeName::Named { path, .. } = self.type_name(name) else {
            return;
        };
        let mut callee = None;
        for part in path {
            callee = Some(self.push(match callee {
                None => Expression::Name {
                    name: part,
                    scope: self.scope,
                    local: None,
                },
                Some(of) => Expression::Member { of, name: part },
            }));
        }
        if let Some(callee) = callee {
            let call = self.push(Expression::Unknown);
            let arguments = self.arguments(arguments, None, call);
            self.finish_call(call, callee, Vec::new(), arguments, EdgeKind::Calls);
        }
    }

    /// A property of a type or of the file.
    fn property(&mut self, node: Node, index: u32) {
        self.type_parameters(node, index);
        self.enter(Within::Declaration(index));
        let names = bound_names(node);
        let position = names
            .iter()
            .position(|n| self.name(*n) == self.outline[index as usize].name);
        let held = self.held_by_property(node, position.filter(|_| names.len() > 1));
        for part in ["getter", "setter"] {
            let Some(part) = child_of_kind(node, part) else {
                continue;
            };
            let around = self.locals.len();
            if let Some(name) = child_of_kind(part, "identifier") {
                let name = self.name(name);
                let unknown = self.push(Expression::Unknown);
                self.locals.push((name, unknown));
            }
            let value = child_of_kind(part, "function_body").and_then(|body| self.body(body, None));
            self.locals.truncate(around);
            if part.kind() == "getter" && held.1.is_none() {
                self.file.declarations[index as usize].value = value;
            }
        }
        let is_private = self.has_modifier(node, "private");
        let receiver = receiver_type(node).map(|t| self.type_name(t));
        let declaration = &mut self.file.declarations[index as usize];
        declaration.is_private = is_private;
        declaration.receiver = receiver;
        declaration.result = held.0;
        if held.1.is_some() {
            declaration.value = held.1;
        }
    }

    /// The type a property, or a local variable, says it has, and what it is set to.
    fn held_by_property(
        &mut self,
        node: Node,
        part: Option<usize>,
    ) -> (Option<TypeName>, Option<ExpressionId>) {
        let stated = child_of_kind(node, "variable_declaration")
            .and_then(type_child)
            .map(|t| self.type_name(t));
        let mut held = None;
        let mut is_after_equals = false;
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            match child.kind() {
                "=" => is_after_equals = true,
                "property_delegate" => {
                    if let Some(to) = named_children(child).into_iter().next() {
                        let to = self.value(to);
                        held = Some(self.delegated(node, to));
                    }
                }
                "getter" | "setter" => is_after_equals = false,
                _ if is_after_equals && child.is_named() && !child.is_extra() => {
                    held = Some(self.value_as(child, stated.as_ref()));
                    is_after_equals = false;
                }
                _ => {}
            }
        }
        if let (Some(of), Some(index)) = (held, part) {
            held = Some(self.component(of, index));
        }
        (stated, held)
    }

    /// `val name by to` calls functions of `to` to get and set the value.
    fn delegated(&mut self, property: Node, to: ExpressionId) -> ExpressionId {
        let any = |references: &mut Self, count: usize| -> Vec<Argument> {
            (0..count)
                .map(|_| {
                    let value = references.push(Expression::Unknown);
                    plain_argument(value)
                })
                .collect()
        };
        let given = any(self, 2);
        self.operator(to, "provideDelegate", given);
        let provided = self.push(Expression::Provided {
            by: to,
            scope: self.scope,
        });
        let given = any(self, 2);
        self.operator(provided, "getValue", given);
        if child_of_kind(property, "var").is_some() {
            let given = any(self, 3);
            self.operator(provided, "setValue", given);
        }
        self.push(Expression::Delegated {
            to: provided,
            scope: self.scope,
        })
    }

    fn component(&mut self, of: ExpressionId, index: usize) -> ExpressionId {
        self.operator(of, &format!("component{}", index + 1), Vec::new());
        self.push(Expression::Component {
            of,
            index: index as u32,
            scope: self.scope,
        })
    }

    // ---- types ----

    fn type_name(&self, node: Node) -> TypeName {
        match node.kind() {
            "user_type" => {
                let mut path = Vec::new();
                let mut arguments = Vec::new();
                for child in named_children(node) {
                    match child.kind() {
                        "identifier" => path.push(self.name(child)),
                        "type_arguments" => arguments = self.type_arguments(child),
                        _ => {}
                    }
                }
                if let [only] = &path[..] {
                    let known = self.local_types.iter().rev().find(|(n, _)| n == only);
                    if let Some((_, stands_for)) = known {
                        return stands_for.clone();
                    }
                }
                TypeName::Named { path, arguments }
            }
            "nullable_type" | "non_nullable_type" | "parenthesized_type" => {
                type_child(node).map_or(TypeName::Unknown, |t| self.type_name(t))
            }
            "function_type" => {
                let mut receiver = None;
                let mut parameters = Vec::new();
                let mut result = TypeName::Unknown;
                let mut is_after = false;
                for child in named_children(node) {
                    if child.kind() == "function_type_parameters" {
                        is_after = true;
                        parameters = named_children(child)
                            .into_iter()
                            .filter_map(|p| match is_type(p) {
                                true => Some(p),
                                false => type_child(p),
                            })
                            .map(|t| self.type_name(t))
                            .collect();
                    } else if is_type(child) {
                        match is_after {
                            true => result = self.type_name(child),
                            false => receiver = Some(Box::new(self.type_name(child))),
                        }
                    }
                }
                TypeName::Function {
                    receiver,
                    parameters,
                    result: Box::new(result),
                }
            }
            _ => TypeName::Unknown,
        }
    }

    fn type_arguments(&self, node: Node) -> Vec<TypeName> {
        named_children(node)
            .into_iter()
            .map(|projection| {
                type_child(projection).map_or(TypeName::Unknown, |t| self.type_name(t))
            })
            .collect()
    }

    // ---- expressions ----

    fn push(&mut self, expression: Expression) -> ExpressionId {
        self.file.expressions.push(expression);
        self.file.expressions.len() as ExpressionId - 1
    }

    fn typed(&mut self, type_name: TypeName) -> ExpressionId {
        self.push(Expression::Typed {
            type_name,
            scope: self.scope,
        })
    }

    fn refer(&mut self, kind: EdgeKind, name: &str, to: ExpressionId) {
        self.out.push(RefDecl {
            from_qualified_path: self.from.clone(),
            to_name: name.to_string(),
            kind,
            to_target: RefTarget::Expression(to),
        });
    }

    fn local(&self, name: &str) -> Option<ExpressionId> {
        let found = self.locals.iter().rev().find(|(n, _)| n == name);
        found.map(|(_, held)| *held)
    }

    /// Walks `node`'s parts for the calls in them.
    fn visit(&mut self, node: Node) {
        for child in named_children(node) {
            if !is_type(child) {
                self.value(child);
            }
        }
    }

    /// Walks statements in the order they are written, which is the order their names
    /// become known in. Gives the last one.
    fn block(&mut self, node: Node) -> Option<ExpressionId> {
        let around = self.locals.len();
        let mut last = None;
        for child in named_children(node) {
            last = Some(self.value(child));
        }
        self.locals.truncate(around);
        last
    }

    /// Walks an expression or statement, and writes down what its value is.
    fn value(&mut self, node: Node) -> ExpressionId {
        match node.kind() {
            "identifier" => {
                let name = self.name(node);
                let id = self.push(Expression::Name {
                    name: name.clone(),
                    scope: self.scope,
                    local: self.local(&name),
                });
                if self.local(&name).is_none() {
                    self.refer(EdgeKind::References, &name, id);
                }
                id
            }
            "navigation_expression" => self.navigation(node, true),
            "call_expression" => self.call(node),
            "this_expression" => {
                let label = child_of_kind(node, "identifier").map(|l| self.name(l));
                let written = self.text(node).split_once('@').map(|(_, l)| l.to_string());
                self.push(Expression::This {
                    label: label.or(written),
                    scope: self.scope,
                })
            }
            "super_expression" => match type_child(node) {
                Some(named) => {
                    let named = self.type_name(named);
                    self.typed(named)
                }
                None => self.push(Expression::Super { scope: self.scope }),
            },
            "string_literal" | "multiline_string_literal" => {
                self.visit(node);
                self.push(Expression::Literal("String".to_string()))
            }
            "string_content" | "escape_sequence" => self.push(Expression::Unknown),
            "character_literal" => self.push(Expression::Literal("Char".to_string())),
            "float_literal" | "number_literal" => {
                let written = self.text(node);
                let name = match written.chars().last() {
                    Some('L') => "Long",
                    Some('f' | 'F') if !written.starts_with("0x") => "Float",
                    _ if node.kind() == "float_literal" => "Double",
                    _ => "Int",
                };
                self.push(Expression::Literal(name.to_string()))
            }
            "parenthesized_expression" | "annotated_expression" | "labeled_expression" => {
                match named_children(node).into_iter().last() {
                    Some(inner) => self.value(inner),
                    None => self.push(Expression::Unknown),
                }
            }
            "as_expression" => {
                self.field(node, "left");
                match node.child_by_field_name("right") {
                    Some(named) => {
                        let named = self.type_name(named);
                        self.typed(named)
                    }
                    None => self.push(Expression::Unknown),
                }
            }
            "is_expression" => {
                self.field(node, "left");
                self.boolean()
            }
            "in_expression" => {
                let item = self.field(node, "left");
                let holder = self.field(node, "right");
                if let (Some(item), Some(holder)) = (item, holder) {
                    self.operator(holder, "contains", vec![plain_argument(item)]);
                }
                self.boolean()
            }
            "binary_expression" => self.binary(node),
            "infix_expression" => self.infix(node),
            "unary_expression" => match is_receiver_of_negated(node) {
                true => match node.child_by_field_name("argument") {
                    Some(receiver) => self.value(receiver),
                    None => self.push(Expression::Unknown),
                },
                false => self.unary(node),
            },
            "range_expression" => {
                let ends: Vec<ExpressionId> = named_children(node)
                    .into_iter()
                    .map(|end| self.value(end))
                    .collect();
                match ends[..] {
                    [from, to] => self.operator(from, "rangeTo", vec![plain_argument(to)]),
                    _ => self.push(Expression::Unknown),
                }
            }
            "index_expression" => {
                let (of, given) = self.indexed(node);
                self.operator(of, "get", given)
            }
            "assignment" => self.assignment(node),
            "if_expression" => self.if_expression(node),
            "when_expression" => self.when(node),
            "try_expression" => {
                let mut options = Vec::new();
                for part in named_children(node) {
                    let around = self.locals.len();
                    if part.kind() == "catch_block" {
                        let name = child_of_kind(part, "identifier").map(|n| self.name(n));
                        let held = type_child(part).map(|t| self.type_name(t));
                        if let (Some(name), Some(held)) = (name, held) {
                            let held = self.typed(held);
                            self.locals.push((name, held));
                        }
                    }
                    let block = match part.kind() {
                        "block" => Some(part),
                        _ => child_of_kind(part, "block"),
                    };
                    let value = block.and_then(|b| self.block(b));
                    options.extend(value.filter(|_| part.kind() != "finally_block"));
                    self.locals.truncate(around);
                }
                self.push(Expression::Either(options))
            }
            "lambda_literal" | "annotated_lambda" => self.lambda(node, Given::Nowhere),
            "anonymous_function" => {
                let around = self.locals.len();
                let (parameters, _, result) = self.function_parts(node);
                self.locals.truncate(around);
                let count = parameters.len() as u32;
                self.push(Expression::Lambda {
                    parameters: Some(count),
                    result,
                })
            }
            "object_literal" => self.object(node),
            "callable_reference" => {
                // `::open`, or `Cart?::open`.
                if let Some(name) = child_of_kind(node, "identifier") {
                    let of = type_child(node).map(|t| self.type_name(t));
                    self.callable(of, &self.name(name));
                }
                self.push(Expression::Unknown)
            }
            "property_declaration" => {
                self.local_property(node);
                self.push(Expression::Unknown)
            }
            "function_declaration" => {
                self.local_function(node);
                self.push(Expression::Unknown)
            }
            "class_declaration" | "object_declaration" => {
                let around = (self.scope, self.locals.len());
                let whole = self.object(node);
                self.scope = around.0;
                self.locals.truncate(around.1);
                if let Some(name) = node.child_by_field_name("name").map(|n| self.name(n)) {
                    let stands_for = match &self.file.expressions[whole as usize] {
                        Expression::Typed { type_name, .. } => type_name.clone(),
                        _ => TypeName::Unknown,
                    };
                    self.local_types.push((name.clone(), stands_for));
                    let held = match node.kind() {
                        "object_declaration" => whole,
                        _ => self.push(Expression::Lambda {
                            parameters: None,
                            result: Some(whole),
                        }),
                    };
                    self.locals.push((name, held));
                }
                self.push(Expression::Unknown)
            }
            "for_statement" => {
                self.for_statement(node);
                self.push(Expression::Unknown)
            }
            "while_statement" | "do_while_statement" => {
                let around = self.locals.len();
                let condition = node.child_by_field_name("condition");
                let mut narrowed = Vec::new();
                if let Some(condition) = condition {
                    self.value(condition);
                    narrowed = self.narrowed(condition, true);
                }
                self.locals.extend(narrowed);
                for part in named_children(node) {
                    if Some(part) != condition && part.kind() != "label" {
                        self.value(part);
                    }
                }
                self.locals.truncate(around);
                self.push(Expression::Unknown)
            }
            "return_expression" | "throw_expression" => {
                let label = node.child_by_field_name("label");
                for part in named_children(node) {
                    if Some(part) != label {
                        self.value(part);
                    }
                }
                self.push(Expression::Literal("Nothing".to_string()))
            }
            "block" => match self.block(node) {
                Some(last) => last,
                None => self.push(Expression::Unknown),
            },
            // The grammar takes these for names.
            "label" | "modifiers" | "annotation" | "line_comment" | "block_comment" => {
                self.push(Expression::Unknown)
            }
            _ => {
                self.visit(node);
                match self.text(node) {
                    "true" | "false" => self.boolean(),
                    "null" => self.push(Expression::Literal("Nothing".to_string())),
                    _ => self.push(Expression::Unknown),
                }
            }
        }
    }

    fn boolean(&mut self) -> ExpressionId {
        self.push(Expression::Literal("Boolean".to_string()))
    }

    fn field(&mut self, node: Node, field: &str) -> Option<ExpressionId> {
        let child = node.child_by_field_name(field)?;
        Some(self.value(child))
    }

    /// `of.name`, which `is_read` unless it is being called.
    fn navigation(&mut self, node: Node, is_read: bool) -> ExpressionId {
        let children = named_children(node);
        let [of, name] = children[..] else {
            self.visit(node);
            return self.push(Expression::Unknown);
        };
        let name = self.name(name);
        if child_of_kind(node, "::").is_some() {
            if name != "class" {
                match self.as_type(of) {
                    Some(named) => self.callable(Some(named), &name),
                    None => {
                        let of = self.value(of);
                        self.callable_of(of, &name);
                    }
                }
            }
            return self.push(Expression::Unknown);
        }
        let of = self.value(of);
        let id = self.push(Expression::Member {
            of,
            name: name.clone(),
        });
        if is_read {
            self.refer(EdgeKind::References, &name, id);
        }
        id
    }

    /// `Cart` in `Cart::open`, unless it is a variable.
    fn as_type(&self, node: Node) -> Option<TypeName> {
        let written = self.text(node);
        let is_path = written
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.');
        let first = written.split('.').next()?;
        let is_type_like = written
            .rsplit('.')
            .next()?
            .starts_with(|c: char| c.is_uppercase());
        (is_path && is_type_like && self.local(first).is_none()).then(|| TypeName::Named {
            path: written.split('.').map(str::to_string).collect(),
            arguments: Vec::new(),
        })
    }

    /// `::name`, or `of::name`.
    fn callable(&mut self, of: Option<TypeName>, name: &str) {
        match of {
            Some(of) => {
                let of = self.typed(of);
                self.callable_of(of, name);
            }
            None => {
                if self.local(name).is_none() {
                    let scope = self.scope;
                    let id = self.push(Expression::Callable {
                        of: None,
                        name: name.to_string(),
                        scope,
                    });
                    self.refer(EdgeKind::References, name, id);
                }
            }
        }
    }

    fn callable_of(&mut self, of: ExpressionId, name: &str) {
        let scope = self.scope;
        let id = self.push(Expression::Callable {
            of: Some(of),
            name: name.to_string(),
            scope,
        });
        self.refer(EdgeKind::References, name, id);
    }

    fn call(&mut self, node: Node) -> ExpressionId {
        // `open(1) { }` is written as `open(1)` being given a lambda.
        let mut function = node.named_child(0);
        let mut arguments = child_of_kind(node, "value_arguments");
        let mut types = child_of_kind(node, "type_arguments");
        let trailing = child_of_kind(node, "annotated_lambda");
        if let (Some(inner), None, Some(_)) = (function, arguments, trailing) {
            let is_open = inner.kind() == "call_expression"
                && child_of_kind(inner, "annotated_lambda").is_none();
            if is_open {
                function = inner.named_child(0);
                arguments = child_of_kind(inner, "value_arguments");
                types = child_of_kind(inner, "type_arguments");
            }
        }
        let Some(function) = function else {
            return self.push(Expression::Unknown);
        };
        let callee = match function.kind() {
            "identifier" => {
                let name = self.name(function);
                let local = self.local(&name);
                self.push(Expression::Name {
                    name,
                    scope: self.scope,
                    local,
                })
            }
            "navigation_expression" => self.navigation(function, false),
            _ => self.value(function),
        };
        let types = types.map(|t| self.type_arguments(t)).unwrap_or_default();
        let call = self.push(Expression::Unknown);
        let arguments = self.arguments(arguments, trailing, call);
        self.finish_call(call, callee, types, arguments, EdgeKind::Calls);
        call
    }

    fn arguments(
        &mut self,
        list: Option<Node>,
        trailing: Option<Node>,
        call: ExpressionId,
    ) -> Vec<Argument> {
        let mut found: Vec<Argument> = Vec::new();
        for argument in list.map(named_children).unwrap_or_default() {
            let is_named = child_of_kind(argument, "=").is_some();
            let parts = named_children(argument);
            let Some(&written) = parts.last() else {
                continue;
            };
            let is_spread =
                written.kind() == "spread_expression" || child_of_kind(argument, "*").is_some();
            let value = match written.kind() {
                "lambda_literal" | "annotated_lambda" => {
                    self.lambda(written, Given::To(call, found.len() as u32))
                }
                "spread_expression" => {
                    self.visit(written);
                    self.push(Expression::Unknown)
                }
                _ => self.value(written),
            };
            found.push(Argument {
                name: parts
                    .first()
                    .filter(|_| is_named)
                    .map(|name| self.name(*name)),
                value,
                is_trailing: false,
                is_spread,
            });
        }
        if let Some(lambda) = trailing {
            let value = self.lambda(lambda, Given::To(call, found.len() as u32));
            found.push(Argument {
                name: None,
                value,
                is_trailing: true,
                is_spread: false,
            });
        }
        found
    }

    fn finish_call(
        &mut self,
        call: ExpressionId,
        callee: ExpressionId,
        types: Vec<TypeName>,
        arguments: Vec<Argument>,
        kind: EdgeKind,
    ) {
        let name = match &self.file.expressions[callee as usize] {
            Expression::Name { name, .. } | Expression::Member { name, .. } => name.clone(),
            _ => "invoke".to_string(),
        };
        self.file.expressions[call as usize] = Expression::Call {
            callee,
            types,
            arguments,
            scope: self.scope,
        };
        self.refer(kind, &name, call);
    }

    /// The function an operator stands for. A reference only: with nothing known about what
    /// it is used on, it is most likely the language's own.
    fn operator(&mut self, on: ExpressionId, name: &str, arguments: Vec<Argument>) -> ExpressionId {
        let callee = self.push(Expression::Member {
            of: on,
            name: name.to_string(),
        });
        let call = self.push(Expression::Unknown);
        self.finish_call(call, callee, Vec::new(), arguments, EdgeKind::References);
        call
    }

    fn binary(&mut self, node: Node) -> ExpressionId {
        let operator = node
            .child_by_field_name("operator")
            .map_or("", |o| self.text(o));
        let left = self.field(node, "left");
        let around = self.locals.len();
        if let (true, Some(condition)) = (
            matches!(operator, "&&" | "||"),
            node.child_by_field_name("left"),
        ) {
            let narrowed = self.narrowed(condition, operator == "&&");
            self.locals.extend(narrowed);
        }
        let right = self.field(node, "right");
        self.locals.truncate(around);
        let (Some(left), Some(right)) = (left, right) else {
            return self.push(Expression::Unknown);
        };
        match operator {
            "?:" => self.push(Expression::Either(vec![left, right])),
            "==" | "!=" => {
                self.operator(left, "equals", vec![plain_argument(right)]);
                self.boolean()
            }
            "&&" | "||" | "===" | "!==" => self.boolean(),
            _ => match operator_function(operator) {
                Some(name) => {
                    let result = self.operator(left, name, vec![plain_argument(right)]);
                    match name {
                        "compareTo" => self.boolean(),
                        _ => result,
                    }
                }
                None => self.push(Expression::Unknown),
            },
        }
    }

    fn infix(&mut self, node: Node) -> ExpressionId {
        let children = named_children(node);
        let [left, name, right] = children[..] else {
            self.visit(node);
            return self.push(Expression::Unknown);
        };
        let of = self.value(left);
        let name = self.name(name);
        let callee = self.push(Expression::Member { of, name });
        let call = self.push(Expression::Unknown);
        let value = match right.kind() {
            "lambda_literal" | "annotated_lambda" => self.lambda(right, Given::To(call, 0)),
            _ => self.value(right),
        };
        let arguments = vec![plain_argument(value)];
        self.finish_call(call, callee, Vec::new(), arguments, EdgeKind::Calls);
        call
    }

    fn unary(&mut self, node: Node) -> ExpressionId {
        let Some(of) = self.field(node, "argument") else {
            self.visit(node);
            return self.push(Expression::Unknown);
        };
        let operator = node
            .child_by_field_name("operator")
            .map_or("", |o| self.text(o));
        match operator {
            "!!" => of,
            "-" => self.operator(of, "unaryMinus", Vec::new()),
            "+" => self.operator(of, "unaryPlus", Vec::new()),
            "!" => {
                self.operator(of, "not", Vec::new());
                self.boolean()
            }
            _ => match operator_function(operator) {
                Some(name) => self.operator(of, name, Vec::new()),
                None => of,
            },
        }
    }

    /// The parts of `of[given]`.
    fn indexed(&mut self, node: Node) -> (ExpressionId, Vec<Argument>) {
        let mut values = named_children(node)
            .into_iter()
            .map(|part| self.value(part))
            .collect::<Vec<_>>()
            .into_iter();
        let of = match values.next() {
            Some(of) => of,
            None => self.push(Expression::Unknown),
        };
        (of, values.map(plain_argument).collect())
    }

    fn assignment(&mut self, node: Node) -> ExpressionId {
        let operator = node
            .child_by_field_name("operator")
            .map_or("=", |o| self.text(o));
        let left = node.child_by_field_name("left");
        if let (Some(left), "=") = (left.filter(|l| l.kind() == "index_expression"), operator) {
            let (of, mut given) = self.indexed(left);
            if let Some(value) = self.field(node, "right") {
                given.push(plain_argument(value));
            }
            self.operator(of, "set", given);
            return self.push(Expression::Unknown);
        }
        let left = left.map(|l| self.value(l));
        let right = self.field(node, "right");
        if let (Some(left), Some(right), Some(name)) = (left, right, operator_function(operator)) {
            self.operator(left, name, vec![plain_argument(right)]);
            // `a += b` also is `a = a + b`.
            if let Some(name) = name.strip_suffix("Assign") {
                self.operator(left, name, vec![plain_argument(right)]);
            }
        }
        self.push(Expression::Unknown)
    }

    /// The names a condition says more about, when it holds (or doesn't): `cart is Open`.
    fn narrowed(&mut self, condition: Node, holds: bool) -> Vec<(String, ExpressionId)> {
        match condition.kind() {
            "parenthesized_expression" => match named_children(condition).first() {
                Some(inner) => self.narrowed(*inner, holds),
                None => Vec::new(),
            },
            "unary_expression" => {
                let operator = condition.child_by_field_name("operator");
                match condition.child_by_field_name("argument") {
                    Some(inner) if operator.is_some_and(|o| self.text(o) == "!") => {
                        self.narrowed(inner, !holds)
                    }
                    _ => Vec::new(),
                }
            }
            "binary_expression" => {
                let operator = condition
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                let mut found = Vec::new();
                if operator == if holds { "&&" } else { "||" } {
                    for side in ["left", "right"] {
                        if let Some(side) = condition.child_by_field_name(side) {
                            found.extend(self.narrowed(side, holds));
                        }
                    }
                }
                found
            }
            "is_expression" => {
                let is_negated = child_of_kind(condition, "!is").is_some();
                let left = condition.child_by_field_name("left");
                let right = condition.child_by_field_name("right");
                match (left, right) {
                    (Some(left), Some(right)) if holds != is_negated => {
                        self.known_as(left, right).into_iter().collect()
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// The name `node`, now known to be a `named`.
    fn known_as(&mut self, node: Node, named: Node) -> Option<(String, ExpressionId)> {
        if node.kind() != "identifier" {
            return None;
        }
        let named = self.type_name(named);
        let held = self.typed(named);
        Some((self.name(node), held))
    }

    fn if_expression(&mut self, node: Node) -> ExpressionId {
        let condition = node.child_by_field_name("condition");
        if let Some(condition) = condition {
            self.value(condition);
        }
        let around = self.locals.len();
        let mut options = Vec::new();
        let mut is_else = false;
        let mut leaves = false;
        let mut cursor = node.walk();
        for part in node.children(&mut cursor) {
            if part.kind() == "else" {
                is_else = true;
            }
            if !part.is_named() || part.is_extra() || Some(part) == condition {
                continue;
            }
            if let Some(condition) = condition {
                let narrowed = self.narrowed(condition, !is_else);
                self.locals.extend(narrowed);
            }
            options.push(self.value(part));
            self.locals.truncate(around);
            leaves |= !is_else && always_leaves(part);
        }
        // `if (cart !is Open) return`: from here on it is one.
        if let (Some(condition), true, false) = (condition, leaves, is_else) {
            let narrowed = self.narrowed(condition, false);
            self.locals.extend(narrowed);
        }
        self.push(Expression::Either(options))
    }

    fn when(&mut self, node: Node) -> ExpressionId {
        let around = self.locals.len();
        let subject = child_of_kind(node, "when_subject").map(named_children);
        let mut subject_name = None;
        for part in subject.unwrap_or_default() {
            match part.kind() {
                "variable_declaration" => {
                    subject_name = child_of_kind(part, "identifier");
                }
                "annotation" => {}
                _ => {
                    let held = self.value(part);
                    match subject_name {
                        Some(name) => {
                            let name = self.name(name);
                            self.locals.push((name, held));
                        }
                        None => subject_name = Some(part),
                    }
                }
            }
        }
        let mut options = Vec::new();
        for entry in named_children(node) {
            if entry.kind() != "when_entry" {
                continue;
            }
            let in_entry = self.locals.len();
            let mut cursor = entry.walk();
            let conditions: Vec<Node> = entry
                .children_by_field_name("condition", &mut cursor)
                .filter(|c| c.is_named())
                .collect();
            // `is Box if box.isFull()`: the second only counts once the first holds.
            let is_guarded = matches!(conditions[..], [first, guard]
                if self.source[first.end_byte()..guard.start_byte()].trim_start().starts_with("if"));
            let mut narrowed = Vec::new();
            for condition in &conditions {
                if is_guarded {
                    self.locals.append(&mut narrowed);
                }
                match condition.kind() {
                    "type_test" => {
                        let is_negated = self.text(*condition).starts_with('!');
                        if let (Some(name), Some(named), false) =
                            (subject_name, type_child(*condition), is_negated)
                        {
                            narrowed.extend(self.known_as(name, named));
                        }
                    }
                    "range_test" => self.visit(*condition),
                    _ => {
                        self.value(*condition);
                        narrowed.extend(self.narrowed(*condition, true));
                    }
                }
            }
            if conditions.len() == 1 || is_guarded {
                self.locals.extend(narrowed);
            }
            for part in named_children(entry) {
                if !conditions.contains(&part) {
                    options.push(self.value(part));
                }
            }
            self.locals.truncate(in_entry);
        }
        self.locals.truncate(around);
        self.push(Expression::Either(options))
    }

    /// Walks what something of the type `stated` is set to.
    fn value_as(&mut self, node: Node, stated: Option<&TypeName>) -> ExpressionId {
        match (node.kind(), stated) {
            ("lambda_literal" | "annotated_lambda", Some(stated)) => {
                self.lambda(node, Given::As(stated.clone()))
            }
            _ => self.value(node),
        }
    }

    fn lambda(&mut self, node: Node, given: Given) -> ExpressionId {
        let literal = match node.kind() {
            "annotated_lambda" => child_of_kind(node, "lambda_literal").unwrap_or(node),
            _ => node,
        };
        let around = (self.scope, self.locals.len());
        match &given {
            Given::To(call, argument) => self.enter(Within::Lambda {
                call: *call,
                argument: *argument,
            }),
            Given::As(stated) => self.enter(Within::Stated(stated.clone())),
            Given::Nowhere => {}
        }
        let outside = around.0;
        let parameters = child_of_kind(literal, "lambda_parameters");
        let mut count = None;
        let held = |references: &mut Self, index: usize| {
            let index = index as u32;
            references.push(match &given {
                Given::To(call, argument) => Expression::LambdaParameter {
                    call: *call,
                    argument: *argument,
                    index,
                },
                Given::As(stated) => Expression::StatedParameter {
                    of: stated.clone(),
                    index,
                    scope: outside,
                },
                Given::Nowhere => Expression::Unknown,
            })
        };
        match parameters {
            Some(parameters) => {
                let parameters = named_children(parameters);
                count = Some(parameters.len() as u32);
                for (index, parameter) in parameters.into_iter().enumerate() {
                    let whole = held(self, index);
                    if parameter.kind() == "multi_variable_declaration" {
                        self.take_apart(parameter, whole);
                    } else {
                        self.declare(parameter, whole);
                    }
                }
            }
            None => {
                let it = held(self, 0);
                self.locals.push(("it".to_string(), it));
            }
        }
        let mut result = None;
        for statement in named_children(literal) {
            if statement.kind() != "lambda_parameters" {
                result = Some(self.value(statement));
            }
        }
        self.scope = around.0;
        self.locals.truncate(around.1);
        self.push(Expression::Lambda {
            parameters: count,
            result,
        })
    }

    /// Declares the variable `node`, which holds `held` unless it states another type.
    fn declare(&mut self, node: Node, held: ExpressionId) {
        let Some(name) = child_of_kind(node, "identifier") else {
            return;
        };
        let held = match type_child(node) {
            Some(stated) => {
                let stated = self.type_name(stated);
                self.typed(stated)
            }
            None => held,
        };
        let name = self.name(name);
        self.locals.push((name, held));
    }

    fn take_apart(&mut self, variables: Node, whole: ExpressionId) {
        for (index, variable) in named_children(variables).into_iter().enumerate() {
            if self.text(variable) != "_" {
                let part = self.component(whole, index);
                self.declare(variable, part);
            }
        }
    }

    fn local_property(&mut self, node: Node) {
        let (_, held) = self.held_by_property(node, None);
        let held = match held {
            Some(held) => held,
            None => self.push(Expression::Unknown),
        };
        if let Some(several) = child_of_kind(node, "multi_variable_declaration") {
            self.take_apart(several, held);
        } else if let Some(variable) = child_of_kind(node, "variable_declaration") {
            self.declare(variable, held);
        }
    }

    /// A function in a function. Its calls are the outer one's.
    fn local_function(&mut self, node: Node) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let name = self.name(name);
        // It can call itself.
        let own = self.push(Expression::Unknown);
        self.locals.push((name.clone(), own));
        let around = (self.scope, self.locals.len());
        if let Some(receiver) = receiver_type(node) {
            let receiver = self.type_name(receiver);
            self.enter(Within::Anonymous(vec![receiver]));
        }
        let (parameters, stated, value) = self.function_parts(node);
        self.scope = around.0;
        self.locals.truncate(around.1);
        let result = match stated {
            Some(stated) => Some(self.typed(stated)),
            None => value,
        };
        self.file.expressions[own as usize] = Expression::Lambda {
            parameters: Some(parameters.len() as u32),
            result,
        };
    }

    /// An object without a name, or a type in a function. The calls in it belong to the
    /// function around it.
    fn object(&mut self, node: Node) -> ExpressionId {
        let around = (self.scope, self.locals.len());
        let supertypes = self.supertypes(node);
        let whole = supertypes.first().cloned().unwrap_or(TypeName::Unknown);
        self.enter(Within::Anonymous(supertypes));
        for parameter in constructor_parameters(node) {
            let unknown = self.push(Expression::Unknown);
            self.declare(parameter, unknown);
        }
        for body in ["class_body", "enum_class_body"] {
            for member in child_of_kind(node, body)
                .map(named_children)
                .unwrap_or_default()
            {
                match member.kind() {
                    "secondary_constructor" => self.secondary_constructor(member),
                    "companion_object" => {
                        self.object(member);
                    }
                    "property_declaration" => {
                        self.local_property(member);
                        for part in ["getter", "setter"] {
                            let body = child_of_kind(member, part)
                                .and_then(|p| child_of_kind(p, "function_body"));
                            if let Some(body) = body {
                                self.body(body, None);
                            }
                        }
                    }
                    _ => {
                        self.value(member);
                    }
                }
            }
        }
        self.scope = around.0;
        self.locals.truncate(around.1);
        self.typed(whole)
    }

    fn for_statement(&mut self, node: Node) {
        let around = self.locals.len();
        let mut variable = None;
        let mut over = None;
        for part in named_children(node) {
            match part.kind() {
                "variable_declaration" | "multi_variable_declaration" => variable = Some(part),
                "annotation" | "label" => {}
                _ if over.is_none() => {
                    let of = self.value(part);
                    over = Some(of);
                    self.operator(of, "iterator", Vec::new());
                    let each = self.push(Expression::Element(of));
                    match variable {
                        Some(v) if v.kind() == "multi_variable_declaration" => {
                            self.take_apart(v, each);
                        }
                        Some(v) => self.declare(v, each),
                        None => {}
                    }
                }
                _ => {
                    self.value(part);
                }
            }
        }
        self.locals.truncate(around);
    }
}

/// Whether this is the `!cart` the grammar finds in `!cart.isEmpty()`, where the `!` is for
/// what the call gives back.
fn is_receiver_of_negated(unary: Node) -> bool {
    let is_prefix = unary.child(0).is_some_and(|first| !first.is_named());
    let is_receiver = unary.parent().is_some_and(|parent| {
        matches!(
            parent.kind(),
            "navigation_expression" | "call_expression" | "index_expression"
        ) && parent.child(0) == Some(unary)
    });
    is_prefix && is_receiver
}

/// Where a lambda goes, which says what it is given in turn.
enum Given {
    /// To a call, as its argument of that number.
    To(ExpressionId, u32),
    /// To something of this type.
    As(TypeName),
    Nowhere,
}

fn plain_argument(value: ExpressionId) -> Argument {
    Argument {
        name: None,
        value,
        is_trailing: false,
        is_spread: false,
    }
}

fn array_of(type_name: TypeName) -> TypeName {
    TypeName::Named {
        path: vec!["Array".to_string()],
        arguments: vec![type_name],
    }
}

/// Whether code never goes on behind this: it returns, throws or leaves the loop.
fn always_leaves(node: Node) -> bool {
    match node.kind() {
        "return_expression" | "throw_expression" => true,
        "block" => named_children(node)
            .last()
            .is_some_and(|l| always_leaves(*l)),
        _ => false,
    }
}
