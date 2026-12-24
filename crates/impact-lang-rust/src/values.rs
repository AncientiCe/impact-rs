//! What an expression is made of, for the linker to find its type (see
//! `impact_core::receivers`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use impact_core::receivers::{Value, Written};
use impact_core::visible::Given;
use tree_sitter::Node;

use crate::methods::impl_type_name;
use crate::names::{Named, Names};
use crate::opened::Opened;
use crate::references::{path_segments, starts_uppercase};
use crate::types::{named_children, plain, Types, View, TUPLE, UNIT};
use crate::{field_text, join_path};

/// How large what a variable is set to can get before it isn't followed any further.
const MAX_SIZE: usize = 160;

/// How many calls behind each other are followed. The index couldn't hold many more.
const MAX_CHAIN: usize = 32;

/// Whether `call` is at the end of more calls than that: `one().two().three()`.
fn is_long_chain(call: Node) -> bool {
    let mut calls = 0;
    let mut next = Some(call);
    while let Some(node) = next {
        calls += usize::from(node.kind() == "call_expression");
        if calls > MAX_CHAIN {
            return true;
        }
        next = node.child(0);
    }
    false
}

/// The same for what a call is given, which most functions give nothing of.
const MAX_GIVEN: usize = 40;

/// The methods whose type arguments say what they give, or what is inside it.
const TOLD: &[&str] = &["collect", "sum", "product", "into", "parse"];

/// What the library calls a closure that a variable holds.
const CLOSURE: &str = "closure";

/// A variable, where it can be used and what it holds.
struct Local {
    range: Range<usize>,
    value: Rc<Value>,
}

pub(crate) struct Values<'a> {
    pub(crate) types: Types<'a>,
    opened: &'a Opened,
    locals: HashMap<&'a str, Vec<Local>>,
    /// Whether all variables are known.
    is_read: bool,
    /// What the expressions of each node are, from then on.
    known: RefCell<HashMap<usize, Value>>,
}

fn library(name: &str) -> Value {
    Value::Of(plain(name))
}

fn made(name: &str, of: Vec<Value>) -> Value {
    Value::Made(name.to_string(), of)
}

fn member(of: Value, name: &str) -> Value {
    match of {
        Value::Unknown => Value::Unknown,
        of => Value::Member(Box::new(of), name.to_string()),
    }
}

/// `?` and `.await`, which act like a method of what they stand behind.
fn sign(of: Value, name: &str) -> Value {
    match member(of, name) {
        Value::Unknown => Value::Unknown,
        of => handing(Value::Call(Box::new(of), Vec::new()), Vec::new()),
    }
}

fn either(first: Value, second: Value) -> Value {
    match (first, second) {
        (Value::Unknown, one) | (one, Value::Unknown) => one,
        (first, second) => Value::Either(Box::new(first), Box::new(second)),
    }
}

/// `call`, with what it is given.
fn handing(call: Value, mut gives: Vec<Value>) -> Value {
    let gives = match gives.len() {
        1 => gives.remove(0),
        _ => made(TUPLE, gives),
    };
    Value::Handing {
        call: Box::new(call),
        gives: Box::new(match size(&gives, MAX_GIVEN) < MAX_GIVEN {
            true => gives,
            false => Value::Unknown,
        }),
    }
}

/// How many values one is made of, counted no further than `most`.
fn size(value: &Value, most: usize) -> usize {
    if most == 0 {
        return 0;
    }
    let mut count = 1;
    let mut add = |inner: &Value| count += size(inner, most.saturating_sub(count));
    match value {
        Value::Member(of, _)
        | Value::Call(of, _)
        | Value::Index(of, _)
        | Value::Target(of)
        | Value::Pointed(of)
        | Value::Pointer(of)
        | Value::Element(of)
        | Value::Part(of, _)
        | Value::Payload(of, _, _)
        | Value::List(of)
        | Value::Given { to: of, .. }
        | Value::Wanted { to: of, .. } => add(of),
        Value::Either(first, second)
        | Value::Handing {
            call: first,
            gives: second,
        } => {
            add(first);
            add(second);
        }
        Value::Made(_, all) => all.iter().for_each(add),
        _ => {}
    }
    count
}

/// The patterns or expressions between the commas in `node`. One that isn't a node with a
/// name, as `_`, is `None`.
fn separated<'t>(node: Node<'t>) -> Vec<Option<Node<'t>>> {
    let mut cursor = node.walk();
    let mut all = Vec::new();
    let mut current = None;
    let mut is_open = false;
    let mut is_inside = false;
    for child in node.children(&mut cursor) {
        match child.kind() {
            "(" | "[" | "|" if !is_inside => is_inside = true,
            "," => {
                all.push(current.take());
                is_open = false;
            }
            ")" | "]" | "|" => {}
            "line_comment" | "block_comment" | "attribute_item" | "mutable_specifier" => {}
            _ if is_inside => {
                current = Some(child).filter(Node::is_named);
                is_open = true;
            }
            _ => {}
        }
    }
    if is_open {
        all.push(current);
    }
    all
}

impl<'a> Values<'a> {
    pub(crate) fn new(names: &'a Names, opened: &'a Opened) -> Self {
        let mut values = Self {
            types: Types::new(opened.source.as_bytes(), names),
            opened,
            locals: HashMap::new(),
            is_read: false,
            known: RefCell::new(HashMap::new()),
        };
        values.read(opened.tree.root_node());
        values.is_read = true;
        values
    }

    pub(crate) fn is_macro(&self, call: Node) -> bool {
        self.opened.is_macro(call)
    }

    fn text(&self, node: Node) -> &'a str {
        self.types.text(node)
    }

    /// Finds the variables in `node`. Each is worked out from those in front of it.
    fn read(&mut self, node: Node<'a>) {
        let field = |name: &str| node.child_by_field_name(name);
        match node.kind() {
            "function_item" => {
                let parameters = field("parameters").map(named_children);
                if let Some(body) = field("body") {
                    for parameter in parameters.into_iter().flatten() {
                        self.bind_parameter(parameter, Value::Unknown, body.byte_range());
                    }
                }
            }
            "closure_expression" => {
                if let (Some(parameters), Some(body)) = (field("parameters"), field("body")) {
                    let parameters = separated(parameters);
                    let count = parameters.len();
                    for (at, parameter) in parameters.into_iter().enumerate() {
                        let Some(parameter) = parameter else {
                            continue;
                        };
                        let given = self.given_to(node, at, count);
                        self.bind_parameter(parameter, given, body.byte_range());
                    }
                }
            }
            "match_expression" => {
                let (Some(of), Some(body)) = (field("value"), field("body")) else {
                    return;
                };
                self.read(of);
                let of = self.value(of);
                for arm in named_children(body) {
                    if let Some(pattern) = arm.child_by_field_name("pattern") {
                        if let Some(first) = pattern.named_child(0) {
                            self.bind(first, of.clone(), arm.byte_range());
                        }
                    }
                    self.read_inner(arm);
                }
                return;
            }
            "for_expression" => {
                let (Some(over), Some(body)) = (field("value"), field("body")) else {
                    return;
                };
                self.read(over);
                if let Some(pattern) = field("pattern") {
                    let element = Value::Element(Box::new(self.value(over)));
                    self.bind(pattern, element, body.byte_range());
                }
                self.read(body);
                return;
            }
            "let_declaration" => {
                self.read_inner(node);
                if let (Some(pattern), Some(block)) = (field("pattern"), node.parent()) {
                    let set = self.set_to(field("type"), field("value"));
                    self.bind(pattern, set, node.end_byte()..block.end_byte());
                }
                return;
            }
            "let_condition" => {
                self.read_inner(node);
                if let (Some(pattern), Some(set)) = (field("pattern"), field("value")) {
                    let set = self.value(set);
                    self.bind(pattern, set, node.end_byte()..end_of_condition(node));
                }
                return;
            }
            _ => {}
        }
        self.read_inner(node);
    }

    fn read_inner(&mut self, node: Node<'a>) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.is_named() {
                self.read(child);
            }
        }
    }

    /// What `let row: Row = value` sets its pattern to.
    fn set_to(&self, stated: Option<Node<'a>>, value: Option<Node<'a>>) -> Value {
        let Some(stated) = stated else {
            return value.map_or(Value::Unknown, |value| self.value(value));
        };
        if let Some(value) = value.filter(|_| self.leaves_open(stated)) {
            return match self.collected(stated, value) {
                Value::Unknown => either(self.value(value), self.stated(stated)),
                collected => collected,
            };
        }
        self.stated(stated)
    }

    fn stated(&self, of: Node<'a>) -> Value {
        Value::Of(self.types.here(of, View::Inside))
    }

    /// `Vec<_>`
    fn leaves_open(&self, stated: Node) -> bool {
        self.text(stated).contains('_')
            && named_children(stated)
                .into_iter()
                .any(|c| self.text(c) == "_" || self.leaves_open(c))
    }

    /// `rows.iter().collect()` where `stated` says into what, but not of what.
    fn collected(&self, stated: Node<'a>, value: Node<'a>) -> Value {
        let function = value.child_by_field_name("function");
        let function = function.map(|f| f.child_by_field_name("function").unwrap_or(f));
        let of = function
            .filter(|f| field_text(*f, "field", self.types.source) == Some("collect"))
            .and_then(|f| f.child_by_field_name("value"));
        let Some(of) = of else {
            return Value::Unknown;
        };
        match self.types.here(stated, View::Inside) {
            Written::Named(name, arguments) | Written::In(_, name, arguments)
                if arguments.len() == 1 =>
            {
                made(&name, vec![Value::Element(Box::new(self.value(of)))])
            }
            _ => Value::Unknown,
        }
    }

    fn bind_parameter(&mut self, parameter: Node<'a>, given: Value, range: Range<usize>) {
        if parameter.kind() != "parameter" {
            return self.bind(parameter, given, range);
        }
        let of = match parameter.child_by_field_name("type") {
            Some(stated) if self.text(stated) != "_" => self.stated(stated),
            _ => given,
        };
        if let Some(pattern) = parameter.child_by_field_name("pattern") {
            self.bind(pattern, of, range);
        }
    }

    /// Notes the variables of `pattern`, which is matched against `of`.
    fn bind(&mut self, pattern: Node<'a>, of: Value, range: Range<usize>) {
        match pattern.kind() {
            "identifier" | "shorthand_field_identifier" => {
                let value = match size(&of, MAX_SIZE) < MAX_SIZE {
                    true => of,
                    false => Value::Unknown,
                };
                let locals = self.locals.entry(self.types.text(pattern)).or_default();
                locals.push(Local {
                    range,
                    value: Rc::new(value),
                });
            }
            "mut_pattern" | "ref_pattern" | "reference_pattern" => {
                if let Some(inner) = named_children(pattern).pop() {
                    self.bind(inner, of, range);
                }
            }
            "captured_pattern" => {
                for inner in named_children(pattern) {
                    self.bind(inner, of.clone(), range.clone());
                }
            }
            // Every side has the same variables.
            "or_pattern" => {
                if let Some(first) = pattern.named_child(0) {
                    self.bind(first, of, range);
                }
            }
            "slice_pattern" => {
                for inner in separated(pattern).into_iter().flatten() {
                    // `[first, rest @ ..]`
                    let of = match inner.kind() {
                        "captured_pattern" => of.clone(),
                        _ => Value::Index(Box::new(of.clone()), Vec::new()),
                    };
                    self.bind(inner, of, range.clone());
                }
            }
            "tuple_pattern" => {
                self.bind_parts(pattern, range, |at| Value::Part(Box::new(of.clone()), at));
            }
            "tuple_struct_pattern" => {
                let Some(named) = pattern.child_by_field_name("type") else {
                    return;
                };
                let name = self.last_name(named);
                let named_so = self.matched(named);
                let is_case = self.is_case(named);
                self.bind_parts(pattern, range, |at| {
                    let case = format!("{name}.{at}");
                    if is_case {
                        return either(member(of.clone(), &case), member(named_so.clone(), &case));
                    }
                    let of = either(of.clone(), named_so.clone());
                    either(member(of.clone(), &case), member(of, &at.to_string()))
                });
            }
            "struct_pattern" => {
                let Some(named) = pattern.child_by_field_name("type") else {
                    return;
                };
                let case = self.is_case(named).then(|| self.last_name(named));
                let of = either(of, self.matched(named));
                for field in named_children(pattern) {
                    let Some(name) = field.child_by_field_name("name") else {
                        continue;
                    };
                    let path = match case {
                        Some(case) => format!("{case}.{}", self.text(name)),
                        None => self.text(name).to_string(),
                    };
                    let inner = field.child_by_field_name("pattern").unwrap_or(name);
                    self.bind(inner, member(of.clone(), &path), range.clone());
                }
            }
            _ => {}
        }
    }

    fn bind_parts(
        &mut self,
        pattern: Node<'a>,
        range: Range<usize>,
        part: impl Fn(usize) -> Value,
    ) {
        let mut is_counted = true;
        for (at, inner) in separated(pattern).into_iter().enumerate() {
            let Some(inner) = inner else {
                continue;
            };
            // Behind `..` it can't be told which part one is.
            is_counted &= inner.kind() != "remaining_field_pattern";
            let of = match is_counted {
                true => part(at),
                false => Value::Unknown,
            };
            self.bind(inner, of, range.clone());
        }
    }

    fn last_name(&self, path: Node<'a>) -> &'a str {
        let path = path.child_by_field_name("name").unwrap_or(path);
        self.text(path)
    }

    /// Whether a path in a pattern or a struct expression names the variant of an enum.
    pub(crate) fn is_case(&self, path: Node) -> bool {
        let of = path.child_by_field_name("path");
        of.is_some_and(|of| {
            let mut segments = Vec::new();
            path_segments(of, self.types.source, &mut segments);
            segments.last().is_some_and(|last| starts_uppercase(last))
        })
    }

    /// Something of the type that a path in a pattern or a struct expression names.
    pub(crate) fn matched(&self, path: Node<'a>) -> Value {
        if self.is_case(path) {
            let of = path.child_by_field_name("path");
            return of.map_or(Value::Unknown, |of| Value::Of(self.type_of_path(of)));
        }
        if matches!(self.text(path), "Some" | "None" | "Ok" | "Err") {
            return Value::Unknown;
        }
        Value::Of(self.type_of_path(path))
    }

    /// The type that a path in an expression names.
    fn type_of_path(&self, path: Node<'a>) -> Written {
        let parameters = self.types.parameters(path, View::Inside);
        // `<Row as Named>::name`
        if path.kind() == "bracketed_type" {
            let Some(inner) = path.named_child(0) else {
                return Written::Unknown;
            };
            let inner = inner.child_by_field_name("type").unwrap_or(inner);
            return self.types.written(inner, &parameters);
        }
        let of = self.types.written(path, &parameters);
        match of {
            Written::Named(name, _) if name == "Self" => self.own_type(path),
            of => of,
        }
    }

    /// What `Self` is for the code at `node`.
    fn own_type(&self, node: Node<'a>) -> Written {
        let mut around = node.parent();
        while let Some(one) = around {
            if one.kind() == "impl_item" {
                let of = one.child_by_field_name("type");
                return of.map_or(Written::Unknown, |of| self.types.here(of, View::Inside));
            }
            if one.kind() == "trait_item" {
                break;
            }
            around = one.parent();
        }
        plain("Self")
    }

    /// What stands in front of a `.` among a macro's tokens, `token` being the last of it.
    pub(crate) fn token(&self, token: Node<'a>) -> Value {
        let before = token.prev_sibling().filter(|sign| sign.kind() == ".");
        match (token.kind(), before.and_then(|sign| sign.prev_sibling())) {
            ("identifier", Some(of)) => member(self.token(of), self.text(token)),
            ("identifier" | "self", None) if before.is_none() => self.value(token),
            _ => Value::Unknown,
        }
    }

    /// The types around the code at `node`, the nearest first, each as its members' paths have
    /// it.
    pub(crate) fn around(&self, node: Node<'a>) -> Vec<String> {
        let mut found = Vec::new();
        let mut around = node.parent();
        while let Some(one) = around {
            let name = match one.kind() {
                "impl_item" => impl_type_name(one, self.types.source),
                "trait_item" => field_text(one, "name", self.types.source),
                _ => None,
            };
            if let Some(name) = name {
                let module = self.types.names.module(one.start_byte());
                found.push(format!("::{}", join_path(module, name)));
            }
            around = one.parent();
        }
        found
    }

    pub(crate) fn is_local(&self, name: Node<'a>) -> bool {
        self.local(self.text(name), name.start_byte()).is_some()
    }

    fn local(&self, name: &str, at: usize) -> Option<&Value> {
        let locals = self.locals.get(name)?.iter();
        let nearest = locals
            .filter(|local| local.range.contains(&at))
            .max_by_key(|local| local.range.start)?;
        Some(&nearest.value)
    }

    /// What a function hands the closure it is given, as parameter number `parameter`.
    fn given_to(&self, closure: Node<'a>, parameter: usize, count: usize) -> Value {
        let arguments = closure.parent().filter(|p| p.kind() == "arguments");
        let Some((arguments, call)) = arguments.and_then(|a| Some((a, a.parent()?))) else {
            return Value::Unknown;
        };
        let all = named_children(arguments);
        let argument = all.iter().position(|a| *a == closure);
        let callee = call.child_by_field_name("function");
        let (Some(argument), Some(callee)) = (argument, callee) else {
            return Value::Unknown;
        };
        if self.is_macro(call) {
            return Value::Unknown;
        }
        let to = self.callee(callee).0;
        if to == Value::Unknown {
            return to;
        }
        Value::Given {
            to: Box::new(to),
            given: some_arguments(all.len()),
            argument,
            parameter,
            count,
        }
    }

    /// What is called, and its type arguments.
    fn callee(&self, function: Node<'a>) -> (Value, Option<Node<'a>>) {
        if function.kind() == "generic_function" {
            let told = function.child_by_field_name("type_arguments");
            let function = function.child_by_field_name("function");
            return (
                function.map_or(Value::Unknown, |f| self.callee(f).0),
                told.and_then(|told| told.named_child(0)),
            );
        }
        (self.value(function), None)
    }

    pub(crate) fn value(&self, node: Node<'a>) -> Value {
        if !self.is_read {
            return self.worked_out(node);
        }
        if let Some(known) = self.known.borrow().get(&node.id()) {
            return known.clone();
        }
        let found = self.worked_out(node);
        self.known.borrow_mut().insert(node.id(), found.clone());
        found
    }

    fn worked_out(&self, node: Node<'a>) -> Value {
        let field = |name: &str| node.child_by_field_name(name);
        let inner = |of: Option<Node<'a>>| of.map_or(Value::Unknown, |of| self.value(of));
        let children = || named_children(node);
        match node.kind() {
            "identifier" => self.named(node),
            "self" => Value::Of(self.own_type(node)),
            "scoped_identifier" => self.path(node),
            "field_expression" => match field_text(node, "field", self.types.source) {
                Some(name) => member(inner(field("value")), name),
                None => Value::Unknown,
            },
            "call_expression" if is_long_chain(node) => Value::Unknown,
            "call_expression" => self.call(node),
            "reference_expression" => inner(field("value")),
            "parenthesized_expression" => inner(children().first().copied()),
            "unary_expression" => {
                let of = inner(children().first().copied());
                match node.child(0).is_some_and(|sign| sign.kind() == "*") {
                    true if of != Value::Unknown => Value::Target(Box::new(of)),
                    _ => of,
                }
            }
            "try_expression" => sign(inner(children().first().copied()), "?"),
            "await_expression" => sign(inner(children().first().copied()), "await"),
            "binary_expression" => match field_text(node, "operator", self.types.source) {
                Some("&&" | "||" | "==" | "!=" | "<" | "<=" | ">" | ">=") => library("bool"),
                _ => Value::Unknown,
            },
            "string_literal" | "raw_string_literal" => library("str"),
            "char_literal" => library("char"),
            "boolean_literal" => library("bool"),
            "integer_literal" | "float_literal" => library(""),
            "unit_expression" => library(UNIT),
            "type_cast_expression" => field("type").map_or(Value::Unknown, |of| self.stated(of)),
            "index_expression" => {
                let children = children();
                let of = inner(children.first().copied());
                let is_range = children
                    .get(1)
                    .is_some_and(|i| i.kind() == "range_expression");
                match of {
                    Value::Unknown => Value::Unknown,
                    of if is_range => of,
                    of => Value::Index(Box::new(of), some_arguments(1)),
                }
            }
            "array_expression" => made("Array", vec![inner(children().first().copied())]),
            "tuple_expression" => {
                let parts = children().into_iter();
                made(TUPLE, parts.map(|part| self.value(part)).collect())
            }
            "range_expression" => made("Range", vec![inner(children().first().copied())]),
            "struct_expression" => field("name").map_or(Value::Unknown, |of| self.matched(of)),
            "if_expression" => {
                let other = field("alternative").and_then(|other| other.named_child(0));
                either(inner(field("consequence")), inner(other))
            }
            "match_expression" => {
                let arms = field("body").map(named_children).into_iter().flatten();
                let arms = arms.filter_map(|arm| arm.child_by_field_name("value"));
                arms.map(|arm| self.value(arm))
                    .reduce(either)
                    .unwrap_or(Value::Unknown)
            }
            "block" => {
                let last = children().pop();
                // `return` and the like, and what ends in a semicolon.
                let is_value = |last: &Node| !last.kind().ends_with("_declaration");
                let last = last.filter(is_value).map(|last| match last.kind() {
                    "expression_statement" => last
                        .named_child(0)
                        .filter(|_| last.child_count() == 1)
                        .map_or(Value::Unknown, |of| self.value(of)),
                    _ => self.value(last),
                });
                last.unwrap_or(Value::Unknown)
            }
            "unsafe_block" => inner(children().first().copied()),
            "closure_expression" => made(CLOSURE, vec![inner(field("body"))]),
            "async_block" => made("Future", vec![inner(children().pop())]),
            _ => Value::Unknown,
        }
    }

    fn named(&self, node: Node<'a>) -> Value {
        let name = self.text(node);
        if let Some(local) = self.local(name, node.start_byte()) {
            return local.clone();
        }
        if name == "Self" {
            return Value::Type(self.own_type(node));
        }
        match self.types.names.find(name, node.start_byte()) {
            _ if name == "None" => made("Option", vec![Value::Unknown]),
            Named::In(module, name) => Value::In(module, name),
            _ => Value::Unknown,
        }
    }

    fn path(&self, node: Node<'a>) -> Value {
        let (Some(of), Some(name)) = (
            node.child_by_field_name("path"),
            field_text(node, "name", self.types.source),
        ) else {
            return Value::Unknown;
        };
        let mut segments = Vec::new();
        path_segments(of, self.types.source, &mut segments);
        let is_type = of.kind() == "bracketed_type"
            || matches!(&segments[..], [only] if is_primitive(only))
            || segments.last().is_some_and(|last| starts_uppercase(last));
        if is_type {
            return match self.type_of_path(of) {
                Written::Unknown => Value::Unknown,
                of => Value::Member(Box::new(Value::Type(of)), name.to_string()),
            };
        }
        let module = self.types.names.module_at(&segments, node.start_byte());
        module.map_or(Value::Unknown, |module| Value::In(module, name.to_string()))
    }

    fn call(&self, node: Node<'a>) -> Value {
        let (Some(function), Some(arguments)) = (
            node.child_by_field_name("function"),
            node.child_by_field_name("arguments"),
        ) else {
            return Value::Unknown;
        };
        let given = named_children(arguments);
        let first = || given.first().map_or(Value::Unknown, |of| self.value(*of));
        if self.is_macro(node) {
            return match self.last_name(function) {
                "vec" => made("Vec", vec![first()]),
                "format" => library("String"),
                "dbg" => first(),
                _ => Value::Unknown,
            };
        }
        if function.kind() == "identifier" {
            match self.text(function) {
                "Some" => return made("Option", vec![first()]),
                "Ok" => return made("Result", vec![first(), Value::Unknown]),
                "Err" => return made("Result", vec![Value::Unknown, first()]),
                _ => {}
            }
        }
        let (callee, told) = self.callee(function);
        match (&callee, told) {
            (Value::Unknown, _) => return Value::Unknown,
            (Value::Made(name, gives), _) if name == CLOSURE => {
                return gives.first().cloned().unwrap_or(Value::Unknown);
            }
            // Of a `&Row` or an `Arc<Row>` it is just another one.
            (Value::Member(of, name), None) if name == "clone" && given.is_empty() => {
                return (**of).clone();
            }
            (Value::Member(_, name), Some(told)) if TOLD.contains(&name.as_str()) => {
                let whole = self.collected(told, node);
                let whole = match self.leaves_open(told) {
                    true => whole,
                    false => self.stated(told),
                };
                return match name.as_str() {
                    "parse" => made("Result", vec![whole, Value::Unknown]),
                    _ => whole,
                };
            }
            // What the library has so many of that it isn't worth telling them apart.
            (Value::In(module, name), _) if is_of_library(module) => {
                if let Some(known) = of_library(name, &first) {
                    return known;
                }
                let gives = given.iter().map(|of| self.handed(*of)).collect();
                let of = Value::Member(Box::new(library("")), name.clone());
                return handing(Value::Call(Box::new(of), Vec::new()), gives);
            }
            _ => {}
        }
        let is_followed = matches!(callee, Value::Member(..) | Value::In(..));
        let call = Value::Call(Box::new(callee), some_arguments(given.len()));
        match told {
            // `extensions.get::<State>()`
            Some(told) if is_followed => handing(call, vec![self.stated(told)]),
            None if is_followed => {
                let gives = given.iter().map(|of| self.handed(*of)).collect();
                handing(call, gives)
            }
            _ => call,
        }
    }

    /// What an argument leads to: of a closure or a function what it gives.
    fn handed(&self, argument: Node<'a>) -> Value {
        match argument.kind() {
            "closure_expression" => {
                let body = argument.child_by_field_name("body");
                body.map_or(Value::Unknown, |body| self.value(body))
            }
            "identifier" | "scoped_identifier" => {
                let of = self.value(argument);
                match of {
                    Value::In(..) | Value::Member(..) => {
                        let call = |count| Value::Call(Box::new(of.clone()), some_arguments(count));
                        either(either(call(1), call(0)), of.clone())
                    }
                    of => of,
                }
            }
            _ => self.value(argument),
        }
    }
}

fn is_of_library(module: &str) -> bool {
    let first = module.split("::").next().unwrap_or(module);
    matches!(first, "std" | "core" | "alloc")
}

/// What a function of the standard library gives that isn't only what it is given.
fn of_library(name: &str, first: &dyn Fn() -> Value) -> Option<Value> {
    Some(match name {
        "take" | "replace" | "min" | "max" => first(),
        "once" | "repeat" => made("Iterator", vec![first()]),
        "ready" => made("Future", vec![first()]),
        "spawn" => match first() {
            Value::Made(name, gives) if name == CLOSURE => made("JoinHandle", gives),
            _ => Value::Unknown,
        },
        _ => return None,
    })
}

/// The arguments of a call. Rust has no names for them.
fn some_arguments(count: usize) -> Vec<Given> {
    vec![Given::Argument("_".to_string()); count]
}

fn is_primitive(name: &str) -> bool {
    matches!(
        name,
        "str"
            | "char"
            | "bool"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
    )
}

/// Where the variables of an `if let` end.
fn end_of_condition(node: Node) -> usize {
    let mut around = node.parent();
    while let Some(one) = around {
        let body = match one.kind() {
            "if_expression" => one.child_by_field_name("consequence"),
            "while_expression" => one.child_by_field_name("body"),
            "match_arm" => Some(one),
            _ => None,
        };
        if let Some(body) = body {
            return body.end_byte();
        }
        around = one.parent();
    }
    node.end_byte()
}
