//! What an expression is made of, for the linker to find its type (see
//! `impact_core::receivers`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use impact_core::receivers::{Value, Written, WHOLE};
use impact_core::visible::Given;
use tree_sitter::Node;

use crate::imports::resolve_specifier;
use crate::names::{Imported, Names};
use crate::scopes::{parameters, property_name, Binding, From, Scopes, Step, This};
use crate::written::{first_named, is_rest, split};
use crate::{is_function_value, ts_string_text, TsAdapter};

/// How far expressions, the variables in them and the types those take from what is around
/// them are followed into each other.
const MAX_DEPTH: usize = 48;

/// How many steps it can take to say what one expression is made of.
const MAX_STEPS: usize = 1000;

/// How much an expression can be made of before nothing is said about it.
const MAX_SIZE: usize = 300;

/// How many levels of JSON it can have, of the 128 that can be read.
const MAX_LEVELS: usize = 90;

/// How many parts of an object literal are looked at.
const MAX_PARTS: usize = 40;

/// The object that has what every file can use without importing it.
const GLOBAL: &str = "globalThis";

pub(crate) struct Reader<'t> {
    pub(crate) source: &'t str,
    pub(crate) scopes: Scopes<'t>,
    pub(crate) names: Names,
    file_path: String,
    adapter: &'t TsAdapter,
    /// Whether the file is JavaScript, which has no types.
    pub(crate) is_plain: bool,
    depth: Cell<usize>,
    steps: Cell<usize>,
    /// What each expression is.
    known: Known,
    /// What the code around each expression wants it to be.
    known_wanted: Known,
}

/// By node, `None` while it is being worked out.
type Known = RefCell<HashMap<usize, Option<Value>>>;

impl<'t> Reader<'t> {
    pub(crate) fn new(
        root: Node<'t>,
        source: &'t str,
        file_path: &str,
        module: &str,
        is_test: bool,
        adapter: &'t TsAdapter,
    ) -> Self {
        Self {
            source,
            scopes: Scopes::new(root, source, module, is_test),
            names: Names::new(root, source.as_bytes(), file_path, module, adapter),
            file_path: file_path.to_string(),
            adapter,
            is_plain: !file_path.ends_with(".ts") && !file_path.ends_with(".tsx"),
            depth: Cell::new(0),
            steps: Cell::new(0),
            known: Known::default(),
            known_wanted: Known::default(),
        }
    }

    pub(crate) fn text(&self, node: Node) -> &'t str {
        self.scopes.text(node)
    }

    /// `read`, one step further into what depends on each other, or what says nothing if that
    /// is too far.
    pub(crate) fn nested<T: Nothing>(&self, read: impl FnOnce() -> T) -> T {
        let depth = self.depth.get();
        let steps = if depth == 0 { 0 } else { self.steps.get() + 1 };
        self.steps.set(steps);
        if depth >= MAX_DEPTH || steps > MAX_STEPS {
            return T::nothing();
        }
        self.depth.set(depth + 1);
        let found = read();
        self.depth.set(depth);
        found
    }

    /// `read`, once for each `node`. What depends on itself says nothing.
    fn once(&self, all: &Known, node: Node<'t>, read: impl FnOnce() -> Value) -> Value {
        if let Some(known) = all.borrow().get(&node.id()) {
            return known.clone().unwrap_or(Value::Unknown);
        }
        all.borrow_mut().insert(node.id(), None);
        let depth = self.depth.get();
        let found = match self.nested(read) {
            value if is_too_much(&value) => Value::Unknown,
            value => value,
        };
        // What was cut short here can be known from elsewhere.
        match depth + MAX_DEPTH / 4 < MAX_DEPTH || found != Value::Unknown {
            true => {
                all.borrow_mut().insert(node.id(), Some(found.clone()));
            }
            false => {
                all.borrow_mut().remove(&node.id());
            }
        }
        found
    }

    pub(crate) fn value(&self, node: Node<'t>) -> Value {
        match node.kind() {
            "string" | "template_string" => library("string"),
            "number" => library("number"),
            "true" | "false" => library("boolean"),
            "regex" => library("RegExp"),
            _ => self.once(&self.known, node, || self.read(node)),
        }
    }

    fn read(&self, node: Node<'t>) -> Value {
        let field = |name: &str| node.child_by_field_name(name);
        let inner = |name: &str| field(name).map_or(Value::Unknown, |n| self.value(n));
        let first = || first_named(node).map_or(Value::Unknown, |n| self.value(n));
        match node.kind() {
            "identifier" | "shorthand_property_identifier" => self.name(node),
            "undefined" | "null" => library("undefined"),
            "this" => self.this(node),
            "super" => match self.this(node) {
                Value::Own => Value::Base,
                _ => Value::Unknown,
            },
            "parenthesized_expression" | "non_null_expression" => first(),
            "await_expression" => target(first()),
            "satisfies_expression" => match first() {
                Value::Unknown => self.last_type(node),
                known => known,
            },
            "as_expression" => {
                let mut cursor = node.walk();
                let is_const = node.children(&mut cursor).any(|c| c.kind() == "const");
                match is_const {
                    true => first(),
                    false => self.last_type(node),
                }
            }
            "type_assertion" => {
                let stated = first_named(node).and_then(first_named);
                stated.map_or(Value::Unknown, |t| self.of_type(t, None))
            }
            "member_expression" => {
                if let Some(checked) = self.checked(node) {
                    return checked;
                }
                let name = field("property").map_or("", |n| self.text(n));
                member(inner("object"), name)
            }
            "subscript_expression" => match field("index") {
                Some(index) if index.kind() == "string" => {
                    let name = property_name(index, self.source).unwrap_or_default();
                    member(inner("object"), name)
                }
                Some(index) if index.kind() == "number" => match self.text(index).parse() {
                    Ok(at) => item(inner("object"), at),
                    Err(_) => Value::Unknown,
                },
                _ => match inner("object") {
                    Value::Unknown => Value::Unknown,
                    of => Value::Index(Box::new(of), vec![Given::Argument("_".to_string())]),
                },
            },
            "call_expression" => self.call(node),
            "new_expression" => {
                let Some(made) = field("constructor") else {
                    return Value::Unknown;
                };
                self.with_types(node, self.value(made))
            }
            "ternary_expression" => any(vec![inner("consequence"), inner("alternative")]),
            "assignment_expression" => inner("right"),
            "augmented_assignment_expression" => {
                match field("operator").map_or("", |o| self.text(o)) {
                    "??=" | "||=" => any(vec![inner("left"), inner("right")]),
                    "&&=" => inner("right"),
                    _ => Value::Unknown,
                }
            }
            "binary_expression" => match field("operator").map_or("", |o| o.kind()) {
                "&&" => inner("right"),
                "||" | "??" => any(vec![inner("left"), inner("right")]),
                "+" => match inner("left") {
                    left if left == library("string") => left,
                    _ => library("number"),
                },
                "-" | "*" | "/" | "%" | "**" | "|" | "&" | "^" | "<<" | ">>" | ">>>" => {
                    library("number")
                }
                _ => library("boolean"),
            },
            "unary_expression" => match field("operator").map_or("", |o| o.kind()) {
                "typeof" => library("string"),
                "void" => library("undefined"),
                "!" | "delete" => library("boolean"),
                _ => library("number"),
            },
            "update_expression" => library("number"),
            "sequence_expression" => {
                let last = node.named_child_count().checked_sub(1);
                let last = last.and_then(|last| node.named_child(last));
                last.map_or(Value::Unknown, |n| self.value(n))
            }
            "array" => self.array(node),
            "object" => self.object(node),
            "arrow_function" | "function_expression" => self.function(node),
            "jsx_element" | "jsx_self_closing_element" | "jsx_fragment" => library("JSX::Element"),
            _ => Value::Unknown,
        }
    }

    /// The type behind `as` or `satisfies`.
    fn last_type(&self, node: Node<'t>) -> Value {
        let last = node.named_child_count().checked_sub(1);
        let last = last.and_then(|last| node.named_child(last));
        last.map_or(Value::Unknown, |t| self.of_type(t, None))
    }

    /// What code around `node`, a name or names with dots between them, has found it to be.
    fn checked(&self, node: Node<'t>) -> Option<Value> {
        let (binding, _) = self.scopes.value(self.text(node), node.start_byte())?;
        Some(self.bound(node, binding))
    }

    fn name(&self, node: Node<'t>) -> Value {
        let name = self.text(node);
        if let Some((binding, is_top)) = self.scopes.value(name, node.start_byte()) {
            return match is_top {
                true => match self.whole_module(binding) {
                    Some(module) => Value::In(module, WHOLE.to_string()),
                    None => Value::In(self.names.module().to_string(), name.to_string()),
                },
                false => self.bound(node, binding),
            };
        }
        match self.names.imported(name) {
            Some(Imported::Name(module, name)) => Value::In(module, name),
            Some(Imported::Module(module)) => Value::In(module, WHOLE.to_string()),
            Some(Imported::Outside(name)) => {
                Value::Type(Written::Named(name.to_string(), Vec::new()))
            }
            Some(Imported::Unclear) => Value::Unknown,
            None if name == "undefined" => library("undefined"),
            None if name == GLOBAL => library(GLOBAL),
            None => member(library(GLOBAL), name),
        }
    }

    /// The module that a variable is set to, as in `const shop = require('./shop')`.
    fn whole_module(&self, binding: &Binding<'t>) -> Option<String> {
        let From::Variable(declarator) = binding.from else {
            return None;
        };
        let value = declarator.child_by_field_name("value")?;
        self.loaded(value).filter(|_| binding.steps.is_empty())
    }

    /// The module that `require('./shop')` or `import('./shop')` gives.
    fn loaded(&self, call: Node<'t>) -> Option<String> {
        if call.kind() == "await_expression" {
            return self.loaded(first_named(call)?);
        }
        let callee = call.child_by_field_name("function")?;
        if !matches!(self.text(callee), "require" | "import") {
            // `const load = () => import('./shop')`
            let name = Some(callee).filter(|callee| callee.kind() == "identifier")?;
            let (binding, _) = self.scopes.value(self.text(name), name.start_byte())?;
            let From::Variable(declarator) = binding.from else {
                return None;
            };
            let load = declarator.child_by_field_name("value")?;
            let import = load
                .child_by_field_name("body")?
                .child_by_field_name("function")?;
            let is_import = binding.steps.is_empty() && import.kind() == "import";
            return self.loaded(import.parent().filter(|_| is_import)?);
        }
        let specifier = first_named(call.child_by_field_name("arguments")?)?;
        let specifier = ts_string_text(specifier, self.source.as_bytes())?;
        resolve_specifier(&self.file_path, &specifier, &self.adapter.path_aliases)
    }

    /// Whether the name at `node` is one that `const { open } = require('./shop')` gives the
    /// whole file.
    pub(crate) fn is_import(&self, node: Node<'t>) -> bool {
        let Some((binding, true)) = self.scopes.value(self.text(node), node.start_byte()) else {
            return false;
        };
        let From::Variable(declarator) = binding.from else {
            return false;
        };
        let value = declarator.child_by_field_name("value");
        value.is_some_and(|value| self.loaded(value).is_some())
    }

    /// What a name that is bound inside a function or block stands for at `node`.
    pub(crate) fn bound(&self, node: Node<'t>, binding: &Binding<'t>) -> Value {
        self.steps(self.source_of(node, binding), &binding.steps)
    }

    /// What a pattern takes the property that the name at `node` stands for from, and what it
    /// is called there.
    pub(crate) fn taken_from(&self, node: Node<'t>) -> Option<(Value, &'t str)> {
        let (binding, _) = self.scopes.value(self.text(node), node.start_byte())?;
        let is_default = matches!(binding.steps.last(), Some(Step::Or(_)));
        let end = binding.steps.len() - usize::from(is_default);
        let steps = binding.steps.get(..end)?;
        let (Step::Property(name), before) = steps.split_last()? else {
            return None;
        };
        Some((self.steps(self.source_of(node, binding), before), *name))
    }

    fn steps(&self, of: Value, steps: &[Step<'t>]) -> Value {
        steps.iter().fold(of, |of, step| match step {
            Step::Property(name) => member(of, name),
            Step::Item(at) => item(of, *at),
            Step::Or(other) => match self.value(*other) {
                // `{}` and `[]` say less than what they stand in for.
                Value::Parts(parts) if parts.is_empty() => of,
                _ if of != Value::Unknown => of,
                other => other,
            },
            Step::Rest => Value::Unknown,
        })
    }

    fn source_of(&self, node: Node<'t>, binding: &Binding<'t>) -> Value {
        let stated = |of: Node<'t>| {
            let stated = of.child_by_field_name("type");
            stated.map(|t| self.of_type(t, None))
        };
        match &binding.from {
            From::Parameter {
                parameter,
                function,
                at,
                count,
            } => {
                if let Some(stated) = stated(*parameter) {
                    return stated;
                }
                self.once(&self.known, *parameter, || {
                    let set = parameter.child_by_field_name("value");
                    match self.given_as(*function, *at, *count) {
                        _ if is_rest(*parameter) => Value::Unknown,
                        Value::Unknown => set.map_or(Value::Unknown, |v| self.value(v)),
                        given => given,
                    }
                })
            }
            From::Variable(declarator) => {
                if let Some(stated) = stated(*declarator) {
                    return stated;
                }
                match declarator.child_by_field_name("value") {
                    Some(value) if !is_empty(value) => match self.loaded(value) {
                        Some(module) => Value::In(module, WHOLE.to_string()),
                        None => self.value(value),
                    },
                    _ => {
                        let name = self.text(node);
                        let set = self.scopes.only_set(name, node.start_byte());
                        set.map_or(Value::Unknown, |v| self.value(v))
                    }
                }
            }
            From::Loop(statement) => {
                let operator = statement.child_by_field_name("operator");
                let of = statement.child_by_field_name("right");
                match (operator.map_or("", |o| self.text(o)), of) {
                    ("in", _) => library("string"),
                    (_, Some(of)) => element(self.value(of)),
                    _ => Value::Unknown,
                }
            }
            From::Function(function) => self.function(*function),
            From::Type(declaration) => match self.scopes.path(*declaration).and_then(split) {
                Some((module, name)) => Value::In(module, name),
                None if declaration.kind() == "enum_declaration" => Value::Unknown,
                None => Value::Type(Written::All(self.nested(|| self.extended(*declaration)))),
            },
            From::InstanceOf(class) => match self.value(*class) {
                Value::Unknown => Value::Unknown,
                class => Value::Call(Box::new(class), vec![Given::Spread]),
            },
            From::TypeOf(name @ ("string" | "number" | "boolean")) => library(name),
            From::TypeOf(_) | From::TypeParameter(..) | From::Checked => Value::Unknown,
        }
    }

    pub(crate) fn this(&self, node: Node<'t>) -> Value {
        match self.scopes.this(node.start_byte()) {
            Some(This::Class(class)) => match self.scopes.path(class) {
                Some(_) => Value::Own,
                None => Value::Of(Written::All(self.nested(|| self.extended(class)))),
            },
            Some(This::Object(object)) => self.wanted(object),
            Some(This::Function(function)) => {
                let own = function.child_by_field_name("parameters");
                let own = own.and_then(first_named).filter(|p| {
                    let pattern = p.child_by_field_name("pattern");
                    pattern.is_some_and(|p| p.kind() == "this")
                });
                let stated = own.and_then(|p| p.child_by_field_name("type"));
                stated.map_or(Value::Unknown, |t| self.of_type(t, None))
            }
            None => Value::Unknown,
        }
    }

    fn call(&self, node: Node<'t>) -> Value {
        let Some(callee) = node.child_by_field_name("function") else {
            return Value::Unknown;
        };
        if let Some(module) = self.loaded(node) {
            return Value::In(module, WHOLE.to_string());
        }
        if self.text(callee) == "Promise.all" {
            return self.awaited_together(node);
        }
        if let Some(function) = self.local_function(callee) {
            return self.result(function, None);
        }
        let of = self.value(callee);
        // What another package gives can be made of what it is given.
        let is_plain = || {
            let arguments = node.child_by_field_name("arguments");
            let mut cursor = node.walk();
            let mut given = arguments
                .into_iter()
                .flat_map(|a| a.named_children(&mut cursor).collect::<Vec<_>>());
            node.child_by_field_name("type_arguments").is_none()
                && given.all(|g| matches!(g.kind(), "string" | "number" | "true" | "false"))
        };
        match of {
            Value::Type(Written::Named(..)) if !is_plain() => Value::Unknown,
            of => self.with_types(node, of),
        }
    }

    /// The function around that a bare name calls, if a function or block declares it.
    pub(crate) fn local_function(&self, callee: Node<'t>) -> Option<Node<'t>> {
        if callee.kind() != "identifier" {
            return None;
        }
        let (binding, is_top) = self.scopes.value(self.text(callee), callee.start_byte())?;
        match binding.from {
            _ if is_top || !binding.steps.is_empty() => None,
            From::Function(function) => Some(function),
            From::Variable(declarator) if declarator.child_by_field_name("type").is_none() => {
                let value = declarator.child_by_field_name("value")?;
                is_function_value(value).then_some(value)
            }
            _ => None,
        }
    }

    /// Calls or constructs `of` the way `call` does.
    fn with_types(&self, call: Node<'t>, of: Value) -> Value {
        if of == Value::Unknown {
            return of;
        }
        Value::Call(
            Box::new(self.stating(call, of)),
            given(call.child_by_field_name("arguments")),
        )
    }

    /// `of` with the type arguments that `call` states.
    fn stating(&self, call: Node<'t>, of: Value) -> Value {
        match call.child_by_field_name("type_arguments") {
            Some(stated) => Value::With(Box::new(of), self.each_written(stated, None)),
            None => of,
        }
    }

    /// `Promise.all([load(), cart])`, as if it was already awaited.
    fn awaited_together(&self, call: Node<'t>) -> Value {
        let given = call.child_by_field_name("arguments").and_then(first_named);
        match given {
            Some(list) if list.kind() == "array" && !has_child(list, "spread_element") => {
                let mut cursor = list.walk();
                let parts = list.named_children(&mut cursor);
                let parts = parts.filter(|p| p.kind() != "comment").enumerate();
                let parts = parts.map(|(at, p)| (at.to_string(), target(self.value(p))));
                Value::Parts(parts.collect())
            }
            Some(list) => match element(self.value(list)) {
                Value::Unknown => Value::Unknown,
                one => Value::List(Box::new(target(one))),
            },
            None => Value::Unknown,
        }
    }

    fn array(&self, node: Node<'t>) -> Value {
        let mut cursor = node.walk();
        let parts = node.named_children(&mut cursor);
        let parts = parts.filter(|p| p.kind() != "comment");
        let parts: Vec<Value> = parts
            .take(MAX_PARTS)
            .map(|part| match part.kind() {
                "spread_element" => {
                    element(first_named(part).map_or(Value::Unknown, |p| self.value(p)))
                }
                _ => self.value(part),
            })
            .collect();
        match parts.is_empty() {
            true => library("Array"),
            false => Value::List(Box::new(any(parts))),
        }
    }

    fn object(&self, node: Node<'t>) -> Value {
        let mut cursor = node.walk();
        let mut parts = Vec::new();
        for part in node.named_children(&mut cursor) {
            let key = part.child_by_field_name("key");
            let key = key.and_then(|k| property_name(k, self.source));
            match (part.kind(), key) {
                ("comment", _) => {}
                ("pair", Some(key)) => {
                    let value = part.child_by_field_name("value");
                    let value = value.map_or(Value::Unknown, |v| self.value(v));
                    parts.push((key.to_string(), value));
                }
                ("shorthand_property_identifier", _) => {
                    parts.push((self.text(part).to_string(), self.value(part)));
                }
                // The methods it has are symbols, and nothing says whose.
                _ => return Value::Unknown,
            }
        }
        match parts.len() > MAX_PARTS {
            true => Value::Unknown,
            false => Value::Parts(parts),
        }
    }

    /// A function that isn't called right here.
    fn function(&self, function: Node<'t>) -> Value {
        let takes = parameters(function).into_iter().map(|p| {
            let stated = p.child_by_field_name("type");
            stated.map_or(Written::Unknown, |t| self.written(t, None))
        });
        let gives = function.child_by_field_name("return_type");
        let gives = gives.map_or(Written::Unknown, |t| self.written(t, None));
        Value::Of(Written::Function(takes.collect(), Box::new(gives)))
    }

    /// What `function` gives. `of` is as for `written`.
    pub(crate) fn result(&self, function: Node<'t>, of: Option<Node<'t>>) -> Value {
        if let Some(stated) = function.child_by_field_name("return_type") {
            return self.of_type(stated, of);
        }
        if function.kind().starts_with("generator") || has_child(function, "*") {
            return Value::Unknown;
        }
        let Some(body) = function.child_by_field_name("body") else {
            return Value::Unknown;
        };
        // What an asynchronous one gives counts as awaited: only that can be used.
        let is_async = has_child(function, "async");
        let unwrapped = |value: Value| match is_async {
            true => target(value),
            false => value,
        };
        if body.kind() != "statement_block" {
            return unwrapped(self.value(body));
        }
        let returned = self.scopes.returned(function);
        match returned.is_empty() {
            true => library("undefined"),
            false => unwrapped(any(returned.iter().map(|r| self.value(*r)).collect())),
        }
    }

    /// What parameter number `at` of a function stands for, going by what the function is used
    /// for.
    fn given_as(&self, function: Node<'t>, at: usize, count: usize) -> Value {
        let parent = self.scopes.parent(function);
        if let Some(arguments) = parent.filter(|p| p.kind() == "arguments") {
            return match self.argument(arguments, function) {
                // `loading.then(use, report)`
                Some((Value::Member(_, name), _, 1)) if name == "then" => Value::Unknown,
                Some((to, given, argument)) => Value::Given {
                    to: Box::new(to),
                    given,
                    argument,
                    parameter: at,
                    count,
                },
                None => Value::Unknown,
            };
        }
        match self.wanted(function) {
            Value::Unknown => Value::Unknown,
            function => Value::Part(Box::new(function), at),
        }
    }

    /// What the call with these arguments calls, what it gives, and which of that `argument` is.
    fn argument(
        &self,
        arguments: Node<'t>,
        argument: Node<'t>,
    ) -> Option<(Value, Vec<Given>, usize)> {
        let call = self.scopes.parent(arguments)?;
        let called = call
            .child_by_field_name("function")
            .or_else(|| call.child_by_field_name("constructor"))?;
        let to = self.stating(call, self.value(called));
        let mut cursor = arguments.walk();
        let mut all = arguments
            .named_children(&mut cursor)
            .filter(|a| a.kind() != "comment");
        let at = all.position(|a| a == argument)?;
        let is_known = !matches!(to, Value::Unknown | Value::Type(Written::Named(..)));
        // `const cart: Box<Cart> = box((held) => ..)`
        is_known.then(|| (to, given(Some(arguments)), at))
    }

    /// What the code around `node` wants it to be.
    pub(crate) fn wanted(&self, node: Node<'t>) -> Value {
        self.once(&self.known_wanted, node, || self.wanted_there(node))
    }

    fn wanted_there(&self, node: Node<'t>) -> Value {
        let Some(parent) = self.scopes.parent(node) else {
            return Value::Unknown;
        };
        let stated = |of: Node<'t>| {
            let stated = of.child_by_field_name("type");
            stated.map_or(Value::Unknown, |t| self.of_type(t, None))
        };
        let is_at = |field: &str| parent.child_by_field_name(field) == Some(node);
        match parent.kind() {
            "arguments" => match self.argument(parent, node) {
                Some((to, given, argument)) => Value::Wanted {
                    to: Box::new(to),
                    given,
                    argument,
                },
                None => Value::Unknown,
            },
            "variable_declarator"
            | "public_field_definition"
            | "required_parameter"
            | "optional_parameter" => stated(parent),
            "assignment_expression" if is_at("right") => match parent.child_by_field_name("left") {
                Some(left) if left.kind() == "identifier" => {
                    let name = self.text(left);
                    let bound = self.scopes.value(name, left.start_byte());
                    match bound.map(|(binding, _)| &binding.from) {
                        Some(From::Variable(declarator)) => stated(*declarator),
                        Some(From::Parameter { parameter, .. }) => stated(*parameter),
                        _ => Value::Unknown,
                    }
                }
                Some(left) if left.kind() == "member_expression" => self.value(left),
                _ => Value::Unknown,
            },
            "return_statement" => match self.scopes.returning(parent) {
                Some(function) => self.wanted_from(function),
                None => Value::Unknown,
            },
            "arrow_function" if is_at("body") => self.wanted_from(parent),
            "pair" if is_at("value") => {
                let key = parent.child_by_field_name("key");
                let key = key.and_then(|k| property_name(k, self.source));
                match (key, self.scopes.parent(parent)) {
                    (Some(key), Some(object)) => member(self.wanted(object), key),
                    _ => Value::Unknown,
                }
            }
            "object" if node.kind() == "method_definition" => {
                let name = node.child_by_field_name("name");
                match name.and_then(|n| property_name(n, self.source)) {
                    Some(name) => member(self.wanted(parent), name),
                    None => Value::Unknown,
                }
            }
            "array" => element(self.wanted(parent)),
            "as_expression" | "satisfies_expression" => match self.last_type(parent) {
                Value::Unknown => self.wanted(parent),
                stated => stated,
            },
            "parenthesized_expression" | "await_expression" => self.wanted(parent),
            "ternary_expression" if !is_at("condition") => self.wanted(parent),
            "binary_expression" if is_at("right") => self.wanted(parent),
            "jsx_expression" => {
                let attribute = self.scopes.parent(parent);
                let attribute = attribute.filter(|a| a.kind() == "jsx_attribute");
                attribute.map_or(Value::Unknown, |a| {
                    let name = a.named_child(0).map_or("", |n| self.text(n));
                    member(self.properties(a), name)
                })
            }
            _ => Value::Unknown,
        }
    }

    /// The properties of the component whose attribute this is.
    pub(crate) fn properties(&self, attribute: Node<'t>) -> Value {
        let element = self.scopes.parent(attribute);
        let name = element.and_then(|e| e.child_by_field_name("name"));
        let is_own = |name: &Node| self.text(*name).starts_with(char::is_uppercase);
        match name.filter(is_own).map(|name| self.value(name)) {
            None | Some(Value::Unknown | Value::Type(_)) => Value::Unknown,
            Some(component) => Value::Part(Box::new(component), 0),
        }
    }

    /// What `function` has to return.
    fn wanted_from(&self, function: Node<'t>) -> Value {
        let gives = match function.child_by_field_name("return_type") {
            Some(stated) => self.of_type(stated, None),
            None => match self.wanted(function) {
                Value::Unknown => Value::Unknown,
                function => Value::Call(Box::new(function), vec![Given::Spread]),
            },
        };
        match has_child(function, "async") {
            true => target(gives),
            false => gives,
        }
    }
}

/// What says nothing.
pub(crate) trait Nothing {
    fn nothing() -> Self;
}

impl Nothing for Value {
    fn nothing() -> Self {
        Value::Unknown
    }
}

impl Nothing for Written {
    fn nothing() -> Self {
        Written::Unknown
    }
}

impl<T: Nothing> Nothing for Vec<T> {
    fn nothing() -> Self {
        vec![T::nothing()]
    }
}

/// What a call gives.
fn given(arguments: Option<Node>) -> Vec<Given> {
    let Some(arguments) = arguments else {
        return Vec::new();
    };
    // A tagged template gives its parts.
    if arguments.kind() != "arguments" {
        return vec![Given::Spread];
    }
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .filter(|a| a.kind() != "comment")
        .map(|a| match a.kind() {
            "spread_element" => Given::Spread,
            _ => Given::Argument("_".to_string()),
        })
        .collect()
}

pub(crate) fn has_child(node: Node, kind: &str) -> bool {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).any(|c| c.kind() == kind);
    found
}

/// Whether a variable set to this gets its type from what it is set to later.
fn is_empty(value: Node) -> bool {
    matches!(value.kind(), "null" | "undefined")
}

pub(crate) fn library(name: &str) -> Value {
    Value::Of(Written::Named(name.to_string(), Vec::new()))
}

/// The name a member goes by. Some mean something else to the linker.
pub(crate) fn member_name(name: &str) -> String {
    match name {
        "init" | "self" | "begin" | "subscript" => format!("{name}()"),
        _ => name.to_string(),
    }
}

pub(crate) fn member(of: Value, name: &str) -> Value {
    match of {
        Value::Unknown => Value::Unknown,
        Value::In(module, whole) if whole == WHOLE => Value::In(module, name.to_string()),
        Value::Parts(parts) => {
            let part = parts.into_iter().rfind(|(own, _)| own == name);
            part.map_or(Value::Unknown, |(_, value)| value)
        }
        of => Value::Member(Box::new(of), member_name(name)),
    }
}

/// The module that `of` is, if it is a whole one.
pub(crate) fn whole(of: &Value) -> Option<&str> {
    match of {
        Value::In(module, name) if name == WHOLE => Some(module),
        _ => None,
    }
}

pub(crate) fn element(of: Value) -> Value {
    match of {
        Value::Unknown => Value::Unknown,
        Value::List(one) => *one,
        of => Value::Element(Box::new(of)),
    }
}

/// What awaiting it gives.
pub(crate) fn target(of: Value) -> Value {
    match of {
        Value::Unknown => Value::Unknown,
        of if whole(&of).is_some() => of,
        of @ (Value::Target(_) | Value::Parts(_) | Value::List(_)) => of,
        of => Value::Target(Box::new(of)),
    }
}

/// `of[0]`
pub(crate) fn item(of: Value, at: usize) -> Value {
    match of {
        Value::Unknown => Value::Unknown,
        Value::Parts(_) => member(of, &at.to_string()),
        Value::List(one) => *one,
        of => {
            let index = Value::Index(Box::new(of.clone()), vec![Given::Argument("_".to_string())]);
            Value::Either(
                Box::new(Value::Member(Box::new(of), at.to_string())),
                Box::new(index),
            )
        }
    }
}

/// Any of these. What is nothing has no members, so that it doesn't count.
pub(crate) fn any(all: Vec<Value>) -> Value {
    let nothing = library("undefined");
    let mut found: Vec<Value> = Vec::new();
    for value in all {
        let several = match value {
            Value::OneOf(several) => several,
            value => vec![value],
        };
        for value in several {
            if value != nothing && !found.contains(&value) {
                found.push(value);
            }
        }
    }
    match found.len() {
        0 => nothing,
        1 => found.remove(0),
        _ if found.contains(&Value::Unknown) => Value::Unknown,
        _ => Value::OneOf(found),
    }
}

/// Whether an expression is made of more than is worth following, or nested deeper than the
/// index can be read back with: that is JSON, for which each part is up to three levels.
fn is_too_much(value: &Value) -> bool {
    let mut count = 0;
    let mut stack = vec![(value, 0)];
    while let Some((value, level)) = stack.pop() {
        count += 1;
        if count > MAX_SIZE || level > MAX_LEVELS {
            return true;
        }
        match value {
            Value::Unknown | Value::Name(_) | Value::In(..) | Value::Own | Value::Base => {}
            Value::Of(written) | Value::Type(written) => {
                if level + levels(written) > MAX_LEVELS {
                    return true;
                }
            }
            Value::With(of, stated) => {
                if stated.iter().any(|w| level + levels(w) > MAX_LEVELS) {
                    return true;
                }
                stack.push((of, level + 2));
            }
            Value::Member(of, _)
            | Value::Call(of, _)
            | Value::Index(of, _)
            | Value::Target(of)
            | Value::Pointed(of)
            | Value::Pointer(of)
            | Value::Element(of)
            | Value::Supposed(of)
            | Value::Part(of, _)
            | Value::Payload(of, ..)
            | Value::List(of) => stack.push((of, level + 2)),
            Value::Either(one, other) => stack.extend([(&**one, level + 2), (&**other, level + 2)]),
            Value::OneOf(all) => stack.extend(all.iter().map(|one| (one, level + 2))),
            Value::Parts(parts) => stack.extend(parts.iter().map(|(_, part)| (part, level + 3))),
            Value::Given { to, .. } | Value::Wanted { to, .. } => stack.push((to, level + 2)),
            Value::Made(_, all) => stack.extend(all.iter().map(|v| (v, level + 3))),
            Value::Handing { call, gives } => {
                stack.extend([(&**call, level + 2), (&**gives, level + 2)])
            }
        }
    }
    false
}

/// Whether a type has more levels than can be read back.
pub(crate) fn is_deep(written: &Written) -> bool {
    levels(written) > MAX_LEVELS
}

/// How many levels a type has.
fn levels(written: &Written) -> usize {
    let most = |all: &[Written]| all.iter().map(levels).max().unwrap_or(0);
    2 + match written {
        Written::Unknown | Written::Any | Written::Parameter(_) => 0,
        Written::Named(_, all) | Written::In(_, _, all) => 1 + most(all),
        Written::Tuple(parts) => 1 + parts.iter().map(|(_, w)| levels(w)).max().unwrap_or(0),
        Written::Function(takes, gives) => 1 + most(takes).max(levels(gives)),
        Written::Pointer(of) | Written::AnyOf(of) => levels(of),
        Written::All(all) | Written::OneOf(all) => most(all),
    }
}
