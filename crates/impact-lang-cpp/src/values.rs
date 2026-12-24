//! What an expression is made of, for the linker to find its type (see
//! `impact_core::receivers`), and what the declarations of a file say about types.

use std::rc::Rc;

use impact_core::receivers::{Argument, Fact, Says, Value, Written, CONVERSION};
use impact_core::visible::Place;
use impact_core::{EdgeKind, Manner, Mode, ParameterShape, RefDecl, RefTarget};
use tree_sitter::Node;

use crate::references::{given, Around, Reader};
use crate::{child_of_kind, declared_name, function_declarator, named_children, parameters};
use crate::{mode, segments, text};

/// How many variables set to each other are followed.
const MAX_VARIABLES: usize = 8;

/// Reads the types written in code that these template parameters are in sight of.
pub(crate) struct Types<'t> {
    source: &'t str,
    /// Nothing is known about what they stand for.
    generics: Vec<&'t str>,
    /// Whether nothing is asked of them either.
    is_open: bool,
    /// The types that the functions around declare. A class stands for what it extends, as it
    /// isn't indexed.
    local: Vec<(&'t str, Written)>,
}

impl<'t> Types<'t> {
    fn new(source: &'t str) -> Self {
        Self {
            source,
            generics: Vec::new(),
            is_open: false,
            local: Vec::new(),
        }
    }

    fn extended(&self, class: Node<'t>) -> Vec<Written> {
        let bases = child_of_kind(class, "base_class_clause").map(named_children);
        let bases = bases.into_iter().flatten().map(|base| self.written(base));
        bases.filter(|base| *base != Written::Unknown).collect()
    }

    /// Adds the types that `declaration` in a function declares.
    fn declare(&mut self, declaration: Node<'t>) {
        let is_class = |n: &Node| matches!(n.kind(), "class_specifier" | "struct_specifier");
        let class = match is_class(&declaration) {
            true => Some(declaration),
            false => declaration
                .child_by_field_name("type")
                .filter(|of| is_class(of) && of.child_by_field_name("body").is_some()),
        };
        let name = declaration.child_by_field_name("name");
        let of = declaration.child_by_field_name("type");
        if let Some(class) = class {
            let name = class.child_by_field_name("name");
            let name = name.map_or("", |name| text(name, self.source));
            let extended = self.extended(class);
            self.local.push((name, Written::All(extended)));
        } else if let (Some(name), Some(of)) = (name, of) {
            let written = self.written(of);
            self.local.push((text(name, self.source), written));
        } else if declaration.kind() == "type_definition" {
            let declarator = declaration.child_by_field_name("declarator");
            if let (Some(of), Some(name)) = (of, declarator.and_then(named_type)) {
                let written = self.declared(of, declarator);
                self.local.push((text(name, self.source), written));
            }
        }
    }

    /// The type of something declared with the type `of` and this declarator.
    fn declared(&self, of: Node<'t>, declarator: Option<Node<'t>>) -> Written {
        let mut written = self.written(of);
        let mut next = declarator;
        while let Some(declarator) = next {
            match declarator.kind() {
                "pointer_declarator"
                | "abstract_pointer_declarator"
                | "array_declarator"
                | "abstract_array_declarator" => {
                    written = Written::Pointer(Box::new(written));
                }
                "abstract_function_declarator" | "function_declarator" => {
                    let takes = self.taken(declarator).into_iter();
                    let takes = takes.map(|(_, written)| written).collect();
                    return Written::Function(takes, Box::new(written));
                }
                _ => {}
            }
            let is_wrapper = matches!(
                declarator.kind(),
                "reference_declarator" | "parenthesized_declarator" | "variadic_declarator"
            );
            next = declarator
                .child_by_field_name("declarator")
                .or_else(|| declarator.named_child(0).filter(|_| is_wrapper));
        }
        written
    }

    fn written(&self, node: Node<'t>) -> Written {
        match node.kind() {
            "type_descriptor" => match node.child_by_field_name("type") {
                Some(of) => self.declared(of, node.child_by_field_name("declarator")),
                None => Written::Unknown,
            },
            "type_identifier" | "namespace_identifier" | "identifier" => {
                let name = text(node, self.source);
                let mut local = self.local.iter().rev();
                match local.find(|(own, _)| *own == name) {
                    Some((_, written)) => written.clone(),
                    None if self.generics.contains(&name) => Written::Unknown,
                    None => Written::Named(name.to_string(), Vec::new()),
                }
            }
            "primitive_type" | "sized_type_specifier" => {
                Written::Named(text(node, self.source).to_string(), Vec::new())
            }
            "template_type" => {
                let name = node.child_by_field_name("name").map(|n| self.written(n));
                let arguments = node.child_by_field_name("arguments").map(named_children);
                let arguments = arguments.into_iter().flatten();
                match name {
                    Some(Written::Named(name, _)) => {
                        Written::Named(name, arguments.map(|a| self.written(a)).collect())
                    }
                    _ => Written::Unknown,
                }
            }
            "qualified_identifier" => self.qualified_type(node),
            "dependent_type" => match node.named_child(0) {
                Some(inner) => self.written(inner),
                None => Written::Unknown,
            },
            "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier" => {
                match node.child_by_field_name("name") {
                    Some(name) => self.written(name),
                    None => Written::Unknown,
                }
            }
            _ => Written::Unknown,
        }
    }

    fn qualified_type(&self, node: Node<'t>) -> Written {
        let scope = node.child_by_field_name("scope");
        let Some(name) = node.child_by_field_name("name") else {
            return Written::Unknown;
        };
        let inner = self.written(name);
        let Some(scope) = scope else {
            return inner;
        };
        let (Written::Named(outer, arguments), Written::Named(name, own)) =
            (self.written(scope), inner)
        else {
            return Written::Unknown;
        };
        // What the iterator of a container goes through is what the container has.
        let is_iterator = name == "iterator" || name == "const_iterator";
        match (&arguments[..], is_iterator) {
            ([key, value, ..], true) if outer.ends_with("map") => {
                let pair = vec![key.clone(), value.clone()];
                let pair = Written::Named("std::pair".to_string(), pair);
                Written::Named("std::iterator".to_string(), vec![pair])
            }
            ([element, ..], true) => {
                Written::Named("std::iterator".to_string(), vec![element.clone()])
            }
            _ => Written::Named(format!("{outer}::{name}"), own),
        }
    }

    /// What a function takes, with the types.
    fn taken(&self, function: Node<'t>) -> Vec<(ParameterShape, Written)> {
        let list = function.child_by_field_name("parameters");
        let nodes = list.map(named_children).into_iter().flatten();
        let mut nodes = nodes.filter(|p| p.child_by_field_name("type").is_some());
        parameters(function, self.source, true)
            .into_iter()
            .map(|parameter| {
                let node = nodes.next();
                let is_any = self.is_open
                    && node.is_some_and(|p| {
                        let of = p.child_by_field_name("type");
                        let of = of.map_or("", |of| text(of, self.source));
                        let declarator = p.child_by_field_name("declarator");
                        let is_plain = declarator.is_none_or(|d| {
                            matches!(
                                d.kind(),
                                "identifier"
                                    | "reference_declarator"
                                    | "abstract_reference_declarator"
                            )
                        });
                        is_plain && self.generics.contains(&of)
                    });
                let written = match node {
                    Some(_) if is_any => Written::Any,
                    Some(parameter) => self.parameter(parameter),
                    None => Written::Unknown,
                };
                (parameter.shape, written)
            })
            .collect()
    }

    fn parameter(&self, parameter: Node<'t>) -> Written {
        match parameter.child_by_field_name("type") {
            Some(of) => self.declared(of, parameter.child_by_field_name("declarator")),
            None => Written::Unknown,
        }
    }

    /// The template parameters that `template` declares.
    fn enter(&mut self, template: Node<'t>) {
        for name in template_parameters(template) {
            self.generics.push(text(name, self.source));
        }
        let list = template.child_by_field_name("parameters");
        let mut all = list.map(named_children).into_iter().flatten();
        let written = text(template, self.source);
        let written = written.split('{').next().unwrap_or(written);
        self.is_open = all.all(|p| p.kind() == "type_parameter_declaration")
            && !written.contains("enable_if")
            && !written.contains("requires");
    }
}

fn template_parameters(template: Node) -> Vec<Node> {
    let list = template.child_by_field_name("parameters");
    let all = list.map(named_children).into_iter().flatten();
    all.filter_map(|parameter| match parameter.kind() {
        "type_parameter_declaration" | "variadic_type_parameter_declaration" => {
            parameter.named_child(0)
        }
        "optional_type_parameter_declaration" => parameter.child_by_field_name("name"),
        _ => parameter
            .child_by_field_name("declarator")
            .and_then(declared_name),
    })
    .collect()
}

fn is_auto(of: Node) -> bool {
    of.kind() == "placeholder_type_specifier"
}

impl<'t> Reader<'t> {
    /// The types that can be written inside the first `depth` nodes.
    fn types(&self, depth: usize) -> Types<'t> {
        let mut types = Types::new(self.source);
        for (at, node) in self.stack[..depth].iter().enumerate() {
            // What the parameters of a class stand for depends on where it is used.
            let inner = self.stack.get(at + 1).map_or("", Node::kind);
            let is_class = matches!(inner, "class_specifier" | "struct_specifier");
            if node.kind() == "template_declaration" && !is_class {
                types.enter(*node);
            }
            if node.kind() == "compound_statement" {
                for declaration in self.declaring(*node).iter() {
                    types.declare(*declaration);
                }
            }
        }
        types
    }

    /// Writes down what a declaration outside every function says about types.
    pub(crate) fn note(&mut self, node: Node<'t>, around: &Around<'t>) {
        let depth = self.stack.len();
        match node.kind() {
            "class_specifier" | "struct_specifier" | "union_specifier"
                if node.child_by_field_name("body").is_some() && !around.is_code =>
            {
                let types = self.types(depth);
                let template = depth.checked_sub(2).map(|at| self.stack[at]);
                let template = template.filter(|t| t.kind() == "template_declaration");
                let own = template.map(template_parameters).into_iter().flatten();
                let own = own.map(|name| (text(name, self.source).to_string(), Written::Unknown));
                let own = own.collect();
                let bases = types.extended(node);
                let name = around.types.first().cloned().unwrap_or_default();
                let short = name.rsplit("::").next().unwrap_or_default().to_string();
                self.fact(around, &short, Says::Extends(own, bases));
            }
            "declaration" | "field_declaration" | "function_definition"
                if conversion(node).is_some() =>
            {
                let to = conversion(node).and_then(|c| c.child_by_field_name("type"));
                if let Some(to) = to.filter(|_| !around.types.is_empty()) {
                    let gives = Value::Of(self.types(depth).written(to));
                    self.fact(around, CONVERSION, Says::Gives(Vec::new(), gives));
                }
            }
            "function_definition" => {
                let is_nested = self.stack[..depth - 1]
                    .iter()
                    .any(|outer| outer.kind() == "compound_statement");
                let declarator = node.child_by_field_name("declarator");
                if let Some(declarator) = declarator.filter(|_| !is_nested) {
                    self.function(node, declarator, around, depth);
                }
            }
            "declaration" | "field_declaration" if !around.is_code => {
                let mut cursor = node.walk();
                let declarators: Vec<Node> = node
                    .children_by_field_name("declarator", &mut cursor)
                    .collect();
                for declarator in declarators {
                    if function_declarator(declarator).is_some() {
                        self.function(node, declarator, around, depth);
                        continue;
                    }
                    let Some(name) = declared_name(declarator) else {
                        continue;
                    };
                    let held = self.held_by(node, declarator, depth, MAX_VARIABLES);
                    let mut own = segments(text(name, self.source));
                    let Some(name) = own.pop() else { continue };
                    let mut around = around.clone();
                    if !own.is_empty() {
                        around.types.insert(0, own.join("::"));
                    }
                    self.fact(&around, &name, Says::Holds(held));
                }
            }
            "alias_declaration" | "type_definition" if !around.is_code => {
                let types = self.types(depth);
                let Some(of) = node.child_by_field_name("type") else {
                    return;
                };
                if let Some(name) = node.child_by_field_name("name") {
                    let name = text(name, self.source);
                    return self.fact(around, name, Says::Means(types.written(of)));
                }
                let mut cursor = node.walk();
                let declarators: Vec<Node> = node
                    .children_by_field_name("declarator", &mut cursor)
                    .collect();
                for declarator in declarators {
                    if let Some(name) = named_type(declarator) {
                        let name = text(name, self.source);
                        let written = types.declared(of, Some(declarator));
                        // `typedef struct Row Row;`
                        let is_own = matches!(&written, Written::Named(own, _) if own == name);
                        if !is_own {
                            self.fact(around, name, Says::Means(written));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn function(&mut self, node: Node<'t>, whole: Node<'t>, around: &Around<'t>, depth: usize) {
        let Some(declarator) = function_declarator(whole) else {
            return;
        };
        let types = self.types(depth);
        let Some(name) = declarator.child_by_field_name("declarator") else {
            return;
        };
        let mut own = segments(text(name, self.source));
        let Some(name) = own.pop() else {
            return;
        };
        let mut around = around.clone();
        // Those of a definition are already in there.
        if !own.is_empty() && node.kind() != "function_definition" {
            around.types.insert(0, own.join("::"));
        }
        let mut takes = types.taken(declarator);
        let is_constructor = around
            .types
            .first()
            .is_some_and(|own| own.rsplit("::").next() == Some(name.as_str()));
        if is_constructor {
            return self.fact(&around, "init", Says::Gives(takes, Value::Own));
        }
        if node.kind() == "function_definition" {
            // Only the declaration has the default values.
            for (shape, _) in &mut takes {
                shape.is_optional = shape.is_optional.filter(|is_optional| *is_optional);
            }
        }
        let trailing = child_of_kind(declarator, "trailing_return_type");
        let trailing = trailing.and_then(|t| child_of_kind(t, "type_descriptor"));
        let gives = match (trailing, node.child_by_field_name("type")) {
            (Some(of), _) => types.written(of),
            (None, Some(of)) => {
                let mut written = types.written(of);
                let mut next = whole;
                while next != declarator {
                    if next.kind() == "pointer_declarator" {
                        written = Written::Pointer(Box::new(written));
                    }
                    let inner = next.child_by_field_name("declarator");
                    match inner.or_else(|| next.named_child(0)) {
                        Some(inner) => next = inner,
                        None => break,
                    }
                }
                written
            }
            _ => Written::Unknown,
        };
        self.fact(&around, &name, Says::Gives(takes, Value::Of(gives)));
    }

    fn fact(&mut self, around: &Around<'t>, name: &str, says: Says) {
        self.found.push(RefDecl {
            from_qualified_path: around.symbol.to_string(),
            to_name: name.to_string(),
            kind: EdgeKind::HasType,
            to_target: RefTarget::Fact(Box::new(Fact {
                module: self.module.clone(),
                types: around.types.clone(),
                says,
            })),
        });
    }

    /// What a call with these arguments gives.
    pub(crate) fn handed(&self, arguments: Option<Node<'t>>) -> Vec<Argument> {
        let arguments = arguments.map(named_children).into_iter().flatten();
        arguments.map(|argument| self.argument(argument)).collect()
    }

    fn argument(&self, node: Node<'t>) -> Argument {
        let of = |written: Written| Argument::Value(Value::Of(written));
        let library = |name: &str| of(Written::Named(name.to_string(), Vec::new()));
        let unknown = || Argument::Value(Value::Unknown);
        let inner = |field: &str| match node.child_by_field_name(field) {
            Some(inner) => self.argument(inner),
            None => unknown(),
        };
        let written = text(node, self.source);
        match node.kind() {
            "number_literal" if written == "0" => Argument::Literal(written.to_string()),
            "number_literal" => library(number_type(written)),
            "char_literal" if written.starts_with('\'') => library("char"),
            "string_literal" | "raw_string_literal" | "concatenated_string"
                if written.starts_with(['"', 'R']) =>
            {
                let char = Written::Named("char".to_string(), Vec::new());
                of(Written::Pointer(Box::new(char)))
            }
            "true" | "false" => library("bool"),
            "null" => Argument::Literal("nullptr".to_string()),
            "sizeof_expression" => library("size_t"),
            "unary_expression" if written.starts_with('!') => library("bool"),
            "unary_expression" => inner("argument"),
            "binary_expression" => {
                let operator = node.child_by_field_name("operator");
                match operator.map_or("", |o| o.kind()) {
                    "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" => library("bool"),
                    _ => unknown(),
                }
            }
            "parenthesized_expression" => match node.named_child(0) {
                Some(only) => self.argument(only),
                None => unknown(),
            },
            "conditional_expression" => match inner("consequence") {
                Argument::Literal(_) => inner("alternative"),
                known => known,
            },
            // `Slice text(data);` can look like a function.
            "parameter_declaration" => {
                let named = node.child_by_field_name("type");
                let is_name = node.child_by_field_name("declarator").is_none();
                match named.filter(|n| is_name && n.kind() == "type_identifier") {
                    Some(name) => {
                        Argument::Value(self.named(name, self.stack.len(), MAX_VARIABLES))
                    }
                    None => unknown(),
                }
            }
            _ => Argument::Value(self.value(node, self.stack.len(), MAX_VARIABLES)),
        }
    }

    fn named(&self, name: Node<'t>, depth: usize, fuel: usize) -> Value {
        let position = name.start_byte();
        let name = text(name, self.source);
        self.variable(name, position, depth, fuel)
            .unwrap_or_else(|| Value::Name(name.to_string()))
    }

    /// `node`, which is somewhere inside the first `depth` nodes that are being read.
    fn value(&self, node: Node<'t>, depth: usize, fuel: usize) -> Value {
        let library = |name: &str| Value::Of(Written::Named(format!("std::{name}"), Vec::new()));
        let inner = |field: &str| match node.child_by_field_name(field) {
            Some(inner) => self.value(inner, depth, fuel),
            None => Value::Unknown,
        };
        let wrapped = |wrap: fn(Box<Value>) -> Value, of: Value| match of {
            Value::Unknown => Value::Unknown,
            of => wrap(Box::new(of)),
        };
        match node.kind() {
            "identifier" | "field_identifier" => self.named(node, depth, fuel),
            "this" => Value::Own,
            "qualified_identifier" => match text(node, self.source).starts_with("std::") {
                true => Value::Unknown,
                false => Value::Name(segments(text(node, self.source)).join("::")),
            },
            "parenthesized_expression" => match node.named_child(0) {
                Some(only) => self.value(only, depth, fuel),
                None => Value::Unknown,
            },
            "field_expression" => {
                let field = node.child_by_field_name("field");
                let own = segments(field.map_or("", |f| text(f, self.source)));
                let of = self.pointed(node, depth, fuel);
                match (of, own.last()) {
                    (Value::Unknown, _) | (_, None) => Value::Unknown,
                    (of, Some(name)) => Value::Member(Box::new(of), name.clone()),
                }
            }
            "pointer_expression" => {
                let of = inner("argument");
                match (text(node, self.source).starts_with('*'), &of) {
                    (true, Value::Own) => of,
                    (true, _) => wrapped(Value::Target, of),
                    (false, _) => wrapped(Value::Pointer, of),
                }
            }
            "subscript_expression" => match inner("argument") {
                Value::Unknown => Value::Unknown,
                of => {
                    let given = given(node.child_by_field_name("indices"));
                    Value::Index(Box::new(of), given)
                }
            },
            "conditional_expression" => Value::Either(
                Box::new(inner("consequence")),
                Box::new(inner("alternative")),
            ),
            "cast_expression" => match node.child_by_field_name("type") {
                Some(of) => Value::Of(self.types(depth).written(of)),
                None => Value::Unknown,
            },
            "compound_literal_expression" => match node.child_by_field_name("type") {
                Some(of) => Value::Of(self.types(depth).written(of)),
                None => Value::Unknown,
            },
            "new_expression" => match node.child_by_field_name("type") {
                Some(of) => {
                    let written = self.types(depth).written(of);
                    Value::Of(Written::Pointer(Box::new(written)))
                }
                None => Value::Unknown,
            },
            "assignment_expression" => inner("left"),
            "update_expression" => inner("argument"),
            "string_literal" | "number_literal" | "char_literal" | "true" | "false" => {
                library("literal")
            }
            "call_expression" => self.called(node, depth, fuel),
            _ => Value::Unknown,
        }
    }

    /// What stands in front of `.` or `->` in `field`, with the arrow followed.
    pub(crate) fn receiver_here(&self, field: Node<'t>) -> Value {
        self.pointed(field, self.stack.len(), MAX_VARIABLES)
    }

    fn pointed(&self, field: Node<'t>, depth: usize, fuel: usize) -> Value {
        let Some(of) = field.child_by_field_name("argument") else {
            return Value::Unknown;
        };
        let is_arrow = is_arrow(field);
        match self.value(of, depth, fuel) {
            of if !is_arrow || matches!(of, Value::Unknown | Value::Own) => of,
            of => Value::Pointed(Box::new(of)),
        }
    }

    fn called(&self, node: Node<'t>, depth: usize, fuel: usize) -> Value {
        let Some(callee) = node.child_by_field_name("function") else {
            return Value::Unknown;
        };
        let arguments = node.child_by_field_name("arguments");
        let written = text(callee, self.source);
        let name = written.split('<').next().unwrap_or(written).trim();
        let first = || arguments.and_then(|a| a.named_child(0));
        let template = || {
            let mut inner = callee;
            while inner.kind() == "qualified_identifier" {
                inner = inner.child_by_field_name("name")?;
            }
            let arguments = inner.child_by_field_name("arguments")?;
            let first = arguments.named_child(0)?;
            Some(self.types(depth).written(first))
        };
        match name.strip_prefix("std::").unwrap_or(name) {
            "static_cast" | "dynamic_cast" | "const_cast" | "reinterpret_cast" => {
                return template().map_or(Value::Unknown, Value::Of);
            }
            made @ ("make_unique" | "make_shared") => {
                let pointer = match made {
                    "make_unique" => "std::unique_ptr",
                    _ => "std::shared_ptr",
                };
                return template().map_or(Value::Unknown, |of| {
                    Value::Of(Written::Named(pointer.to_string(), vec![of]))
                });
            }
            "move" | "forward" | "ref" | "cref" | "as_const" if name.starts_with("std::") => {
                return first().map_or(Value::Unknown, |of| self.value(of, depth, fuel));
            }
            made @ ("string" | "to_string") if name.starts_with("std::") => {
                let made = made.strip_prefix("to_").unwrap_or(made);
                return Value::Of(Written::Named(format!("std::{made}"), Vec::new()));
            }
            _ => {}
        }
        let of = match callee.kind() {
            // `Box<Cart>(cart)`
            "template_function" => {
                let name = callee.child_by_field_name("name");
                let arguments = callee.child_by_field_name("arguments");
                let types = self.types(depth);
                let given = arguments.map(named_children).into_iter().flatten();
                let given: Vec<Written> = given.map(|a| types.written(a)).collect();
                let name = name.map_or("", |n| text(n, self.source)).to_string();
                Value::Either(
                    Box::new(Value::Name(name.clone())),
                    Box::new(Value::Type(Written::Named(name, given))),
                )
            }
            _ => self.value(callee, depth, fuel),
        };
        match of {
            Value::Unknown => Value::Unknown,
            Value::Either(function, made) => {
                let given = given(arguments);
                Value::Either(
                    Box::new(Value::Call(function, given.clone())),
                    Box::new(Value::Call(made, given)),
                )
            }
            of => Value::Call(Box::new(of), given(arguments)),
        }
    }

    /// What `declarator` in `declaration` makes a variable hold.
    fn held_by(
        &self,
        declaration: Node<'t>,
        declarator: Node<'t>,
        depth: usize,
        fuel: usize,
    ) -> Value {
        let Some(of) = declaration.child_by_field_name("type") else {
            return Value::Unknown;
        };
        if !is_auto(of) {
            let inner = match declarator.kind() {
                "init_declarator" => declarator.child_by_field_name("declarator"),
                _ => Some(declarator),
            };
            return Value::Of(self.types(depth).declared(of, inner));
        }
        let value = declarator
            .child_by_field_name("value")
            .or_else(|| declaration.child_by_field_name("value"));
        match (value, fuel.checked_sub(1)) {
            (Some(value), Some(fuel)) => self.value(value, depth, fuel),
            _ => Value::Unknown,
        }
    }

    /// Whether the call being read is on something it can change.
    pub(crate) fn manner(&self, place: &Place) -> Manner {
        let is_member = |n: &&Node| n.kind() == "field_expression";
        // The call, and what is read of it.
        let call = self.stack.last().filter(|n| n.kind() == "call_expression");
        let callee = call.and_then(|c| c.child_by_field_name("function"));
        match (callee.as_ref().filter(is_member), place) {
            (Some(member), _) => self.manner_of(*member),
            (None, Place::Bare(_) | Place::Own(_)) => self.manner_of_own(),
            _ => Manner::Unknown,
        }
    }

    /// Of `this`.
    fn manner_of_own(&self) -> Manner {
        let mut around = self.stack.iter().rev();
        let function = around.find(|n| n.kind() == "function_definition");
        match function.map(|f| mode(*f)) {
            Some(Mode::Const | Mode::ConstLvalue) => Manner::Constant,
            Some(_) => Manner::Changeable,
            None => Manner::Unknown,
        }
    }

    /// Of what stands in front of the `.` or `->` in `member`.
    fn manner_of(&self, member: Node<'t>) -> Manner {
        let Some(of) = member.child_by_field_name("argument") else {
            return Manner::Unknown;
        };
        let is_arrow = is_arrow(member);
        match of.kind() {
            "this" => self.manner_of_own(),
            "identifier" => {
                let name = text(of, self.source);
                match self.declaration_of(name, of.start_byte()) {
                    Some((declaration, declarator)) => {
                        self.manner_of_variable(declaration, declarator, is_arrow)
                    }
                    // What a member points to can be changed even if the member can't.
                    None if is_arrow => Manner::Unknown,
                    None => self.manner_of_own(),
                }
            }
            "field_expression" if !is_arrow && !self::is_arrow(of) => self.manner_of(of),
            "call_expression" => {
                let callee = of.child_by_field_name("function");
                match callee.map_or("", |c| text(c, self.source)) {
                    "std::move" => Manner::Temporary,
                    "std::as_const" => Manner::Constant,
                    _ => Manner::Unknown,
                }
            }
            _ => Manner::Unknown,
        }
    }

    fn manner_of_variable(
        &self,
        declaration: Node<'t>,
        declarator: Node<'t>,
        is_arrow: bool,
    ) -> Manner {
        let is_const = named_children(declaration)
            .into_iter()
            .any(|c| c.kind() == "type_qualifier" && text(c, self.source).starts_with("const"));
        let of = declaration.child_by_field_name("type");
        let is_open = of.is_none_or(is_auto);
        let mut is_pointer = false;
        let mut is_reference = false;
        let mut next = Some(declarator);
        while let Some(declarator) = next {
            is_pointer |= declarator.kind() == "pointer_declarator";
            is_reference |= declarator.kind() == "reference_declarator";
            if declarator.kind() == "structured_binding_declarator" {
                return Manner::Unknown;
            }
            let first = declarator.named_child(0).filter(|_| is_reference);
            next = declarator.child_by_field_name("declarator").or(first);
        }
        match (is_const, is_arrow) {
            (_, true) if !is_pointer => Manner::Unknown,
            (true, _) => Manner::Constant,
            (false, true) => Manner::Changeable,
            (false, false) if is_open && is_reference => Manner::Unknown,
            (false, false) => Manner::Changeable,
        }
    }

    /// The declaration of the variable `name` in sight at `position`, and its own part of it.
    fn declaration_of(&self, name: &str, position: usize) -> Option<(Node<'t>, Node<'t>)> {
        let is_it = |declarator: &Node<'t>| {
            declared_name(*declarator).is_some_and(|own| text(own, self.source) == name)
        };
        let named = |declaration: Node<'t>| -> Option<(Node<'t>, Node<'t>)> {
            let mut cursor = declaration.walk();
            let mut all = declaration.children_by_field_name("declarator", &mut cursor);
            all.find(is_it).map(|declarator| (declaration, declarator))
        };
        for around in self.stack.iter().rev() {
            let found = match around.kind() {
                "class_specifier" | "struct_specifier" | "namespace_definition" => return None,
                "compound_statement" | "case_statement" | "for_statement" | "init_statement"
                | "condition_clause" => {
                    let children = self.declaring(*around);
                    let before = children.iter().rev().filter(|c| c.end_byte() <= position);
                    before.copied().find_map(named)
                }
                "for_range_loop" => named(*around),
                "function_definition" | "lambda_expression" | "catch_clause" => {
                    let declarator = around.child_by_field_name("declarator");
                    let function = declarator.and_then(|d| match d.kind() {
                        "abstract_function_declarator" => Some(d),
                        _ => function_declarator(d),
                    });
                    let list = function
                        .unwrap_or(*around)
                        .child_by_field_name("parameters");
                    let list = list.map(named_children).into_iter().flatten();
                    list.into_iter().find_map(named)
                }
                _ => None,
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// What the variable `name` holds at `position`, or `None` if the function has none.
    fn variable(&self, name: &str, position: usize, depth: usize, fuel: usize) -> Option<Value> {
        for at in (0..depth.min(self.stack.len())).rev() {
            let around = self.stack[at];
            let found = match around.kind() {
                "class_specifier" | "struct_specifier" | "namespace_definition" => return None,
                "compound_statement" | "case_statement" | "declaration_list" | "for_statement"
                | "init_statement" => self.declared_in(around, name, position, at + 1, fuel),
                "if_statement" | "while_statement" | "switch_statement" => around
                    .child_by_field_name("condition")
                    .and_then(|c| self.declared_in(c, name, position, at + 1, fuel)),
                "condition_clause" => self.declared_in(around, name, position, at + 1, fuel),
                "for_range_loop" => self.gone_through(around, name, position, at + 1, fuel),
                "function_definition" | "lambda_expression" => {
                    let declarator = around.child_by_field_name("declarator");
                    let function = declarator.and_then(|d| match d.kind() {
                        "abstract_function_declarator" => Some(d),
                        _ => function_declarator(d),
                    });
                    let list = function.and_then(|f| f.child_by_field_name("parameters"));
                    self.parameter(list, name, at + 1)
                }
                "catch_clause" => {
                    self.parameter(around.child_by_field_name("parameters"), name, at + 1)
                }
                _ => None,
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    fn parameter(&self, list: Option<Node<'t>>, name: &str, depth: usize) -> Option<Value> {
        let own = list.map(named_children).into_iter().flatten().find(|p| {
            let own = p.child_by_field_name("declarator").and_then(declared_name);
            own.is_some_and(|own| text(own, self.source) == name)
        })?;
        let is_open = own.child_by_field_name("type").is_none_or(is_auto);
        Some(match is_open {
            true => Value::Unknown,
            false => Value::Of(self.types(depth).parameter(own)),
        })
    }

    /// The last declaration of `name` right in `around` that ends before `position`.
    fn declared_in(
        &self,
        around: Node<'t>,
        name: &str,
        position: usize,
        depth: usize,
        fuel: usize,
    ) -> Option<Value> {
        let children = self.declaring(around);
        let children = children.iter().rev();
        let mut before = children
            .filter(|child| child.end_byte() <= position)
            .copied();
        before.find_map(|child| match child.kind() {
            "declaration" => self.declared_by(child, name, depth, fuel),
            "init_statement" | "preproc_if" | "preproc_ifdef" | "preproc_else" => {
                self.declared_in(child, name, position, depth, fuel)
            }
            _ => None,
        })
    }

    /// The children of `block` that can declare something.
    fn declaring(&self, block: Node<'t>) -> Rc<Vec<Node<'t>>> {
        if let Some(known) = self.declaring.borrow().get(&block.id()) {
            return known.clone();
        }
        let mut found = named_children(block);
        found.retain(|child| {
            matches!(
                child.kind(),
                "declaration"
                    | "alias_declaration"
                    | "type_definition"
                    | "class_specifier"
                    | "struct_specifier"
                    | "init_statement"
                    | "preproc_if"
                    | "preproc_ifdef"
                    | "preproc_else"
            )
        });
        let found = Rc::new(found);
        let mut known = self.declaring.borrow_mut();
        known.insert(block.id(), found.clone());
        found
    }

    fn declared_by(
        &self,
        declaration: Node<'t>,
        name: &str,
        depth: usize,
        fuel: usize,
    ) -> Option<Value> {
        let mut cursor = declaration.walk();
        let declarators: Vec<Node> = declaration
            .children_by_field_name("declarator", &mut cursor)
            .collect();
        for declarator in declarators {
            if let Some(at) = self.taken_apart(declarator, name) {
                let whole = self.held_by(declaration, declarator, depth, fuel);
                return Some(Value::Part(Box::new(whole), at));
            }
            let own = match function_declarator(declarator) {
                Some(function) => function.child_by_field_name("declarator"),
                None => declared_name(declarator),
            };
            if own.is_none_or(|own| text(own, self.source) != name) {
                continue;
            }
            // `Slice text(data);` can look like a function.
            if function_declarator(declarator).is_some() {
                let of = declaration.child_by_field_name("type")?;
                return Some(Value::Of(self.types(depth).written(of)));
            }
            return Some(self.held_by(declaration, declarator, depth, fuel));
        }
        None
    }

    /// Which part of a thing `name` is in `auto& [id, row]`.
    fn taken_apart(&self, declarator: Node<'t>, name: &str) -> Option<usize> {
        if declarator.kind() == "structured_binding_declarator" {
            let names = named_children(declarator);
            return names.iter().position(|n| text(*n, self.source) == name);
        }
        let inner = declarator
            .child_by_field_name("declarator")
            .or_else(|| child_of_kind(declarator, "structured_binding_declarator"));
        self.taken_apart(inner?, name)
    }

    fn gone_through(
        &self,
        around: Node<'t>,
        name: &str,
        position: usize,
        depth: usize,
        fuel: usize,
    ) -> Option<Value> {
        let over = around.child_by_field_name("right")?;
        let declarator = around.child_by_field_name("declarator")?;
        if over.end_byte() > position {
            return None;
        }
        let part = self.taken_apart(declarator, name);
        let own = declared_name(declarator).filter(|_| part.is_none());
        if part.is_none() && own.is_none_or(|own| text(own, self.source) != name) {
            return None;
        }
        let of = around.child_by_field_name("type")?;
        if !is_auto(of) {
            return Some(Value::Of(self.types(depth).declared(of, Some(declarator))));
        }
        let Some(fuel) = fuel.checked_sub(1) else {
            return Some(Value::Unknown);
        };
        let element = match self.value(over, depth, fuel) {
            Value::Unknown => return Some(Value::Unknown),
            over => Value::Element(Box::new(over)),
        };
        Some(match part {
            Some(at) => Value::Part(Box::new(element), at),
            None => element,
        })
    }
}

/// Whether a `field_expression` is written with `->`.
fn is_arrow(member: Node) -> bool {
    let of = member.child_by_field_name("argument");
    member
        .child_by_field_name("operator")
        .or_else(|| of?.next_sibling())
        .is_some_and(|operator| operator.kind() == "->")
}

/// The type of a number written like this.
fn number_type(written: &str) -> &'static str {
    let is_hex = written.starts_with("0x") || written.starts_with("0X");
    let last = written.chars().next_back().unwrap_or_default();
    let is_real = !is_hex && written.contains(['.', 'e', 'E']);
    match last.to_ascii_lowercase() {
        'f' if is_real => "float",
        _ if is_real => "double",
        'u' => "unsigned int",
        'l' => "long",
        _ => "int",
    }
}

/// `operator bool() const` in a declaration.
fn conversion(declaration: Node) -> Option<Node> {
    let declarator = declaration.child_by_field_name("declarator")?;
    (declarator.kind() == "operator_cast").then_some(declarator)
}

/// The name a `typedef` gives.
fn named_type(declarator: Node) -> Option<Node> {
    match declarator.kind() {
        "type_identifier" => Some(declarator),
        _ => named_type(declarator.child_by_field_name("declarator")?),
    }
}
