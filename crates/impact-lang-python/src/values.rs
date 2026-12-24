//! What an expression is made of, for the linker to find its type (see
//! `impact_core::receivers`).

use impact_core::receivers::{Value, Written};
use impact_core::visible::Given;
use tree_sitter::Node;

use crate::flow::{none, one_of, Flow};
use crate::imports::Meaning;
use crate::types::{join, named, Types};
use crate::{field_text, named_children, starts_uppercase};

/// Reads the expressions of a file.
pub(crate) struct Reader<'a> {
    pub(crate) source: &'a [u8],
    pub(crate) types: Types<'a>,
}

/// What something that is taken apart holds.
pub(crate) enum Parts {
    Whole(Value),
    Each(Vec<Parts>),
}

/// How many calls behind each other are followed. The index couldn't hold many more.
const MAX_CHAIN: usize = 32;

/// Whether `call` is at the end of more calls than that: `one().two().three()`.
fn is_long_chain(call: Node) -> bool {
    let mut calls = 0;
    let mut next = Some(call);
    while let Some(node) = next {
        calls += usize::from(node.kind() == "call");
        if calls > MAX_CHAIN {
            return true;
        }
        next = node.child(0);
    }
    false
}

impl<'a> Reader<'a> {
    pub(crate) fn text(&self, node: Node) -> &'a str {
        node.utf8_text(self.source).unwrap_or_default()
    }

    pub(crate) fn value(&self, node: Node, flow: &Flow) -> Value {
        match node.kind() {
            "identifier" => self.name(node, flow),
            "attribute" => self.attribute(node, flow),
            "call" if is_long_chain(node) => Value::Unknown,
            "call" => self.call(node, flow),
            "subscript" => self.subscript(node, flow),
            "parenthesized_expression" | "await" | "expression_list" => {
                match named_children(node)[..] {
                    [inner] => self.value(inner, flow),
                    _ => known("tuple"),
                }
            }
            "named_expression" => self.field(node, "value", flow),
            // `one = other = value`
            "assignment" => self.field(node, "right", flow),
            "as_pattern" => node
                .named_child(0)
                .map_or(Value::Unknown, |v| self.value(v, flow)),
            "conditional_expression" => {
                let [then, condition, otherwise] = named_children(node)[..] else {
                    return Value::Unknown;
                };
                let (mut met, mut failed) = (flow.clone(), flow.clone());
                self.narrow(condition, true, &mut met);
                self.narrow(condition, false, &mut failed);
                one_of(vec![self.value(then, &met), self.value(otherwise, &failed)])
            }
            "boolean_operator" => {
                let left = node.child_by_field_name("left");
                let right = node.child_by_field_name("right");
                let (Some(left), Some(right)) = (left, right) else {
                    return Value::Unknown;
                };
                let mut after = flow.clone();
                self.narrow(left, is_and(node), &mut after);
                one_of(vec![self.value(left, flow), self.value(right, &after)])
            }
            "string" | "concatenated_string" => known("str"),
            "integer" => known("int"),
            "float" => known("float"),
            "true" | "false" | "not_operator" | "comparison_operator" => known("bool"),
            "none" => none(),
            "binary_operator" => {
                // `"%s" % name`
                let left = self.field(node, "left", flow);
                match left == known("str") {
                    true => left,
                    false => Value::Unknown,
                }
            }
            "list" | "set" => {
                let mut each: Vec<Value> = Vec::new();
                for item in named_children(node) {
                    each.push(match item.kind() {
                        "comment" => continue,
                        "list_splat" => match item.named_child(0) {
                            Some(all) => element(self.value(all, flow)),
                            None => Value::Unknown,
                        },
                        _ => self.value(item, flow),
                    });
                }
                match each.is_empty() {
                    true => list(Value::Unknown),
                    false => list(one_of(each)),
                }
            }
            "tuple" => known("tuple"),
            "dictionary" | "dictionary_comprehension" => known("dict"),
            "list_comprehension" | "set_comprehension" | "generator_expression" => {
                let mut inside = flow.clone();
                self.enter_comprehension(node, &mut inside);
                list(self.field(node, "body", &inside))
            }
            _ => Value::Unknown,
        }
    }

    fn field(&self, node: Node, field: &str, flow: &Flow) -> Value {
        let inner = node.child_by_field_name(field);
        inner.map_or(Value::Unknown, |inner| self.value(inner, flow))
    }

    fn name(&self, node: Node, flow: &Flow) -> Value {
        let name = self.text(node);
        if let Some(held) = flow.get(name) {
            return held.clone();
        }
        match self.types.names.meaning(name) {
            Meaning::Import(module, original)
                if is_plain(&module) && !starts_uppercase(original) =>
            {
                known("")
            }
            Meaning::Import(module, original) => Value::In(module, original.to_string()),
            Meaning::Own => Value::In(self.module().to_string(), name.to_string()),
            Meaning::Builtin => match self.types.written(node, self.source) {
                Written::Unknown => Value::Unknown,
                written => Value::Type(written),
            },
            Meaning::Module(_) | Meaning::Unknown => Value::Unknown,
        }
    }

    pub(crate) fn module(&self) -> &str {
        self.types.names.scope.module()
    }

    /// The module that an expression is, if an `import` says that it is one.
    pub(crate) fn module_of(&self, node: Node, flow: &Flow) -> Option<String> {
        let head = head(node)?;
        let is_hidden = flow.hides(self.text(head));
        self.types.module(node, self.source).filter(|_| !is_hidden)
    }

    fn attribute(&self, node: Node, flow: &Flow) -> Value {
        if let Some(held) = path(node, self.source).and_then(|path| flow.get(&path)) {
            return held.clone();
        }
        let (Some(object), Some(name)) = (
            node.child_by_field_name("object"),
            field_text(node, "attribute", self.source),
        ) else {
            return Value::Unknown;
        };
        if let Some(module) = self.module_of(object, flow) {
            return match is_plain(&module) && !starts_uppercase(name) {
                true => known(""),
                false => Value::In(module, name.to_string()),
            };
        }
        match name {
            "__dict__" => return known("dict"),
            "__name__" | "__qualname__" | "__module__" | "__doc__" => return known("str"),
            _ => {}
        }
        if name == "__class__" && self.value(object, flow) == Value::Own {
            return Value::Type(named("Self", Vec::new()));
        }
        match self.value(object, flow) {
            Value::Unknown => Value::Unknown,
            of => {
                let member = Value::Member(Box::new(of.clone()), name.to_string());
                match of {
                    // `from shop import cart; cart.Cart`: only the linker knows what is a module.
                    Value::In(module, inner) if !starts_uppercase(&inner) => {
                        let inside = Value::In(join(&module, &inner), name.to_string());
                        Value::Either(Box::new(member), Box::new(inside))
                    }
                    _ => member,
                }
            }
        }
    }

    pub(crate) fn call(&self, node: Node, flow: &Flow) -> Value {
        let Some(callee) = node.child_by_field_name("function") else {
            return Value::Unknown;
        };
        let arguments = arguments(node);
        if let Some(found) = self.special(callee, &arguments, flow) {
            return found;
        }
        let of = self.value(callee, flow);
        let last = match callee.kind() {
            "attribute" => field_text(callee, "attribute", self.source).unwrap_or_default(),
            _ => self.text(callee),
        };
        // What stands after the last dot of a module, if it is one (see `attribute`).
        let inside = match &of {
            Value::Either(_, inside) => &**inside,
            of => of,
        };
        let written = match inside {
            Value::Unknown => return Value::Unknown,
            Value::Type(written) => return Value::Of(written.clone()),
            of if *of == known("") => return of.clone(),
            Value::In(module, name) if starts_uppercase(last) => {
                Some(Written::In(module.clone(), name.clone(), Vec::new()))
            }
            _ => None,
        };
        let called = Value::Call(Box::new(of), vec![Given::Spread]);
        match written {
            // A class from outside the project is one nothing else is known about.
            Some(written) => Value::Either(Box::new(called), Box::new(Value::Of(written))),
            None => called,
        }
    }

    /// The functions of Python itself that hand on what they are given.
    fn special(&self, callee: Node, arguments: &[Node], flow: &Flow) -> Option<Value> {
        let first = || match arguments.first() {
            Some(first) => self.value(*first, flow),
            None => Value::Unknown,
        };
        let is_free = || head(callee).is_some_and(|h| !flow.hides(self.text(h)));
        if callee.kind() == "identifier" {
            let name = self.text(callee);
            if is_free() && matches!(self.types.names.meaning(name), Meaning::Builtin) {
                return Some(match name {
                    "super" => Value::Base,
                    "sorted" | "list" | "set" | "frozenset" | "tuple" | "reversed" | "iter"
                    | "aiter" => match arguments.is_empty() {
                        true => list(Value::Unknown),
                        false => list(element(first())),
                    },
                    "filter" => match arguments.get(1) {
                        Some(of) => list(element(self.value(*of, flow))),
                        None => Value::Unknown,
                    },
                    "next" | "anext" => element(first()),
                    "min" | "max" if arguments.len() == 1 => element(first()),
                    "min" | "max" => {
                        one_of(arguments.iter().map(|a| self.value(*a, flow)).collect())
                    }
                    "type" if arguments.len() == 1 => match first() {
                        Value::Own => Value::Type(named("Self", Vec::new())),
                        Value::Of(written) => Value::Type(written),
                        _ => Value::Unknown,
                    },
                    "repr" | "format" | "input" | "chr" | "hex" | "ascii" | "bin" | "oct" => {
                        known("str")
                    }
                    "len" | "hash" | "ord" | "id" | "sum" | "abs" | "round" => known("int"),
                    "isinstance" | "issubclass" | "callable" | "hasattr" | "any" | "all" => {
                        known("bool")
                    }
                    "open" => known("IO"),
                    "vars" | "globals" | "locals" => known("dict"),
                    "print" => none(),
                    _ => return None,
                });
            }
        }
        let (module, name) = self.imported(callee)?;
        if !is_free() {
            return None;
        }
        Some(match (module.as_str(), name) {
            ("typing" | "typing_extensions", "cast") => {
                self.types.annotated(*arguments.first()?, self.source)
            }
            ("copy", "copy" | "deepcopy" | "replace")
            | ("dataclasses", "replace")
            | ("asyncio", "run" | "wait_for" | "shield" | "create_task" | "ensure_future") => {
                first()
            }
            _ => return None,
        })
    }

    /// The module and the name that something imported has there.
    pub(crate) fn imported(&self, node: Node) -> Option<(String, &'a str)> {
        match node.kind() {
            "identifier" => match self.types.names.meaning(self.text(node)) {
                Meaning::Import(module, name) => Some((module, name)),
                _ => None,
            },
            "attribute" => {
                let object = node.child_by_field_name("object")?;
                let module = self.types.module(object, self.source)?;
                Some((module, field_text(node, "attribute", self.source)?))
            }
            _ => None,
        }
    }

    fn subscript(&self, node: Node, flow: &Flow) -> Value {
        let Some(of) = node.child_by_field_name("value") else {
            return Value::Unknown;
        };
        let of = match self.value(of, flow) {
            Value::Unknown => return Value::Unknown,
            of => of,
        };
        let Some(at) = node.child_by_field_name("subscript") else {
            return Value::Unknown;
        };
        if at.kind() == "slice" {
            return of;
        }
        let part = self.text(at).parse().ok();
        let part = part.map(|at| Value::Part(Box::new(of.clone()), at));
        let indexed = Value::Index(Box::new(of), vec![Given::Spread]);
        match part {
            Some(part) => Value::Either(Box::new(part), Box::new(indexed)),
            None => indexed,
        }
    }

    /// What `with` hands the name behind `as`.
    pub(crate) fn entered(&self, node: Node, flow: &Flow) -> Value {
        match self.value(node, flow) {
            Value::Unknown => Value::Unknown,
            of => {
                let enter = |name: &str| {
                    let enter = Value::Member(Box::new(of.clone()), name.to_string());
                    Box::new(Value::Call(Box::new(enter), vec![Given::Spread]))
                };
                Value::Either(enter("__enter__"), enter("__aenter__"))
            }
        }
    }

    /// What each name a loop sets gets from going through `over`.
    pub(crate) fn gone_through(&self, over: Node, flow: &Flow) -> Parts {
        if over.kind() == "call" {
            let callee = over.child_by_field_name("function");
            let callee = callee.filter(|c| c.kind() == "identifier");
            let name = callee.map_or("", |c| self.text(c));
            let each = |all: &[Node<'_>]| -> Vec<Parts> {
                all.iter().map(|a| self.gone_through(*a, flow)).collect()
            };
            let arguments = arguments(over);
            let is_free =
                !flow.hides(name) && matches!(self.types.names.meaning(name), Meaning::Builtin);
            match name {
                "enumerate" if is_free && !arguments.is_empty() => {
                    let mut parts = vec![Parts::Whole(known("int"))];
                    parts.extend(each(&arguments[..1]));
                    return Parts::Each(parts);
                }
                "zip" if is_free => return Parts::Each(each(&arguments)),
                _ => {}
            }
        }
        Parts::Whole(element(self.value(over, flow)))
    }

    /// The value of `right` for an assignment to several names.
    pub(crate) fn taken_apart(&self, right: Node, flow: &Flow) -> Parts {
        let items = named_children(right);
        let is_plain = items.iter().all(|i| i.kind() != "list_splat");
        match right.kind() {
            "expression_list" | "tuple" | "list" | "pattern_list" if is_plain => {
                let items = items.into_iter();
                Parts::Each(items.map(|i| self.taken_apart(i, flow)).collect())
            }
            "assignment" => match right.child_by_field_name("right") {
                Some(right) => self.taken_apart(right, flow),
                None => Parts::Whole(Value::Unknown),
            },
            _ => Parts::Whole(self.value(right, flow)),
        }
    }

    /// Hands every name of the pattern `target` what it gets to `set`.
    pub(crate) fn unpack<'t>(
        &self,
        target: Node<'t>,
        parts: Parts,
        set: &mut dyn FnMut(Node<'t>, Value),
    ) {
        match target.kind() {
            "pattern_list" | "tuple_pattern" | "list_pattern" | "tuple" | "expression_list" => {
                let targets = named_children(target);
                let has_rest = targets.iter().any(|t| t.kind() == "list_splat_pattern");
                match parts {
                    Parts::Each(each) if each.len() == targets.len() && !has_rest => {
                        for (target, parts) in targets.into_iter().zip(each) {
                            self.unpack(target, parts, set);
                        }
                    }
                    Parts::Whole(of) if of != Value::Unknown => {
                        for (at, target) in targets.into_iter().enumerate() {
                            let one = element(of.clone());
                            let part = Value::Part(Box::new(of.clone()), at);
                            let part = match has_rest {
                                true => one,
                                false => Value::Either(Box::new(part), Box::new(one)),
                            };
                            self.unpack(target, Parts::Whole(part), set);
                        }
                    }
                    _ => {
                        for target in targets {
                            self.unpack(target, Parts::Whole(Value::Unknown), set);
                        }
                    }
                }
            }
            "list_splat_pattern" => {
                if let (Some(inner), Parts::Whole(one)) = (target.named_child(0), parts) {
                    set(inner, list(one));
                }
            }
            _ => set(
                target,
                match parts {
                    Parts::Whole(value) => value,
                    Parts::Each(_) => known("tuple"),
                },
            ),
        }
    }

    /// Sets the names of the loops inside a comprehension.
    pub(crate) fn enter_comprehension(&self, node: Node, flow: &mut Flow) {
        for clause in named_children(node) {
            match clause.kind() {
                "for_in_clause" => {
                    let left = clause.child_by_field_name("left");
                    let right = clause.child_by_field_name("right");
                    let (Some(left), Some(right)) = (left, right) else {
                        continue;
                    };
                    let parts = self.gone_through(right, flow);
                    self.unpack(left, parts, &mut |target, value| {
                        if target.kind() == "identifier" {
                            flow.declare(self.text(target), Some(value), true);
                        }
                    });
                }
                "if_clause" => {
                    if let Some(condition) = clause.named_child(0) {
                        self.narrow(condition, true, flow);
                    }
                }
                _ => {}
            }
        }
    }

    /// Takes in what is known once `condition` was true, or false.
    pub(crate) fn narrow(&self, condition: Node, is_true: bool, flow: &mut Flow) {
        match condition.kind() {
            "parenthesized_expression" => {
                if let Some(inner) = condition.named_child(0) {
                    self.narrow(inner, is_true, flow);
                }
            }
            "not_operator" => {
                if let Some(inner) = condition.child_by_field_name("argument") {
                    self.narrow(inner, !is_true, flow);
                }
            }
            // Both parts of a true `and`, or of a false `or`. Which part made a false `and`
            // can't be told.
            "boolean_operator" if is_and(condition) == is_true => {
                for side in ["left", "right"] {
                    if let Some(side) = condition.child_by_field_name(side) {
                        self.narrow(side, is_true, flow);
                    }
                }
            }
            "named_expression" => {
                let name = field_text(condition, "name", self.source);
                if let Some(name) = name {
                    let value = self.field(condition, "value", flow);
                    flow.set(name, value, true);
                }
            }
            "comparison_operator" => {
                for part in named_children(condition) {
                    if named_of(part).is_some() {
                        self.narrow(part, true, flow);
                    }
                }
            }
            "call" => self.narrow_to_type(condition, is_true, flow),
            _ => {}
        }
    }

    /// The class that an expression names.
    pub(crate) fn class(&self, node: Node, flow: &Flow) -> Written {
        let is_hidden = head(node).is_some_and(|h| flow.hides(self.text(h)));
        match is_hidden.then(|| self.value(node, flow)) {
            None => self.types.written(node, self.source),
            Some(Value::Type(written)) => written,
            Some(_) => Written::Unknown,
        }
    }

    /// `isinstance(order, Order)`
    fn narrow_to_type(&self, call: Node, is_true: bool, flow: &mut Flow) {
        let is_check = field_text(call, "function", self.source) == Some("isinstance");
        let [of, class] = arguments(call)[..] else {
            return;
        };
        if !is_check {
            return;
        }
        let of = named_of(of).unwrap_or(of);
        let Some(path) = path(of, self.source) else {
            return;
        };
        let class = match class.kind() {
            "tuple" => {
                let all = named_children(class).into_iter();
                Written::OneOf(all.map(|c| self.class(c, flow)).collect())
            }
            _ => self.class(class, flow),
        };
        if is_true {
            if class != Written::Unknown {
                flow.see(&path, Value::Of(class));
            }
            return;
        }
        let excluded = match class {
            Written::OneOf(all) => all,
            one => vec![one],
        };
        if let Some(Value::Of(Written::OneOf(all))) = flow.get(&path) {
            let left = all.iter().filter(|w| !excluded.contains(w));
            let mut left: Vec<Written> = left.cloned().collect();
            match left.len() {
                0 => {}
                1 => flow.see(&path, Value::Of(left.remove(0))),
                _ => flow.see(&path, Value::Of(Written::OneOf(left))),
            }
        }
    }

    /// What the `lambda` among the arguments of `call` is given.
    pub(crate) fn handed(&self, call: Node, lambda: Node, flow: &Flow) -> Value {
        let Some(callee) = call.child_by_field_name("function") else {
            return Value::Unknown;
        };
        let arguments = arguments(call);
        let through = |node: Node| element(self.value(node, flow));
        match callee.kind() {
            "identifier" => match (self.text(callee), &arguments[..]) {
                ("sorted" | "min" | "max", [of, ..]) if *of != lambda => through(*of),
                ("map" | "filter", [first, of]) if *first == lambda => through(*of),
                _ => Value::Unknown,
            },
            "attribute" if field_text(callee, "attribute", self.source) == Some("sort") => {
                let of = callee.child_by_field_name("object");
                of.map_or(Value::Unknown, through)
            }
            _ => Value::Unknown,
        }
    }
}

/// Whether nothing that a module of Python's own library gives is ever the project's.
fn is_plain(module: &str) -> bool {
    let first = module.split("::").next().unwrap_or(module);
    matches!(
        first,
        "base64"
            | "binascii"
            | "bz2"
            | "calendar"
            | "codecs"
            | "csv"
            | "datetime"
            | "email"
            | "errno"
            | "getpass"
            | "glob"
            | "gzip"
            | "hashlib"
            | "hmac"
            | "html"
            | "io"
            | "ipaddress"
            | "json"
            | "locale"
            | "logging"
            | "lzma"
            | "math"
            | "mimetypes"
            | "os"
            | "pathlib"
            | "platform"
            | "random"
            | "re"
            | "secrets"
            | "shlex"
            | "shutil"
            | "signal"
            | "socket"
            | "sqlite3"
            | "ssl"
            | "stat"
            | "statistics"
            | "string"
            | "struct"
            | "subprocess"
            | "sysconfig"
            | "tempfile"
            | "textwrap"
            | "time"
            | "tomllib"
            | "traceback"
            | "unicodedata"
            | "urllib"
            | "uuid"
            | "zipfile"
            | "zlib"
    )
}

/// The name in `(name := value)`.
fn named_of(node: Node) -> Option<Node> {
    match node.kind() {
        "parenthesized_expression" => named_of(node.named_child(0)?),
        "named_expression" => node.child_by_field_name("name"),
        _ => None,
    }
}

/// The arguments of a call that aren't named.
pub(crate) fn arguments(call: Node) -> Vec<Node> {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    if arguments.kind() == "generator_expression" {
        return vec![arguments];
    }
    let mut all = named_children(arguments);
    all.retain(|a| !matches!(a.kind(), "keyword_argument" | "comment"));
    all
}

/// `self.client` as it is written, if it is nothing but names.
pub(crate) fn path(node: Node, source: &[u8]) -> Option<String> {
    head(node)?;
    let text = node.utf8_text(source).ok()?;
    Some(text.split_whitespace().collect())
}

/// The first name of `a.b.c`.
pub(crate) fn head(node: Node) -> Option<Node> {
    match node.kind() {
        "identifier" => Some(node),
        "attribute" => head(node.child_by_field_name("object")?),
        _ => None,
    }
}

pub(crate) fn is_and(node: Node) -> bool {
    let operator = node.child_by_field_name("operator");
    operator.is_some_and(|o| o.kind() == "and")
}

pub(crate) fn element(of: Value) -> Value {
    match of {
        Value::Unknown => Value::Unknown,
        Value::List(one) => *one,
        of => Value::Element(Box::new(of)),
    }
}

pub(crate) fn list(of: Value) -> Value {
    Value::List(Box::new(of))
}

/// Something of one of Python's own types.
pub(crate) fn known(name: &str) -> Value {
    Value::Of(named(name, Vec::new()))
}
