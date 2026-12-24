//! What a type annotation says, for the linker (see `impact_core::receivers`).

use impact_core::receivers::{Value, Written};
use impact_core::visible::Given;
use tree_sitter::Node;

use crate::find_child_of_kind;
use crate::names::Imported;
use crate::scopes::{parameters, property_name, type_parameters, From};
use crate::values::{element, item, member, target, Reader};

/// The types that JavaScript and its platforms have, as far as they are common.
const LIBRARY_TYPES: &[&str] = &[
    "AbortController",
    "AbortSignal",
    "Array",
    "ArrayBuffer",
    "ArrayLike",
    "AsyncGenerator",
    "AsyncIterable",
    "AsyncIterableIterator",
    "AsyncIterator",
    "Blob",
    "BodyInit",
    "Buffer",
    "CloseEvent",
    "Console",
    "Crypto",
    "CryptoKey",
    "CustomEvent",
    "DataView",
    "Date",
    "DOMException",
    "Document",
    "DocumentFragment",
    "Element",
    "Error",
    "ErrorOptions",
    "Event",
    "EventTarget",
    "ExecutionContext",
    "File",
    "Float32Array",
    "Float64Array",
    "FormData",
    "Generator",
    "HTMLElement",
    "Headers",
    "HeadersInit",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Iterable",
    "IterableIterator",
    "Iterator",
    "IteratorResult",
    "JsonWebKey",
    "Location",
    "Map",
    "MessageEvent",
    "Navigator",
    "Node",
    "NodeList",
    "Promise",
    "PromiseLike",
    "PropertyDescriptor",
    "PropertyKey",
    "RangeError",
    "ReadableStream",
    "ReadableStreamDefaultReader",
    "ReadonlyArray",
    "ReadonlyMap",
    "ReadonlySet",
    "Record",
    "ReferenceError",
    "RegExp",
    "RegExpExecArray",
    "RegExpMatchArray",
    "Request",
    "RequestInfo",
    "RequestInit",
    "Response",
    "ResponseInit",
    "Set",
    "SharedArrayBuffer",
    "Storage",
    "String",
    "SubtleCrypto",
    "SyntaxError",
    "Text",
    "TextDecoder",
    "TextEncoder",
    "TransformStream",
    "TypeError",
    "URL",
    "URLSearchParams",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakRef",
    "WeakSet",
    "WebSocket",
    "Window",
    "WritableStream",
    "WritableStreamDefaultWriter",
];

/// The types that are the first of what they are made with, as far as members go.
const WRAPPERS: &[&str] = &[
    "Partial",
    "Required",
    "Readonly",
    "NonNullable",
    "Omit",
    "Pick",
    "Exclude",
    "Extract",
    "NoInfer",
];

impl<'t> Reader<'t> {
    /// The type written at `node`. `of` is the declaration that this belongs to, if it is read
    /// from outside, where the type parameters of a function stand for whatever a call says.
    pub(crate) fn written(&self, node: Node<'t>, of: Option<Node<'t>>) -> Written {
        let first = |node: Node<'t>| match first_named(node) {
            Some(inner) => self.written(inner, of),
            None => Written::Unknown,
        };
        let library = |name: &str| Written::Named(name.to_string(), Vec::new());
        match node.kind() {
            "type_annotation" | "parenthesized_type" | "optional_type" | "readonly_type"
            | "constraint" | "default_type" => first(node),
            "type_predicate" | "type_predicate_annotation" => library("boolean"),
            "asserts" | "asserts_annotation" => library("undefined"),
            "predefined_type" => match self.text(node) {
                name @ ("string" | "number" | "boolean" | "symbol") => library(name),
                "void" => library("undefined"),
                _ => Written::Unknown,
            },
            "literal_type" => match first_named(node).map_or("", |n| n.kind()) {
                "string" => library("string"),
                "number" | "unary_expression" => library("number"),
                "true" | "false" => library("boolean"),
                _ => library("undefined"),
            },
            "template_literal_type" | "index_type_query" => library("string"),
            "this_type" => library("Self"),
            "type_identifier" | "identifier" => self.type_called(node, Vec::new(), of),
            "nested_type_identifier" | "member_expression" => self.nested_type(node, Vec::new()),
            "generic_type" => {
                let Some(name) = node.child_by_field_name("name") else {
                    return Written::Unknown;
                };
                let arguments = node.child_by_field_name("type_arguments");
                let arguments = arguments.map_or(Vec::new(), |a| self.each_written(a, of));
                match name.kind() {
                    "nested_type_identifier" => self.nested_type(name, arguments),
                    _ => self.type_called(name, arguments, of),
                }
            }
            "array_type" => Written::Named("Array".to_string(), vec![first(node)]),
            "tuple_type" => {
                let mut cursor = node.walk();
                let parts: Vec<Node> = node.named_children(&mut cursor).collect();
                if parts.iter().any(|part| part.kind() == "rest_type") {
                    return Written::Named("Array".to_string(), vec![Written::Unknown]);
                }
                let parts = parts.into_iter().enumerate().map(|(at, part)| {
                    let of_part = part.child_by_field_name("type").unwrap_or(part);
                    (at.to_string(), self.written(of_part, of))
                });
                Written::Tuple(parts.collect())
            }
            "union_type" => {
                let mut parts = Vec::new();
                self.united(node, of, &mut parts);
                one_of(parts)
            }
            // One that is worked out step by step could be anything.
            "conditional_type" if self.is_recursive(node) => Written::Unknown,
            // It is one of the two.
            "conditional_type" => {
                let branches = ["consequence", "alternative"];
                let branches = branches
                    .into_iter()
                    .filter_map(|b| node.child_by_field_name(b));
                let branches = branches.filter(|b| self.text(*b) != "never");
                one_of(branches.map(|b| self.written(b, of)).collect())
            }
            "intersection_type" => {
                let mut cursor = node.walk();
                let parts = node.named_children(&mut cursor);
                // `string & {}`
                let parts = parts.filter(|part| self.text(*part) != "{}");
                let mut parts: Vec<Written> = parts.map(|part| self.written(part, of)).collect();
                match parts.len() {
                    1 => parts.remove(0),
                    _ => Written::All(parts),
                }
            }
            "function_type" | "constructor_type" => {
                let gives = ["return_type", "type"];
                let gives = gives.iter().find_map(|f| node.child_by_field_name(f));
                let gives = gives.map_or(Written::Unknown, |g| self.written(g, of));
                Written::Function(self.taken_by(node, of), Box::new(gives))
            }
            "object_type" => self.object_type(node, of),
            _ => Written::Unknown,
        }
    }

    pub(crate) fn each_written(&self, list: Node<'t>, of: Option<Node<'t>>) -> Vec<Written> {
        let mut cursor = list.walk();
        let list = list.named_children(&mut cursor);
        list.filter(|n| n.kind() != "comment")
            .map(|n| self.written(n, of))
            .collect()
    }

    /// The types of what a function takes, `...[cart, order]` being two of them.
    fn taken_by(&self, function: Node<'t>, of: Option<Node<'t>>) -> Vec<Written> {
        let mut takes = Vec::new();
        for parameter in parameters(function) {
            let stated = parameter.child_by_field_name("type");
            let written = stated.map_or(Written::Unknown, |t| self.written(t, of));
            match (is_rest(parameter), written) {
                (true, Written::Tuple(parts)) => takes.extend(parts.into_iter().map(|(_, w)| w)),
                (true, Written::Named(name, mut of)) if name == "Array" && of.len() == 1 => {
                    takes.push(of.remove(0));
                }
                (_, written) => takes.push(written),
            }
        }
        takes
    }

    /// The types in a union, without those that have no members.
    fn united(&self, node: Node<'t>, of: Option<Node<'t>>, parts: &mut Vec<Written>) {
        let mut cursor = node.walk();
        for part in node.named_children(&mut cursor) {
            match part.kind() {
                "union_type" => self.united(part, of, parts),
                _ if matches!(self.text(part), "null" | "undefined" | "void" | "never") => {}
                "comment" => {}
                _ => parts.push(self.written(part, of)),
            }
        }
    }

    fn object_type(&self, node: Node<'t>, of: Option<Node<'t>>) -> Written {
        let mut cursor = node.walk();
        let mut parts = Vec::new();
        for part in node.named_children(&mut cursor) {
            let stated = part.child_by_field_name("type");
            let name = part.child_by_field_name("name");
            let name = name.and_then(|n| property_name(n, self.source));
            match (part.kind(), name) {
                ("comment", _) => {}
                ("property_signature", Some(name)) => {
                    let written = stated.map_or(Written::Unknown, |t| self.written(t, of));
                    parts.push((name.to_string(), written));
                }
                ("method_signature", Some(name)) => {
                    let gives = part.child_by_field_name("return_type");
                    let gives = gives.map_or(Written::Unknown, |g| self.written(g, of));
                    let takes = self.taken_by(part, of);
                    let written = Written::Function(takes, Box::new(gives));
                    parts.push((name.to_string(), written));
                }
                // `{ [name: string]: Cart }`
                ("index_signature", _) if part.child_by_field_name("index_type").is_some() => {
                    let written = stated.map_or(Written::Unknown, |t| self.written(t, of));
                    let key = Written::Named("string".to_string(), Vec::new());
                    return Written::Named("Record".to_string(), vec![key, written]);
                }
                ("index_signature", _) => return self.mapped_type(part, of),
                ("call_signature" | "construct_signature", _) if node.named_child_count() == 1 => {
                    let gives = ["return_type", "type"];
                    let gives = gives.iter().find_map(|f| part.child_by_field_name(f));
                    let gives = gives.map_or(Written::Unknown, |g| self.written(g, of));
                    return Written::Function(self.taken_by(part, of), Box::new(gives));
                }
                _ => return Written::Unknown,
            }
        }
        Written::Tuple(parts)
    }

    /// Whether the alias that `node` is in names itself.
    fn is_recursive(&self, node: Node<'t>) -> bool {
        let around = std::iter::successors(Some(node), Node::parent);
        let mut around = around.skip_while(|n| n.kind() != "type_alias_declaration");
        let name = around.next().and_then(|n| n.child_by_field_name("name"));
        name.is_some_and(|name| self.names_type(node, self.text(name)))
    }

    fn names_type(&self, node: Node<'t>, name: &str) -> bool {
        if node.kind() == "type_identifier" {
            return self.text(node) == name;
        }
        let mut cursor = node.walk();
        let mut children = node.named_children(&mut cursor);
        children.any(|child| self.names_type(child, name))
    }

    /// `{ [K in keyof Cart]?: Cart[K] }` has what a `Cart` has.
    fn mapped_type(&self, signature: Node<'t>, of: Option<Node<'t>>) -> Written {
        let clause = find_child_of_kind(signature, "mapped_type_clause");
        let name = clause.and_then(|c| c.child_by_field_name("name"));
        let over = clause.and_then(|c| c.child_by_field_name("type"));
        let gives = signature.child_by_field_name("type");
        let (Some(name), Some(over), Some(gives)) = (name, over, gives) else {
            return Written::Unknown;
        };
        let is_same = self.text(gives).contains(&format!("[{}]", self.text(name)));
        match first_named(over).filter(|_| over.kind() == "index_type_query") {
            Some(whose) if is_same => self.written(whose, of),
            Some(_) => Written::Unknown,
            None => {
                let key = Written::Named("string".to_string(), Vec::new());
                Written::Named("Record".to_string(), vec![key, self.written(gives, of)])
            }
        }
    }

    /// The type that a name with nothing in front of it stands for.
    fn type_called(
        &self,
        node: Node<'t>,
        mut arguments: Vec<Written>,
        of: Option<Node<'t>>,
    ) -> Written {
        let name = self.text(node);
        if let Some((binding, is_top)) = self.scopes.type_named(name, node.start_byte()) {
            return match binding.from {
                From::TypeParameter(parameter, declaration, at) => {
                    self.type_parameter(parameter, declaration, at, of)
                }
                From::Type(_) if is_top => {
                    Written::In(self.names.module().to_string(), name.to_string(), arguments)
                }
                From::Type(declaration) => self.local_type(declaration),
                _ => Written::Unknown,
            };
        }
        match self.names.imported(name) {
            Some(Imported::Name(module, name)) => return Written::In(module, name, arguments),
            Some(Imported::Outside(name)) => return Written::Named(name, arguments),
            Some(Imported::Module(_) | Imported::Unclear) => return Written::Unknown,
            None => {}
        }
        match name {
            "ThisType" => Written::Tuple(Vec::new()),
            _ if WRAPPERS.contains(&name) && !arguments.is_empty() => arguments.remove(0),
            _ if LIBRARY_TYPES.contains(&name) => Written::Named(name.to_string(), arguments),
            _ => Written::Unknown,
        }
    }

    fn type_parameter(
        &self,
        parameter: Node<'t>,
        declaration: Node<'t>,
        at: usize,
        of: Option<Node<'t>>,
    ) -> Written {
        let is_type = match declaration.kind() {
            "class_declaration" | "abstract_class_declaration" | "interface_declaration" => {
                self.scopes.path(declaration).is_some()
            }
            // Others only are another name for a type.
            "type_alias_declaration" => object_types(declaration, self.source).is_some(),
            _ => false,
        };
        let name = parameter.child_by_field_name("name");
        match (is_type, name) {
            (true, Some(name)) => Written::Named(self.text(name).to_string(), Vec::new()),
            _ if of == Some(declaration) => Written::Parameter(at),
            // `extends` is all that is known of it in there.
            _ => match parameter.child_by_field_name("constraint") {
                Some(bound) if of.is_none() => self.nested(|| self.written(bound, None)),
                _ => Written::Unknown,
            },
        }
    }

    /// A type that a function declares for itself.
    fn local_type(&self, declaration: Node<'t>) -> Written {
        if let Some((module, name)) = self.scopes.path(declaration).and_then(split) {
            return Written::In(module, name, Vec::new());
        }
        match declaration.kind() {
            "class_declaration" | "abstract_class_declaration" => {
                self.nested(|| Written::All(self.extended(declaration)))
            }
            "type_alias_declaration" => match declaration.child_by_field_name("value") {
                Some(value) => self.nested(|| self.written(value, None)),
                None => Written::Unknown,
            },
            _ => Written::Unknown,
        }
    }

    /// `core.Schema`, where `core` can be a module or what a module has.
    fn nested_type(&self, node: Node<'t>, arguments: Vec<Written>) -> Written {
        let written = self.text(node);
        let Some((first, rest)) = written.split_once('.') else {
            return Written::Unknown;
        };
        let rest = rest.replace('.', "::");
        if self.scopes.type_named(first, node.start_byte()).is_some() {
            return Written::Unknown;
        }
        match self.names.imported(first) {
            Some(Imported::Module(module)) => Written::In(module, rest, arguments),
            Some(Imported::Name(module, name)) => {
                Written::In(module, format!("{name}::{rest}"), arguments)
            }
            Some(Imported::Outside(name)) => Written::Named(format!("{name}::{rest}"), arguments),
            None if first == "globalThis" && LIBRARY_TYPES.contains(&rest.as_str()) => {
                Written::Named(rest, arguments)
            }
            None if matches!(first, "JSX" | "NodeJS" | "Intl" | "WebAssembly") => {
                Written::Named(format!("{first}::{rest}"), arguments)
            }
            _ => Written::Unknown,
        }
    }

    /// What is of the type written at `node`, which can depend on what other things are:
    /// `Cart['rows']`, `typeof cart`, `ReturnType<typeof makeCart>`.
    pub(crate) fn of_type(&self, node: Node<'t>, of: Option<Node<'t>>) -> Value {
        let inner = |node: Node<'t>| match first_named(node) {
            Some(inner) => self.of_type(inner, of),
            None => Value::Unknown,
        };
        match node.kind() {
            "type_annotation" | "parenthesized_type" | "readonly_type" => inner(node),
            "this_type" => Value::Own,
            "lookup_type" => {
                let mut cursor = node.walk();
                let parts: Vec<Node> = node.named_children(&mut cursor).collect();
                let [object, index] = parts[..] else {
                    return Value::Unknown;
                };
                let object = self.of_type(object, of);
                match first_named(index).filter(|_| index.kind() == "literal_type") {
                    Some(name) if name.kind() == "string" => {
                        let name = property_name(name, self.source).unwrap_or_default();
                        member(object, name)
                    }
                    Some(at) if at.kind() == "number" => match self.text(at).parse() {
                        Ok(at) => item(object, at),
                        Err(_) => Value::Unknown,
                    },
                    _ if self.text(index) == "number" => element(object),
                    _ => Value::Unknown,
                }
            }
            "type_query" => match first_named(node) {
                Some(of) if matches!(of.kind(), "identifier" | "member_expression" | "this") => {
                    self.value(of)
                }
                _ => Value::Unknown,
            },
            "generic_type" => {
                let name = node.child_by_field_name("name");
                let arguments = node.child_by_field_name("type_arguments");
                let first = arguments.and_then(first_named);
                match (name.map_or("", |n| self.text(n)), first) {
                    ("ReturnType" | "InstanceType", Some(first)) => match self.of_type(first, of) {
                        Value::Unknown => Value::Unknown,
                        called => Value::Call(Box::new(called), vec![Given::Spread]),
                    },
                    ("Awaited", Some(first)) => target(self.of_type(first, of)),
                    (name, Some(first)) if WRAPPERS.contains(&name) => self.of_type(first, of),
                    _ => known(self.written(node, of)),
                }
            }
            "union_type" => {
                let mut cursor = node.walk();
                let parts = node.named_children(&mut cursor);
                let mut parts =
                    parts.filter(|p| !matches!(self.text(*p), "null" | "undefined" | "void"));
                match (parts.next(), parts.next()) {
                    (Some(only), None) => self.of_type(only, of),
                    _ => known(self.written(node, of)),
                }
            }
            _ => known(self.written(node, of)),
        }
    }

    /// The types a class, interface or alias says it extends.
    pub(crate) fn extended(&self, declaration: Node<'t>) -> Vec<Written> {
        let mut found = Vec::new();
        let mut cursor = declaration.walk();
        for child in declaration.named_children(&mut cursor) {
            match child.kind() {
                "class_heritage" | "extends_type_clause" | "implements_clause" => {
                    let mut inner = child.walk();
                    for clause in child.named_children(&mut inner) {
                        match clause.kind() {
                            "extends_clause" => found.push(self.base(clause)),
                            "implements_clause" => found.extend(self.each_written(clause, None)),
                            "comment" => {}
                            // Plain JavaScript has the base right there.
                            _ => found.push(self.written(clause, None)),
                        }
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// `extends Box<Cart>`
    fn base(&self, clause: Node<'t>) -> Written {
        let arguments = clause.child_by_field_name("type_arguments");
        let arguments = arguments.map_or(Vec::new(), |a| self.each_written(a, None));
        match clause.child_by_field_name("value") {
            Some(value) if value.kind() == "identifier" => {
                let is_class = self.scopes.value(self.text(value), value.start_byte());
                match is_class {
                    // `const Base = mixin(Other)`
                    Some((binding, _)) if !matches!(binding.from, From::Type(_)) => {
                        Written::Unknown
                    }
                    _ => self.type_called(value, arguments, None),
                }
            }
            Some(value) if value.kind() == "member_expression" => {
                self.nested_type(value, arguments)
            }
            _ => Written::Unknown,
        }
    }

    /// The type parameters of a class or interface, with what they are if nothing says so.
    pub(crate) fn parameters_of(&self, declaration: Node<'t>) -> Vec<(String, Written)> {
        let own = type_parameters(declaration).into_iter();
        own.filter_map(|parameter| {
            let name = self.text(parameter.child_by_field_name("name")?);
            let bound = parameter.child_by_field_name("value");
            let bound = bound.or_else(|| parameter.child_by_field_name("constraint"));
            let bound = bound.map_or(Written::Unknown, |b| self.written(b, None));
            Some((name.to_string(), bound))
        })
        .collect()
    }
}

/// The object types that an alias is made of, if it is an own type with members.
pub(crate) fn object_types<'t>(alias: Node<'t>, source: &str) -> Option<Vec<Node<'t>>> {
    let value = alias.child_by_field_name("value")?;
    // What a value of the same name is can't be told from it.
    if !matches!(value.kind(), "object_type" | "intersection_type") || is_shared(alias, source) {
        return None;
    }
    let has_members = |of: &Node| {
        let mut cursor = of.walk();
        let found = of
            .named_children(&mut cursor)
            .any(|m| matches!(m.kind(), "property_signature" | "method_signature"));
        found
    };
    let found: Vec<Node> = match value.kind() {
        "object_type" => vec![value],
        "intersection_type" => {
            let mut parts = Vec::new();
            intersected(value, &mut parts);
            let own = parts.into_iter().filter(|p| p.kind() == "object_type");
            own.collect()
        }
        _ => Vec::new(),
    };
    let found: Vec<Node> = found.into_iter().filter(has_members).collect();
    (!found.is_empty()).then_some(found)
}

/// Whether a function or variable next to an alias or enum has its name.
pub(crate) fn is_shared(declaration: Node, source: &str) -> bool {
    let name = |of: Node| {
        let name = of.child_by_field_name("name");
        name.and_then(|n| source.get(n.byte_range()))
    };
    let own = name(declaration);
    let statement = declaration
        .parent()
        .filter(|p| p.kind() == "export_statement");
    let Some(block) = statement.unwrap_or(declaration).parent() else {
        return false;
    };
    let mut cursor = block.walk();
    let is_shared = block.named_children(&mut cursor).any(|statement| {
        let declared = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        declared.is_some_and(|declared| match declared.kind() {
            "function_declaration" | "function_signature" => name(declared) == own,
            "lexical_declaration" | "variable_declaration" => {
                let mut cursor = declared.walk();
                let is_own = declared.named_children(&mut cursor).any(|d| name(d) == own);
                is_own
            }
            _ => false,
        })
    });
    is_shared
}

/// Each part of `A & B & C`.
pub(crate) fn intersected<'t>(node: Node<'t>, parts: &mut Vec<Node<'t>>) {
    let mut cursor = node.walk();
    for part in node.named_children(&mut cursor) {
        match part.kind() {
            "intersection_type" => intersected(part, parts),
            "comment" => {}
            _ => parts.push(part),
        }
    }
}

/// Whether a parameter is `...rest`.
pub(crate) fn is_rest(parameter: Node) -> bool {
    let pattern = parameter.child_by_field_name("pattern");
    pattern.unwrap_or(parameter).kind() == "rest_pattern"
}

fn one_of(mut parts: Vec<Written>) -> Written {
    parts.dedup();
    match parts.len() {
        0 => Written::Named("undefined".to_string(), Vec::new()),
        1 => parts.remove(0),
        _ if parts.contains(&Written::Unknown) => Written::Unknown,
        _ => Written::OneOf(parts),
    }
}

fn known(written: Written) -> Value {
    match written {
        Written::Unknown => Value::Unknown,
        written => Value::Of(written),
    }
}

/// The module and the name in a path.
pub(crate) fn split(path: &str) -> Option<(String, String)> {
    let (module, name) = path.rsplit_once("::")?;
    Some((module.to_string(), name.to_string()))
}

pub(crate) fn first_named(node: Node) -> Option<Node> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|c| c.kind() != "comment");
    found
}
