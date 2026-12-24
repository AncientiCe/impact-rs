//! What an expression is made of, for the linker to find its type (see
//! `impact_core::receivers`), and what the declarations of a file say about types.

use std::collections::HashMap;
use std::rc::Rc;

use impact_core::receivers::{Argument, Fact, Says, Value, Written};
use impact_core::visible::Given;
use impact_core::{EdgeKind, Mode, RefDecl, RefTarget};
use tree_sitter::Node;

use crate::references::{
    arguments, attribute_arguments, is_implicit, really_called, taken_apart, Around, Reader,
};
use crate::{child_of_kind, declared_name, first_identifier, is_call, named_children, parameters};
use crate::{is_extension, mode, text, Parameter};

/// How many variables set to each other are followed.
const MAX_VARIABLES: usize = 8;

/// The statements of a block by the names they bind.
pub(crate) type Bindings<'t> = HashMap<&'t str, Vec<Node<'t>>>;

/// One of the things a `let` declares: the names, the stated type and the value.
type Declaration<'t> = (Node<'t>, Option<Node<'t>>, Option<Node<'t>>);

/// Reads the types that a function with these type parameters writes.
pub(crate) struct Types<'t> {
    pub(crate) source: &'t str,
    /// Its type parameters, with what they have to be.
    generics: Vec<(String, Written)>,
}

impl<'t> Types<'t> {
    pub(crate) fn new(source: &'t str) -> Self {
        Self {
            source,
            generics: Vec::new(),
        }
    }

    /// The type parameters of a declaration, with what they have to be.
    pub(crate) fn parameters_of(&self, declaration: Node<'t>) -> Vec<(String, Written)> {
        let list = child_of_kind(declaration, "type_parameters");
        let mut found: Vec<(String, Written)> = list
            .map(named_children)
            .into_iter()
            .flatten()
            .filter(|p| p.kind() == "type_parameter")
            .filter_map(|p| {
                let name = named_children(p).into_iter().next()?;
                let bound = p.child_by_field_name("name").map(|b| self.written(b));
                let bound = bound.unwrap_or(Written::Unknown);
                Some((text(name, self.source).to_string(), bound))
            })
            .collect();
        let constraints = child_of_kind(declaration, "type_constraints").map(named_children);
        for constraint in constraints.into_iter().flatten() {
            let Some(constraint) = constraint.named_child(0) else {
                continue;
            };
            let of = constraint.child_by_field_name("constrained_type");
            let bound = constraint.child_by_field_name("name");
            if let (Some(of), Some(bound)) = (of, bound) {
                let of = text(of, self.source);
                if let Some((_, own)) = found.iter_mut().find(|(name, _)| name == of) {
                    *own = self.written(bound);
                }
            }
        }
        found
    }

    /// The types a declaration says it extends.
    fn extended(&self, declaration: Node<'t>) -> Vec<Written> {
        named_children(declaration)
            .into_iter()
            .filter(|c| c.kind() == "inheritance_specifier")
            .filter_map(|c| c.child_by_field_name("inherits_from"))
            .map(|c| self.written(c))
            .collect()
    }

    pub(crate) fn enter(&mut self, function: Node<'t>) {
        let own = self.parameters_of(function);
        self.generics.extend(own);
    }

    /// Looks at the type parameters from outside, where a call decides what they stand for.
    fn leave_open(&mut self) {
        for (_, bound) in &mut self.generics {
            *bound = Written::AnyOf(Box::new(bound.clone()));
        }
    }

    pub(crate) fn written(&self, node: Node<'t>) -> Written {
        let first = |node: Node<'t>| match named_children(node).last() {
            Some(inner) => self.written(*inner),
            None => Written::Unknown,
        };
        match node.kind() {
            "user_type" => self.named(node),
            "type_identifier" | "simple_identifier" => self.by_name(text(node, self.source)),
            "array_type" => Written::Named("Array".to_string(), vec![first(node)]),
            "dictionary_type" => {
                let parts = named_children(node).into_iter();
                let parts = parts.map(|part| self.written(part)).collect();
                Written::Named("Dictionary".to_string(), parts)
            }
            "optional_type" => match node.child_by_field_name("wrapped") {
                Some(wrapped) => self.written(wrapped),
                None => first(node),
            },
            "tuple_type" => {
                let mut items: Vec<(String, Written)> = named_children(node)
                    .into_iter()
                    .filter(|item| item.kind() == "tuple_type_item")
                    .map(|item| {
                        let parts = named_children(item);
                        let label = parts.first().filter(|p| p.kind() == "simple_identifier");
                        let label = label.map_or("", |l| text(*l, self.source));
                        (label.to_string(), first(item))
                    })
                    .collect();
                match items.len() {
                    1 => items.remove(0).1,
                    _ => Written::Tuple(items),
                }
            }
            "function_type" => {
                let takes = node.child_by_field_name("params");
                let is_list = takes.is_some_and(|takes| takes.kind() == "tuple_type");
                let takes = match attribute_before(node).filter(|_| !is_list) {
                    Some(attribute) => {
                        let given = named_children(attribute).into_iter().skip(1);
                        given.map(|part| self.written_as_value(part)).collect()
                    }
                    None => {
                        let takes = takes.map(named_children).into_iter().flatten();
                        let takes = takes.filter(|item| item.kind() == "tuple_type_item");
                        takes.map(first).collect()
                    }
                };
                Written::Function(takes, Box::new(first(node)))
            }
            "protocol_composition_type" => {
                let parts = named_children(node).into_iter();
                Written::All(parts.map(|part| self.written(part)).collect())
            }
            "existential_type" | "opaque_type" | "type_annotation" => first(node),
            _ => Written::Unknown,
        }
    }

    /// A type that the grammar takes for an expression.
    fn written_as_value(&self, node: Node<'t>) -> Written {
        match node.kind() {
            "simple_identifier" => self.by_name(text(node, self.source)),
            "navigation_expression" => {
                Written::Named(text(node, self.source).replace('.', "::"), Vec::new())
            }
            "array_literal" => match &named_children(node)[..] {
                [element] => {
                    Written::Named("Array".to_string(), vec![self.written_as_value(*element)])
                }
                _ => Written::Unknown,
            },
            _ => Written::Unknown,
        }
    }

    fn by_name(&self, name: &str) -> Written {
        match self.generics.iter().rev().find(|(own, _)| own == name) {
            Some((_, bound)) => bound.clone(),
            None => Written::Named(name.to_string(), Vec::new()),
        }
    }

    fn named(&self, node: Node<'t>) -> Written {
        let mut path = Vec::new();
        let mut arguments = Vec::new();
        for part in named_children(node) {
            match part.kind() {
                "type_identifier" => path.push(text(part, self.source)),
                "type_arguments" => {
                    let given = named_children(part).into_iter();
                    arguments = given.map(|a| self.written(a)).collect();
                }
                _ => {}
            }
        }
        match &path[..] {
            [only] if arguments.is_empty() => self.by_name(only),
            [of @ .., "Type" | "Protocol"] if !of.is_empty() => Written::Unknown,
            [] => Written::Unknown,
            _ => Written::Named(path.join("::"), arguments),
        }
    }
}

/// The attribute right in front of a type. In `@escaping (Row) async -> Void` the grammar
/// takes what the function is given for what the attribute is.
fn attribute_before(of: Node) -> Option<Node> {
    let modifiers = of.prev_named_sibling()?;
    let attribute = named_children(modifiers).pop()?;
    (attribute.kind() == "attribute").then_some(attribute)
}

/// The type a function says it gives.
fn result(function: Node) -> Option<Node> {
    let mut cursor = function.walk();
    let children: Vec<Node> = function.children(&mut cursor).collect();
    let mut behind = children
        .into_iter()
        .skip_while(|child| child.kind() != "->")
        .skip(1);
    behind.find(Node::is_named)
}

/// What each `let a: Cart, b = 2` declares.
fn declarations(property: Node) -> Vec<Declaration> {
    let mut found: Vec<Declaration> = Vec::new();
    let mut cursor = property.walk();
    let children: Vec<Node> = property.children(&mut cursor).collect();
    for (at, child) in children.into_iter().enumerate() {
        let field = property.field_name_for_child(at as u32);
        match (child.kind(), field, found.last_mut()) {
            ("pattern", Some("name"), _) => found.push((child, None, None)),
            ("type_annotation", _, Some(last)) => last.1 = Some(child),
            (_, Some("value"), Some(last)) => last.2 = Some(child),
            _ => {}
        }
    }
    found
}

impl<'t> Reader<'t> {
    /// Writes down what a declaration outside every function says about types.
    pub(crate) fn note(&mut self, node: Node<'t>, around: &Around<'t>) {
        let depth = self.stack.len();
        let parent = depth.checked_sub(2).map_or("", |at| self.stack[at].kind());
        let is_outside = matches!(
            parent,
            "source_file" | "class_body" | "enum_class_body" | "protocol_body" | "ERROR"
        );
        if !is_outside {
            return;
        }
        let mut types = Types::new(self.source);
        match node.kind() {
            "class_declaration" | "protocol_declaration" => {
                let name = around.types.first().cloned().unwrap_or_default();
                let short = name.rsplit("::").next().unwrap_or_default().to_string();
                // The type parameters of an extension are those of the type.
                let parameters = types.parameters_of(node);
                let extended = types.extended(node);
                self.fact(around, &short, Says::Extends(parameters, extended));
            }
            "function_declaration"
            | "init_declaration"
            | "subscript_declaration"
            | "protocol_function_declaration" => {
                types.enter(node);
                let takes = taken(node, &types);
                let (name, gives) = match node.kind() {
                    "init_declaration" => ("init", Value::Own),
                    kind => {
                        types.leave_open();
                        let gives = result(node).map(|of| Value::Of(types.written(of)));
                        let name = match kind {
                            "subscript_declaration" => "subscript",
                            _ => declared_name(node, self.source).unwrap_or_default(),
                        };
                        (name, gives.unwrap_or(Value::Unknown))
                    }
                };
                self.fact(around, name, Says::Gives(takes, gives));
            }
            "property_declaration" => {
                for (pattern, stated, value) in declarations(node) {
                    let Some(name) = first_identifier(pattern) else {
                        continue;
                    };
                    let held = match (stated, value) {
                        (Some(stated), _) => Value::Of(types.written(stated)),
                        (None, Some(value)) => self.value(value, depth, MAX_VARIABLES),
                        _ => Value::Unknown,
                    };
                    self.fact(around, text(name, self.source), Says::Holds(held));
                }
            }
            "protocol_property_declaration" => {
                let stated = child_of_kind(node, "type_annotation");
                let name = node.child_by_field_name("name").and_then(first_identifier);
                if let (Some(stated), Some(name)) = (stated, name) {
                    let held = Value::Of(types.written(stated));
                    self.fact(around, text(name, self.source), Says::Holds(held));
                }
            }
            "typealias_declaration" | "associatedtype_declaration" => {
                let children = named_children(node);
                let name = children.iter().find(|c| c.kind() == "type_identifier");
                let means = children.iter().rfind(|c| Some(*c) != name);
                if let Some(name) = name {
                    let means = means.map_or(Written::Unknown, |means| types.written(*means));
                    self.fact(around, text(*name, self.source), Says::Means(means));
                }
            }
            "enum_entry" => self.cases(node, around, &types),
            _ => {}
        }
    }

    fn cases(&mut self, entry: Node<'t>, around: &Around<'t>, types: &Types<'t>) {
        let mut found: Vec<(&str, Option<Node>)> = Vec::new();
        for child in named_children(entry) {
            match child.kind() {
                "simple_identifier" => found.push((text(child, self.source), None)),
                "enum_type_parameters" => {
                    if let Some(last) = found.last_mut() {
                        last.1 = Some(child);
                    }
                }
                _ => {}
            }
        }
        for (name, payload) in found {
            let says = match payload {
                None => Says::Holds(Value::Own),
                Some(payload) => {
                    let mut label = "_";
                    let mut takes = Vec::new();
                    for part in named_children(payload) {
                        if part.kind() == "simple_identifier" {
                            label = text(part, self.source);
                            continue;
                        }
                        let shape = impact_core::ParameterShape {
                            label: std::mem::replace(&mut label, "_").to_string(),
                            is_optional: Some(false),
                            is_variadic: false,
                            is_function: false,
                            is_async: false,
                        };
                        takes.push((shape, types.written(part)));
                    }
                    Says::Gives(takes, Value::Own)
                }
            };
            self.fact(around, name, says);
        }
    }

    fn fact(&mut self, around: &Around<'t>, name: &str, says: Says) {
        self.found.push(RefDecl {
            from_qualified_path: around.symbol.to_string(),
            to_name: name.trim_matches('`').to_string(),
            kind: EdgeKind::HasType,
            to_target: RefTarget::Fact(Box::new(Fact {
                module: self.module.clone(),
                types: around.types.clone(),
                says,
            })),
        });
    }

    /// `self`. In an extension that says what the type is made of, as in
    /// `extension Collection<Row>` and `extension Array where Element == Row`, it is that.
    fn own(&self, depth: usize) -> Value {
        let mut around = self.stack[..depth].iter().rev();
        let extension = around.find(|n| n.kind() == "class_declaration");
        let Some(extension) = extension.filter(|n| is_extension(**n)) else {
            return Value::Own;
        };
        let types = Types::new(self.source);
        let name = extension.child_by_field_name("name");
        let written = name.map_or(Written::Unknown, |name| types.written(name));
        let Written::Named(name, mut arguments) = written else {
            return Value::Own;
        };
        if arguments.is_empty() {
            let constraints = child_of_kind(*extension, "type_constraints");
            let constraints = constraints.map(named_children).into_iter().flatten();
            let element = constraints
                .filter_map(|c| child_of_kind(c, "equality_constraint"))
                .find(|c| {
                    let of = c.child_by_field_name("constrained_type");
                    of.is_some_and(|of| text(of, self.source) == "Element")
                });
            let element = element.and_then(|c| c.child_by_field_name("name"));
            arguments.extend(element.map(|element| types.written(element)));
        }
        match arguments.is_empty() {
            true => Value::Own,
            false => Value::Of(Written::Named(name, arguments)),
        }
    }

    /// `node`, read right now.
    pub(crate) fn value_here(&self, node: Node<'t>) -> Value {
        self.value(node, self.stack.len(), MAX_VARIABLES)
    }

    /// `node`, which is somewhere inside the first `depth` nodes that are being read.
    fn value(&self, node: Node<'t>, depth: usize, fuel: usize) -> Value {
        let inner = |field: &str| match node.child_by_field_name(field) {
            Some(inner) => self.value(inner, depth, fuel),
            None => Value::Unknown,
        };
        let library = |name: &str| Value::Of(Written::Named(name.to_string(), Vec::new()));
        match node.kind() {
            "simple_identifier" => {
                let name = text(node, self.source);
                match self.variable(name, node.start_byte(), depth, fuel) {
                    Some(value) => value,
                    None if name.starts_with('$') || self.is_unparsed(depth) => Value::Unknown,
                    None => Value::Name(name.trim_matches('`').to_string()),
                }
            }
            "self_expression" => self.own(depth),
            "super_expression" => Value::Base,
            "user_type" => Value::Type(self.types(depth).written(node)),
            "navigation_expression" => {
                let suffix = node.child_by_field_name("suffix");
                let name = suffix.and_then(|s| s.child_by_field_name("suffix"));
                // `"a" + b.c` is parsed as `("a" + b).c`.
                let of = node.child_by_field_name("target").map(really_called);
                let of = of.map_or(Value::Unknown, |of| self.value(of, depth, fuel));
                match (of, name) {
                    (Value::Unknown, _) | (_, None) => Value::Unknown,
                    (of, Some(name)) => {
                        let name = text(name, self.source).trim_matches('`');
                        Value::Member(Box::new(of), name.to_string())
                    }
                }
            }
            "tuple_expression" => match &named_children(node)[..] {
                [only] => self.value(*only, depth, fuel),
                _ => Value::Unknown,
            },
            "as_expression" => match node.child_by_field_name("name") {
                Some(of) => Value::Of(self.types(depth).written(of)),
                None => Value::Unknown,
            },
            "try_expression" | "await_expression" => inner("expr"),
            "postfix_expression" => inner("target"),
            "nil_coalescing_expression" => {
                Value::Either(Box::new(inner("value")), Box::new(inner("if_nil")))
            }
            "ternary_expression" => {
                Value::Either(Box::new(inner("if_true")), Box::new(inner("if_false")))
            }
            "additive_expression" | "multiplicative_expression" => inner("lhs"),
            "comparison_expression"
            | "equality_expression"
            | "conjunction_expression"
            | "disjunction_expression"
            | "boolean_literal" => library("Bool"),
            "line_string_literal" | "multi_line_string_literal" | "raw_string_literal" => {
                library("String")
            }
            "integer_literal" => library("Int"),
            "range_expression" if node.child_by_field_name("end").is_some() => {
                match text(node, self.source).contains("..<") {
                    true => library("Range"),
                    false => library("ClosedRange"),
                }
            }
            "real_literal" => library("Double"),
            "array_literal" => match node.child_by_field_name("element") {
                Some(first) => Value::List(Box::new(self.value(first, depth, fuel))),
                None => library("Array"),
            },
            "dictionary_literal" => library("Dictionary"),
            _ if is_call(node) => self.called_value(node, depth, fuel),
            // `rows[0]`
            "call_expression" => {
                let children = named_children(node);
                let [of, suffix, ..] = &children[..] else {
                    return Value::Unknown;
                };
                let of = self.value(really_called(*of), depth, fuel);
                let given = arguments(&[*suffix], self.source);
                let is_range = given.iter().any(|(_, argument)| {
                    let value = argument.child_by_field_name("value");
                    value.is_some_and(|v| v.kind().ends_with("range_expression"))
                });
                match of {
                    Value::Unknown => Value::Unknown,
                    of if is_range => of,
                    of => {
                        let given = given.into_iter().map(|(given, _)| given).collect();
                        Value::Index(Box::new(of), given)
                    }
                }
            }
            _ => Value::Unknown,
        }
    }

    fn called_value(&self, node: Node<'t>, depth: usize, fuel: usize) -> Value {
        let Some((callee, behind)) = taken_apart(node) else {
            return Value::Unknown;
        };
        let callee = really_called(callee);
        // `[Row]()`
        if callee.kind() == "array_literal" {
            let element = callee.child_by_field_name("element");
            let element = element.map(|e| self.types(depth).written(e));
            let element = element.into_iter().collect();
            return Value::Of(Written::Named("Array".to_string(), element));
        }
        let name = match callee.kind() {
            "simple_identifier" => text(callee, self.source),
            _ => "",
        };
        // A variable can be called what a function is, `let next = next()`.
        let is_variable = self.locals_can_be_called(name, depth);
        let of = match name {
            "" => self.value(callee, depth, fuel),
            _ if is_variable || self.is_local_type(name, callee) => self.value(callee, depth, fuel),
            _ => Value::Name(name.trim_matches('`').to_string()),
        };
        if of == Value::Unknown {
            return of;
        }
        let given = arguments(&behind, self.source).into_iter();
        Value::Call(Box::new(of), given.map(|(given, _)| given).collect())
    }

    /// Whether the code there is what the parser couldn't make sense of, so that what declares
    /// a name can't be seen.
    fn is_unparsed(&self, depth: usize) -> bool {
        let mut around = self.stack[..depth].iter().rev();
        let nearest = around.find(|n| n.is_error() || is_function(**n));
        nearest.is_some_and(Node::is_error)
    }

    /// The type parameter called `name` of a function or type around.
    pub(crate) fn type_parameter(&self, name: &str) -> Option<Value> {
        let types = self.types(self.stack.len());
        let mut own = types.generics.iter().rev();
        if let Some((_, bound)) = own.find(|(own, _)| own == name) {
            return Some(Value::Type(bound.clone()));
        }
        let mut around = self.stack.iter();
        let is_own = around.any(|n| {
            n.kind() == "class_declaration"
                && types.parameters_of(*n).iter().any(|(own, _)| own == name)
        });
        is_own.then(|| Value::Type(Written::Named(name.to_string(), Vec::new())))
    }

    /// Whether `name`, written at `node`, is a type that the function around declares.
    pub(crate) fn is_local_type(&self, name: &str, node: Node<'t>) -> bool {
        let blocks = self.stack.iter().filter(|n| n.kind() == "statements");
        blocks
            .filter(|block| block.byte_range().contains(&node.start_byte()))
            .any(|block| {
                let bindings = self.bindings(*block);
                let mut own = bindings.get(name).into_iter().flatten();
                own.any(|n| n.kind() == "class_declaration")
            })
    }

    /// Whether a function or closure that a function's code declares has this name.
    fn locals_can_be_called(&self, name: &str, depth: usize) -> bool {
        self.stack[..depth]
            .iter()
            .rev()
            .filter_map(|node| self.function_locals.get(&node.id()))
            .any(|locals| locals.get(name) == Some(&true))
    }

    /// The types that can be written inside the first `depth` nodes.
    fn types(&self, depth: usize) -> Types<'t> {
        let mut types = Types::new(self.source);
        for node in &self.stack[..depth] {
            if is_function(*node) {
                types.enter(*node);
            }
        }
        types
    }

    /// `value`, for what variables are set to: it is worked out once for all their uses.
    fn set_to(&self, node: Node<'t>, depth: usize, fuel: usize) -> Value {
        let key = (node.id(), fuel);
        if let Some(known) = self.values.borrow().get(&key) {
            return known.clone();
        }
        let value = self.value(node, depth, fuel);
        self.values.borrow_mut().insert(key, value.clone());
        value
    }

    /// What the variable `name` holds at `position`, or `None` if the function has none.
    fn variable(&self, name: &str, position: usize, depth: usize, fuel: usize) -> Option<Value> {
        let next = fuel.checked_sub(1);
        for at in (0..depth.min(self.stack.len())).rev() {
            let around = self.stack[at];
            // What is set there can itself use what is around it.
            let value = |node: Node<'t>| match next {
                Some(fuel) => self.set_to(node, at + 1, fuel),
                None => Value::Unknown,
            };
            let found = match around.kind() {
                "class_declaration" | "protocol_declaration" => return None,
                "statements" => {
                    let binding = self.bindings(around);
                    let before = binding.get(name).into_iter().flatten().rev().copied();
                    // What a `guard` sets can be used in the rest of it.
                    let mut before = before.filter(|child| match child.kind() {
                        "guard_statement" => child.start_byte() < position,
                        _ => child.end_byte() <= position,
                    });
                    before.find_map(|child| match child.kind() {
                        // It isn't indexed. What it extends can be.
                        "class_declaration" => Some(Value::Type(Written::All(
                            self.types(at + 1).extended(child),
                        ))),
                        "property_declaration" => self.bound_by(child, name, at + 1, &value),
                        "guard_statement" => {
                            self.condition(child, name, position, at + 1, &value, fuel)
                        }
                        "function_declaration"
                            if declared_name(child, self.source) == Some(name) =>
                        {
                            let mut types = self.types(at + 1);
                            types.enter(child);
                            let gives = result(child).map(|of| types.written(of));
                            let takes = taken(child, &types).into_iter().map(|(_, of)| of);
                            Some(Value::Of(Written::Function(
                                takes.collect(),
                                Box::new(gives.unwrap_or(Written::Unknown)),
                            )))
                        }
                        _ => None,
                    })
                }
                "if_statement" | "while_statement" | "guard_statement" => {
                    self.condition(around, name, position, at + 1, &value, fuel)
                }
                "for_statement" => around
                    .child_by_field_name("collection")
                    .filter(|collection| collection.end_byte() <= position)
                    .and_then(|collection| {
                        let item = around.child_by_field_name("item")?;
                        let stated = child_of_kind(around, "type_annotation");
                        let of = match stated {
                            Some(stated) => Value::Of(self.types(at + 1).written(stated)),
                            None => Value::Element(Box::new(value(collection))),
                        };
                        self.bound(item, name, of, at + 1)
                    }),
                "switch_entry" => {
                    let subject = self.stack[..at].last();
                    let subject = subject.and_then(|s| s.child_by_field_name("expr"));
                    // It can be called what the case calls a part of it.
                    let of = match (subject, next) {
                        (Some(subject), Some(fuel)) => self.set_to(subject, at, fuel),
                        _ => Value::Unknown,
                    };
                    named_children(around)
                        .into_iter()
                        .filter(|c| c.kind() == "switch_pattern")
                        .filter_map(|c| c.named_child(0))
                        .find_map(|pattern| self.bound(pattern, name, of.clone(), at + 1))
                }
                "catch_block" => {
                    let pattern = around.child_by_field_name("error");
                    let bound = pattern.and_then(|p| self.bound(p, name, Value::Unknown, at + 1));
                    bound.or((name == "error").then_some(Value::Unknown))
                }
                "lambda_literal" => self.closure_parameter(around, name, at, next),
                "property_declaration" if matches!(name, "newValue" | "oldValue") => {
                    let stated = child_of_kind(around, "type_annotation");
                    Some(stated.map_or(Value::Unknown, |stated| {
                        Value::Of(self.types(at + 1).written(stated))
                    }))
                }
                _ if is_function(around) => {
                    let types = self.types(at + 1);
                    let own = parameters(around, self.source).into_iter();
                    let mut own = own.filter(|p| p.name == name);
                    own.next().map(|p| Value::Of(parameter_type(&p, &types)))
                }
                _ => None,
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// The statements right in `block` that give something a name, by the name.
    fn bindings(&self, block: Node<'t>) -> Rc<Bindings<'t>> {
        if let Some(known) = self.bindings.borrow().get(&block.id()) {
            return known.clone();
        }
        let mut found = Bindings::new();
        for child in named_children(block) {
            let mut names = Vec::new();
            match child.kind() {
                "property_declaration" => {
                    for (pattern, _, _) in declarations(child) {
                        self.names_in(pattern, &mut names);
                    }
                }
                "guard_statement" => {
                    for part in named_children(child) {
                        if matches!(part.kind(), "simple_identifier" | "pattern") {
                            self.names_in(part, &mut names);
                        }
                    }
                }
                "function_declaration" | "class_declaration" => {
                    names.extend(declared_name(child, self.source));
                }
                _ => {}
            }
            names.sort_unstable();
            names.dedup();
            for name in names {
                found.entry(name).or_default().push(child);
            }
        }
        let found = Rc::new(found);
        let mut known = self.bindings.borrow_mut();
        known.insert(block.id(), found.clone());
        found
    }

    fn names_in(&self, node: Node<'t>, names: &mut Vec<&'t str>) {
        if node.kind() == "simple_identifier" {
            names.push(text(node, self.source));
        }
        for child in named_children(node) {
            self.names_in(child, names);
        }
    }

    fn bound_by(
        &self,
        property: Node<'t>,
        name: &str,
        depth: usize,
        value: &dyn Fn(Node<'t>) -> Value,
    ) -> Option<Value> {
        declarations(property)
            .into_iter()
            .find_map(|(pattern, stated, set)| {
                if !self.binds(pattern, name) {
                    return None;
                }
                let of = match (stated, set) {
                    (Some(stated), _) => Value::Of(self.types(depth).written(stated)),
                    (None, Some(set)) => value(set),
                    _ => Value::Unknown,
                };
                self.bound(pattern, name, of, depth)
            })
    }

    fn binds(&self, node: Node<'t>, name: &str) -> bool {
        match node.kind() {
            "simple_identifier" => text(node, self.source) == name,
            _ => named_children(node)
                .into_iter()
                .any(|c| self.binds(c, name)),
        }
    }

    /// What `name` holds when `pattern` is matched against `of`.
    fn bound(&self, pattern: Node<'t>, name: &str, of: Value, depth: usize) -> Option<Value> {
        if let Some(own) = pattern.child_by_field_name("bound_identifier") {
            return (text(own, self.source) == name).then_some(of);
        }
        let children = named_children(pattern);
        let inner: Vec<Node> = children
            .iter()
            .copied()
            .filter(|c| c.kind() == "pattern")
            .collect();
        // `let cart as Cart`
        if let Some(stated) = pattern.child_by_field_name("name") {
            let of = Value::Of(self.types(depth).written(stated));
            return inner
                .into_iter()
                .find_map(|p| self.bound(p, name, of.clone(), depth));
        }
        let named = children.iter().rfind(|c| c.kind() == "simple_identifier");
        let is_case = named.is_some_and(|n| n.prev_sibling().is_some_and(|p| p.kind() == "."));
        match named {
            // `.sold(let cart, let row)`
            Some(case) if is_case => inner.into_iter().enumerate().find_map(|(at, p)| {
                let case = text(*case, self.source).to_string();
                let of = Value::Payload(Box::new(of.clone()), case, at);
                self.bound(p, name, of, depth)
            }),
            Some(own) => (text(*own, self.source) == name).then_some(of),
            None if inner.len() == 1 => self.bound(inner[0], name, of, depth),
            None => inner.into_iter().enumerate().find_map(|(at, p)| {
                let of = Value::Part(Box::new(of.clone()), at);
                self.bound(p, name, of, depth)
            }),
        }
    }

    /// What the conditions of `if let row = rows.first, case .sold(let cart) = state` give
    /// `name`, as far as they stand before `position`.
    fn condition(
        &self,
        of: Node<'t>,
        name: &str,
        position: usize,
        depth: usize,
        value: &dyn Fn(Node<'t>) -> Value,
        fuel: usize,
    ) -> Option<Value> {
        let mut cursor = of.walk();
        let mut found = None;
        let children: Vec<Node> = of
            .children(&mut cursor)
            .take_while(|c| !matches!(c.kind(), "statements" | "{"))
            .collect();
        let is_else = |c: Node| c.kind() == "else" && c.end_byte() <= position;
        if of.kind() == "if_statement" && named_children(of).into_iter().any(is_else) {
            return None;
        }
        for one in children.split(|c| c.kind() == ",") {
            let Some(last) = one.last().filter(|last| last.end_byte() <= position) else {
                break;
            };
            let equals = one.iter().position(|c| c.kind() == "=");
            let (left, right) = one.split_at(equals.unwrap_or(one.len()));
            let set = right.iter().find(|c| c.is_named()).copied();
            let stated = left.iter().find(|c| c.kind() == "type_annotation");
            let is_case = left.iter().any(|c| c.kind() == "case");
            let own = left.iter().find(|c| c.kind() == "simple_identifier");
            let is_name = |n: &Node| text(*n, self.source) == name;
            if is_case {
                let subject = || set.map_or(Value::Unknown, value);
                let patterns = left.iter().filter(|c| c.kind() == "pattern");
                for (at, pattern) in patterns.enumerate() {
                    let of = match own {
                        Some(case) => {
                            let case = text(*case, self.source).to_string();
                            Value::Payload(Box::new(subject()), case, at)
                        }
                        None => subject(),
                    };
                    found = self.bound(*pattern, name, of, depth).or(found);
                }
            } else if let Some(own) = own.filter(|n| is_name(n) && left.len() > 1) {
                found = Some(match (stated, set) {
                    (Some(stated), _) => Value::Of(self.types(depth).written(*stated)),
                    (None, Some(set)) => value(set),
                    // `if let row` is about the `row` there was.
                    _ if *last == *own => match fuel.checked_sub(1) {
                        Some(fuel) => self
                            .variable(name, own.start_byte(), depth, fuel)
                            .unwrap_or_else(|| Value::Name(name.to_string())),
                        None => Value::Unknown,
                    },
                    _ => Value::Unknown,
                });
            }
        }
        found
    }

    /// What `name`, `$0` or the parameter of a closure that is node number `at`, stands for.
    fn closure_parameter(
        &self,
        closure: Node<'t>,
        name: &str,
        at: usize,
        fuel: Option<usize>,
    ) -> Option<Value> {
        let list = closure.child_by_field_name("type");
        let list = list.and_then(|t| child_of_kind(t, "lambda_function_type_parameters"));
        let own = list.map(named_children).unwrap_or_default();
        let number: Option<usize> = name.strip_prefix('$').and_then(|n| n.parse().ok());
        let (parameter, count) = match number {
            Some(number) if own.is_empty() => {
                let is_second = text(closure, self.source).contains("$1");
                (number, if is_second { 2 } else { 1 })
            }
            Some(_) => return None,
            None => {
                let named = |p: &Node<'t>| {
                    let mut names = named_children(*p).into_iter();
                    names
                        .rfind(|c| c.kind() == "simple_identifier")
                        .is_some_and(|n| text(n, self.source) == name)
                };
                let parameter = own.iter().position(named)?;
                let stated = named_children(own[parameter]).into_iter();
                let mut stated = stated
                    .filter(|c| !matches!(c.kind(), "simple_identifier" | "parameter_modifiers"));
                if let Some(stated) = stated.next() {
                    return Some(Value::Of(self.types(at).written(stated)));
                }
                (parameter, own.len())
            }
        };
        let Some(fuel) = fuel else {
            return Some(Value::Unknown);
        };
        Some(self.handed(closure, at, parameter, count, fuel))
    }

    /// What a closure is given by what it is handed to.
    fn handed(
        &self,
        closure: Node<'t>,
        at: usize,
        parameter: usize,
        count: usize,
        fuel: usize,
    ) -> Value {
        for outer in (at.saturating_sub(4)..at).rev() {
            let around = self.stack[outer];
            match around.kind() {
                "property_declaration" => {
                    let stated = child_of_kind(around, "type_annotation");
                    return stated.map_or(Value::Unknown, |stated| {
                        let of = Value::Of(self.types(outer).written(stated));
                        Value::Part(Box::new(of), parameter)
                    });
                }
                "assignment" => {
                    let target = around.child_by_field_name("target");
                    let target = target.and_then(|t| t.named_child(0));
                    return target.map_or(Value::Unknown, |target| {
                        let of = self.value(target, outer, fuel);
                        Value::Part(Box::new(of), parameter)
                    });
                }
                _ if is_call(around) => {
                    return match self.argument_of(around, closure, outer, fuel) {
                        Some((to, given, argument)) => Value::Given {
                            to: Box::new(to),
                            given,
                            argument,
                            parameter,
                            count,
                        },
                        None => Value::Unknown,
                    };
                }
                "statements" => return Value::Unknown,
                _ => {}
            }
        }
        Value::Unknown
    }

    /// What a call gives, read right now.
    pub(crate) fn argument(&self, node: Node<'t>) -> Argument {
        let literal = |name: &str| Argument::Literal(name.to_string());
        let unknown = || Argument::Value(Value::Unknown);
        let inner = |field: &str| match node.child_by_field_name(field) {
            Some(inner) => self.argument(inner),
            None => unknown(),
        };
        let written = text(node, self.source);
        match node.kind() {
            "value_argument" => inner("value"),
            "lambda_literal" => Argument::Closure {
                count: self.named_by(node),
                is_async: awaits(node),
            },
            "line_string_literal" | "multi_line_string_literal" | "raw_string_literal" => {
                literal("String")
            }
            "integer_literal" => literal("Int"),
            "real_literal" => literal("Double"),
            "boolean_literal" => literal("Bool"),
            "dictionary_literal" => literal("Dictionary"),
            "array_literal" => match node.child_by_field_name("element") {
                Some(first) => Argument::List(Box::new(self.argument(first))),
                None => literal("Array"),
            },
            "navigation_expression" => match self.path(node) {
                Some(names) => Argument::Path(names),
                None => Argument::Value(self.value_here(node)),
            },
            "prefix_expression" if is_implicit(node) => implied(node, false, self.source),
            // `-1` and `&row` are what is behind the sign.
            "prefix_expression" if written.starts_with(['-', '&']) => inner("target"),
            "prefix_expression" if written.starts_with('!') => literal("Bool"),
            "tuple_expression" if named_children(node).len() == 1 => {
                self.argument(named_children(node)[0])
            }
            "try_expression" | "await_expression" => inner("expr"),
            "ternary_expression" => match inner("if_true") {
                Argument::Value(Value::Unknown) => inner("if_false"),
                known => known,
            },
            // What is written there takes the type of the rest.
            "additive_expression" | "multiplicative_expression" => match inner("lhs") {
                Argument::Literal(_) => inner("rhs"),
                known => known,
            },
            _ if is_call(node) => match taken_apart(node) {
                Some((callee, _)) if is_implicit(callee) => implied(callee, true, self.source),
                _ => Argument::Value(self.value_here(node)),
            },
            _ => Argument::Value(self.value_here(node)),
        }
    }

    /// The names in `\Row.cart.total`.
    fn path(&self, node: Node<'t>) -> Option<Vec<String>> {
        if node.kind() == "key_path_expression" {
            return Some(Vec::new());
        }
        let mut names = self.path(node.child_by_field_name("target")?)?;
        let suffix = node.child_by_field_name("suffix")?;
        let name = suffix.child_by_field_name("suffix")?;
        names.push(text(name, self.source).trim_matches('`').to_string());
        Some(names)
    }

    /// How many parameters a closure names.
    fn named_by(&self, closure: Node<'t>) -> usize {
        let list = closure.child_by_field_name("type");
        match list.and_then(|t| child_of_kind(t, "lambda_function_type_parameters")) {
            Some(list) => named_children(list).len(),
            None => numbered(closure, self.source),
        }
    }

    /// What `call` calls, what it gives, and which of that `argument` is.
    fn argument_of(
        &self,
        call: Node<'t>,
        argument: Node<'t>,
        depth: usize,
        fuel: usize,
    ) -> Option<(Value, Vec<Given>, usize)> {
        let (callee, behind) = taken_apart(call)?;
        let callee = really_called(callee);
        let given = arguments(&behind, self.source);
        let is_it = |node: &Node| {
            node.start_byte() <= argument.start_byte() && argument.end_byte() <= node.end_byte()
        };
        let at = given.iter().position(|(_, node)| is_it(node))?;
        let to = match callee.kind() {
            "simple_identifier" => {
                Value::Name(text(callee, self.source).trim_matches('`').to_string())
            }
            _ => self.value(callee, depth, fuel),
        };
        let given = given.into_iter().map(|(given, _)| given).collect();
        (to != Value::Unknown).then_some((to, given, at))
    }

    /// What is wanted where `node`, a `.spare` or `.init()`, stands.
    pub(crate) fn wanted(&self, node: Node<'t>) -> Value {
        let is_it = |other: Node| other.byte_range() == node.byte_range();
        let holds = |other: Node| {
            other.start_byte() <= node.start_byte() && node.end_byte() <= other.end_byte()
        };
        let mut lists = 0;
        let mut found = Value::Unknown;
        for at in (0..self.stack.len()).rev() {
            let around = self.stack[at];
            let value = |field: &str| match around.child_by_field_name(field) {
                Some(of) => self.value(of, at, MAX_VARIABLES),
                None => Value::Unknown,
            };
            let is_at = |field: &str| around.child_by_field_name(field).is_some_and(holds);
            let stated = |of: Option<Node<'t>>, depth: usize| match of {
                Some(of) => Value::Of(self.types(depth).written(of)),
                None => Value::Unknown,
            };
            found = match around.kind() {
                _ if is_it(around) => continue,
                "value_argument" | "value_arguments" | "call_suffix" | "tuple_expression"
                | "constructor_suffix" | "ternary_expression" | "try_expression" => continue,
                "array_literal" => {
                    lists += 1;
                    continue;
                }
                "equality_expression" if is_at("lhs") => value("rhs"),
                "equality_expression" => value("lhs"),
                "nil_coalescing_expression" if !is_at("value") => value("value"),
                "assignment" => {
                    let target = around.child_by_field_name("target");
                    let target = target.and_then(|t| t.named_child(0));
                    target.map_or(Value::Unknown, |t| self.value(t, at, MAX_VARIABLES))
                }
                "property_declaration" => stated(child_of_kind(around, "type_annotation"), at),
                _ if is_call(around) => match self.argument_of(around, node, at, MAX_VARIABLES) {
                    Some((to, given, argument)) => Value::Wanted {
                        to: Box::new(to),
                        given,
                        argument,
                    },
                    None => Value::Unknown,
                },
                "attribute" => {
                    let given = attribute_arguments(around, self.source);
                    let argument = given
                        .iter()
                        .position(|(_, argument)| argument.is_some_and(holds));
                    match (child_of_kind(around, "user_type"), argument) {
                        (Some(made), Some(argument)) => Value::Wanted {
                            to: Box::new(Value::Type(self.types(at).written(made))),
                            given: given.into_iter().map(|(given, _)| given).collect(),
                            argument,
                        },
                        _ => Value::Unknown,
                    }
                }
                "control_transfer_statement" => self.returned(at),
                // The only expression of a function is what it gives.
                "statements" if named_children(around).len() == 1 => {
                    let outer = at
                        .checked_sub(1)
                        .map_or("", |outer| self.stack[outer].kind());
                    match outer {
                        "function_body" | "computed_property" | "computed_getter" => {
                            self.returned(at)
                        }
                        _ => Value::Unknown,
                    }
                }
                // The value a parameter has when a call leaves it out.
                _ if is_function(around) => {
                    let parameter = named_children(around).into_iter();
                    let before = parameter.take_while(|c| c.end_byte() <= node.start_byte());
                    let parameter = before.filter(|c| c.kind() == "parameter").last();
                    stated(parameter.and_then(|p| named_children(p).pop()), at + 1)
                }
                _ => Value::Unknown,
            };
            break;
        }
        for _ in 0..lists {
            if found != Value::Unknown {
                found = Value::Element(Box::new(found));
            }
        }
        found
    }

    /// What the function or property around node number `at` gives.
    fn returned(&self, at: usize) -> Value {
        let is_code = |n: &Node| {
            matches!(n.kind(), "lambda_literal" | "property_declaration") || is_function(*n)
        };
        let Some(function) = self.stack[..at].iter().rposition(is_code) else {
            return Value::Unknown;
        };
        let node = self.stack[function];
        let stated = match node.kind() {
            "lambda_literal" => None,
            "property_declaration" => child_of_kind(node, "type_annotation"),
            _ => result(node),
        };
        stated.map_or(Value::Unknown, |stated| {
            Value::Of(self.types(function + 1).written(stated))
        })
    }
}

/// `.sold`, or what is called in `.sold(row)`.
fn implied(node: Node, is_called: bool, source: &str) -> Argument {
    match node.child_by_field_name("target") {
        Some(name) if name.kind() == "simple_identifier" => Argument::Case {
            name: text(name, source).trim_matches('`').to_string(),
            is_called,
        },
        _ => Argument::Value(Value::Unknown),
    }
}

/// How many of `$0`, `$1` the code of a closure has, without the closures in it.
fn numbered(node: Node, source: &str) -> usize {
    let children = named_children(node).into_iter();
    let inner = children.filter(|child| child.kind() != "lambda_literal");
    let inner = inner.map(|child| numbered(child, source)).max();
    let own = match node.kind() {
        "simple_identifier" => text(node, source).strip_prefix('$'),
        _ => None,
    };
    let own = own.and_then(|number| number.parse::<usize>().ok());
    own.map_or(0, |number| number + 1)
        .max(inner.unwrap_or_default())
}

/// Whether code in a closure awaits something, or it says that it is asynchronous.
fn awaits(closure: Node) -> bool {
    let is_inner = |n: &Node| n.kind() == "lambda_literal" || is_function(*n);
    let mut inside: Vec<Node> = named_children(closure);
    while let Some(node) = inside.pop() {
        if node.kind() == "await_expression" {
            return true;
        }
        let says_so = node.kind() == "lambda_function_type";
        if says_so && mode(node) == Mode::Async {
            return true;
        }
        inside.extend(named_children(node).into_iter().filter(|n| !is_inner(n)));
    }
    false
}

fn is_function(node: Node) -> bool {
    matches!(
        node.kind(),
        "function_declaration" | "init_declaration" | "subscript_declaration"
    )
}

/// What a function takes, with the types.
fn taken<'t>(function: Node<'t>, types: &Types<'t>) -> Vec<(impact_core::ParameterShape, Written)> {
    parameters(function, types.source)
        .into_iter()
        .map(|p| {
            let written = parameter_type(&p, types);
            (p.shape, written)
        })
        .collect()
}

/// Several of them for `Row...`.
fn parameter_type<'t>(parameter: &Parameter<'t>, types: &Types<'t>) -> Written {
    let one = parameter
        .of
        .map_or(Written::Unknown, |of| types.written(of));
    match parameter.shape.is_variadic {
        true => Written::Named("Array".to_string(), vec![one]),
        false => one,
    }
}
