//! Everything a file uses, found by going through it in the order it runs, with what the
//! variables hold on the way (see `flow`).

use std::collections::{BTreeMap, HashSet};

use impact_core::followed::Follow;
use impact_core::receivers::{Fact, Says, Value, Written};
use impact_core::visible::Given;
use impact_core::{EdgeKind, RefDecl, RefTarget, MODULE_SCOPE};
use tree_sitter::Node;

use crate::fixtures;
use crate::flow::{none, one_of, Flow};
use crate::imports::Names;
use crate::types::{named, Types};
use crate::values::{arguments, element, is_and, known, list, path, Parts, Reader};
use crate::{
    accessor, bound_names, decorator_names, dotted_type, field_text, is_pytest_name, join_path,
    module_level_binding, named_children, python_string_text, starts_uppercase, Accessor,
};

/// The place of the fields that a class of data takes by name when it is made.
const FIELDS: &str = "<fields>";

/// Methods of Python's built-in types and files.
const BUILTIN_METHODS: &[&str] = &[
    "add",
    "append",
    "capitalize",
    "clear",
    "close",
    "copy",
    "count",
    "decode",
    "difference",
    "discard",
    "encode",
    "endswith",
    "extend",
    "find",
    "format",
    "get",
    "group",
    "groups",
    "index",
    "insert",
    "intersection",
    "isdigit",
    "items",
    "join",
    "keys",
    "lower",
    "lstrip",
    "match",
    "partition",
    "pop",
    "popitem",
    "read",
    "readline",
    "readlines",
    "remove",
    "replace",
    "reverse",
    "rfind",
    "rpartition",
    "rsplit",
    "rstrip",
    "search",
    "seek",
    "setdefault",
    "sort",
    "split",
    "splitlines",
    "startswith",
    "strip",
    "sub",
    "title",
    "union",
    "update",
    "upper",
    "values",
    "write",
];

/// Where in the file a reference stands.
#[derive(Clone, Copy)]
struct Place<'p> {
    /// The qualified path a definition here is indexed under.
    prefix: &'p str,
    /// The enclosing class, by its path within the file (`Outer::Inner`).
    class: Option<&'p str>,
    /// The enclosing symbol the reference belongs to, if any but the module itself.
    function: Option<&'p str>,
    /// The indexed classes around, the nearest first (see `Follow::types`).
    types: &'p [String],
}

/// Whose names an assignment sets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Module,
    Class,
    Function,
}

/// What a name is set to all over the place it belongs to.
#[derive(Default)]
struct Settings(BTreeMap<String, Vec<(Value, bool)>>);

impl Settings {
    fn add(&mut self, name: &str, value: Value, is_declared: bool) {
        let all = self.0.entry(name.to_string()).or_default();
        if !all.contains(&(value.clone(), is_declared)) {
            all.push((value, is_declared));
        }
    }

    /// What each of them holds. What an annotation says counts more than what is set.
    fn held(self) -> impl Iterator<Item = (String, Value)> {
        self.0.into_iter().map(|(name, all)| {
            let is_declared = all.iter().any(|(_, is_declared)| *is_declared);
            let values = all.into_iter().filter(|(_, own)| *own == is_declared);
            let value = one_of(values.map(|(value, _)| value).collect());
            (name, some(value))
        })
    }
}

/// A class while it is read.
struct Class {
    attributes: Settings,
    /// Whether it is a symbol. One made inside a function isn't.
    is_symbol: bool,
    is_enum: bool,
    /// What an instance is, for one that is no symbol: something of its bases.
    stands_for: Written,
    methods: HashSet<String>,
}

/// A function while it is read.
#[derive(Default)]
struct Function {
    returns: Vec<Value>,
    yields: Vec<Value>,
    /// Those it says are the module's.
    globals: HashSet<String>,
    /// What it calls the instance it is a method of, and which of the classes around that is.
    own: Option<(String, usize)>,
}

struct Walker<'a> {
    reader: Reader<'a>,
    out: Vec<RefDecl>,
    flow: Flow,
    level: Level,
    /// What a method sees of the variables around its class.
    around_class: Flow,
    /// Whether nothing runs behind this point.
    is_dead: bool,
    /// For each loop around, what is known where `break` and `continue` leave it.
    exits: Vec<Vec<Flow>>,
    /// Whether a loop is only gone through for what it leaves in the variables.
    is_rehearsing: bool,
    classes: Vec<Class>,
    functions: Vec<Function>,
    globals: Settings,
    /// The modules whose fixtures the tests of the file see. `None` if it has no tests.
    fixtures: Option<fixtures::Seen>,
}

pub(crate) fn collect(root: Node, source: &[u8], file: &str, names: &Names) -> Vec<RefDecl> {
    let reader = Reader {
        source,
        types: Types::new(root, source, names),
    };
    let mut walker = Walker {
        reader,
        out: Vec::new(),
        flow: Flow::default(),
        level: Level::Module,
        around_class: Flow::default(),
        is_dead: false,
        exits: Vec::new(),
        is_rehearsing: false,
        classes: Vec::new(),
        functions: Vec::new(),
        globals: Settings::default(),
        fixtures: fixtures::Seen::by(file, root, source, names.scope.module()),
    };
    let place = Place {
        prefix: names.scope.module(),
        class: None,
        function: None,
        types: &[],
    };
    walker.visit_inside(root, &place);
    let globals = std::mem::take(&mut walker.globals);
    for (name, value) in globals.held() {
        walker.fact(&name, &[], Says::Holds(value));
    }
    for (name, module, original) in names.passed_on() {
        let held = Value::In(module.to_string(), original.to_string());
        walker.fact(name, &[], Says::Holds(held));
    }
    walker.out
}

impl<'a> Walker<'a> {
    fn text(&self, node: Node) -> &'a str {
        self.reader.text(node)
    }

    fn value(&self, node: Node) -> Value {
        self.reader.value(node, &self.flow)
    }

    fn names(&self) -> &'a Names {
        self.reader.types.names
    }

    fn record(&mut self, place: &Place, to_name: String, to_target: RefTarget, kind: EdgeKind) {
        if self.is_rehearsing {
            return;
        }
        self.out.push(RefDecl {
            // Read from the module, not `prefix`, which a class body extends.
            from_qualified_path: match (place.function, place.types.first()) {
                (Some(function), _) => function.to_string(),
                (None, Some(class)) => class.trim_start_matches("::").to_string(),
                (None, None) => join_path(self.reader.module(), MODULE_SCOPE),
            },
            to_name,
            kind,
            to_target,
        });
    }

    fn fact(&mut self, name: &str, types: &[String], says: Says) {
        if self.is_rehearsing {
            return;
        }
        let module = self.reader.module().to_string();
        self.out.push(RefDecl {
            from_qualified_path: join_path(&module, MODULE_SCOPE),
            to_name: name.to_string(),
            kind: EdgeKind::HasType,
            to_target: RefTarget::Fact(Box::new(Fact {
                module,
                types: types.to_vec(),
                says,
            })),
        });
    }

    /// A use of `member` of what `of` is, and what is said about it without knowing that.
    fn follow(
        &mut self,
        place: &Place,
        of: Value,
        member: &str,
        otherwise: Option<(String, RefTarget)>,
        kind: EdgeKind,
    ) {
        let (to_name, otherwise) = match otherwise {
            Some((name, target)) => (name, Some(target)),
            None => (member.to_string(), None),
        };
        let to_target = match (some(of), otherwise) {
            (Value::Unknown, None) => return,
            (Value::Unknown, Some(target)) => target,
            (of, otherwise) => RefTarget::Follow(Box::new(Follow {
                module: self.reader.module().to_string(),
                types: place.types.to_vec(),
                of,
                member: member.to_string(),
                is_called: kind == EdgeKind::Calls,
                otherwise: otherwise.map(Box::new),
            })),
        };
        self.record(place, to_name, to_target, kind);
    }

    fn visit_inside(&mut self, node: Node, place: &Place) {
        for child in named_children(node) {
            self.visit(child, place);
        }
    }

    fn visit_field(&mut self, node: Node, field: &str, place: &Place) {
        if let Some(inner) = node.child_by_field_name(field) {
            self.visit(inner, place);
        }
    }

    fn visit(&mut self, node: Node, place: &Place) {
        match node.kind() {
            // Read before all this (see `imports`).
            "import_statement" | "import_from_statement" | "future_import_statement" => {}
            "comment" => {}
            "decorated_definition" => self.decorated(node, place),
            "function_definition" => self.function(node, place),
            "class_definition" => self.class(node, place),
            // At module level a binding's initializer is the only named thing its calls can
            // belong to. Inside a function the enclosing function is the better answer.
            "expression_statement" if place.function.is_none() => {
                let owner = module_level_binding(node, self.reader.source)
                    .map(|(name, _)| join_path(place.prefix, name));
                let inner = Place {
                    function: owner.as_deref(),
                    ..*place
                };
                self.visit_inside(node, &inner);
            }
            "assignment" => self.assignment(node, place),
            "augmented_assignment" => {
                let is_all = field_text(node, "left", self.reader.source) == Some("__all__");
                match node.child_by_field_name("right").filter(|_| is_all) {
                    Some(right) => self.given_out_by_module(right, place),
                    None => self.visit_inside(node, place),
                }
            }
            "named_expression" => {
                self.visit_field(node, "value", place);
                let name = node.child_by_field_name("name");
                if let Some(name) = name {
                    let value = self.value(node);
                    self.bind(name, value, false);
                }
            }
            "type_alias_statement" => self.type_alias(node, place),
            "global_statement" => {
                for name in named_children(node) {
                    self.flow.forget(self.text(name));
                }
            }
            "delete_statement" => {
                self.visit_inside(node, place);
                for name in named_children(node) {
                    if let Some(path) = path(name, self.reader.source).filter(|p| p.contains('.')) {
                        self.flow.forget(&path);
                    }
                }
            }
            "if_statement" => self.branches(node, place),
            "while_statement" => {
                let condition = node.child_by_field_name("condition");
                self.repeated(node, place, &|walker, place| {
                    if let Some(condition) = condition {
                        walker.visit(condition, place);
                        walker.reader.narrow(condition, true, &mut walker.flow);
                    }
                });
            }
            "for_statement" => {
                let left = node.child_by_field_name("left");
                let right = node.child_by_field_name("right");
                self.visit_field(node, "right", place);
                self.repeated(node, place, &|walker, place| {
                    if let (Some(left), Some(right)) = (left, right) {
                        let parts = walker.reader.gone_through(right, &walker.flow);
                        walker.visit(left, place);
                        walker.bind_parts(left, parts);
                    }
                });
            }
            "break_statement" | "continue_statement" => {
                let flow = self.flow.clone();
                if let Some(exits) = self.exits.last_mut() {
                    exits.push(flow);
                }
                self.is_dead = true;
            }
            "return_statement" => {
                self.visit_inside(node, place);
                let value = node.named_child(0).map(|v| self.value(v));
                let value = value.unwrap_or_else(none);
                if let Some(function) = self.functions.last_mut().filter(|_| !self.is_rehearsing) {
                    function.returns.push(value);
                }
                self.is_dead = true;
            }
            "yield" => {
                self.visit_inside(node, place);
                let is_from = node.child(1).is_some_and(|c| c.kind() == "from");
                let value = node.named_child(0).map(|v| self.value(v));
                let value = match value.unwrap_or_else(none) {
                    of if is_from => element(of),
                    value => value,
                };
                if let Some(function) = self.functions.last_mut().filter(|_| !self.is_rehearsing) {
                    function.yields.push(value);
                }
            }
            "raise_statement" => {
                self.visit_inside(node, place);
                self.is_dead = true;
            }
            "assert_statement" => {
                self.visit_inside(node, place);
                if let Some(condition) = node.named_child(0) {
                    self.reader.narrow(condition, true, &mut self.flow);
                }
            }
            "try_statement" => self.attempt(node, place),
            "with_item" => {
                let Some(value) = node.child_by_field_name("value") else {
                    return;
                };
                let (Some(manager), Some(target)) = (
                    value
                        .named_child(0)
                        .filter(|_| value.kind() == "as_pattern"),
                    value.child_by_field_name("alias"),
                ) else {
                    return self.visit(value, place);
                };
                self.visit(manager, place);
                let entered = self.reader.entered(manager, &self.flow);
                let target = target.named_child(0).unwrap_or(target);
                self.visit(target, place);
                self.bind_parts(target, Parts::Whole(entered));
            }
            "match_statement" => self.matched(node, place),
            "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression" => self.comprehension(node, place),
            "lambda" => self.lambda(node, Value::Unknown, place),
            "conditional_expression" => {
                let [then, condition, otherwise] = named_children(node)[..] else {
                    return self.visit_inside(node, place);
                };
                self.visit(condition, place);
                let before = self.flow.clone();
                self.reader.narrow(condition, true, &mut self.flow);
                self.visit(then, place);
                self.flow = before.clone();
                self.reader.narrow(condition, false, &mut self.flow);
                self.visit(otherwise, place);
                self.flow = before;
            }
            "boolean_operator" => {
                self.visit_field(node, "left", place);
                let before = self.flow.clone();
                if let Some(left) = node.child_by_field_name("left") {
                    self.reader.narrow(left, is_and(node), &mut self.flow);
                }
                self.visit_field(node, "right", place);
                self.flow = before;
            }
            "call" => self.call(node, place),
            "attribute" => {
                if let (Some(object), Some(name)) = (
                    node.child_by_field_name("object"),
                    field_text(node, "attribute", self.reader.source),
                ) {
                    self.member(object, name, EdgeKind::References, place);
                    self.visit(object, place);
                }
            }
            // The name of a keyword argument is the callee's, not this file's.
            "keyword_argument" => self.visit_field(node, "value", place),
            // A name used as a value: a callback, a type in an annotation, a class caught by
            // an `except`. Only one this file imports or defines, and no local hides, counts.
            "identifier" => {
                let name = self.text(node);
                if let (Level::Class, Some(class)) = (self.level, place.class) {
                    // `to_python = to_json`
                    let own = self.classes.last().filter(|c| c.is_symbol);
                    if own.is_some_and(|own| own.methods.contains(name))
                        && !is_binding_position(node)
                    {
                        let target = self.names().scope.own();
                        let kind = EdgeKind::References;
                        return self.record(place, format!("{class}::{name}"), target, kind);
                    }
                }
                if !is_binding_position(node)
                    && self.names().scope.knows(name)
                    && !self.flow.hides(name)
                {
                    let (to_name, to_target) = self.bare(name);
                    self.record(place, to_name, to_target, EdgeKind::References);
                }
            }
            _ => self.visit_inside(node, place),
        }
    }

    /// The name and target of a bare name: what this file imports it as or defines it as.
    fn bare(&self, name: &str) -> (String, RefTarget) {
        let scope = &self.names().scope;
        let original = scope.original_name(name);
        match scope.bare(name) {
            RefTarget::Module(module) => (format!("::{original}"), RefTarget::Module(module)),
            target => (original.to_string(), target),
        }
    }

    /// A use of `object.name`.
    fn member(&mut self, object: Node, name: &str, kind: EdgeKind, place: &Place) {
        if self.is_rehearsing || self.is_of_local_class(object, name) {
            return;
        }
        if let Some(module) = self.reader.module_of(object, &self.flow) {
            let target = RefTarget::Module(module);
            return self.record(place, format!("::{name}"), target, kind);
        }
        let otherwise = self.without_type(object, name, kind == EdgeKind::Calls, place);
        self.follow(place, self.value(object), name, Some(otherwise), kind);
    }

    /// Whether this is a method that a class made inside a function has itself.
    fn is_of_local_class(&self, object: Node, name: &str) -> bool {
        let object = self.text(object);
        let own = self.functions.iter().rev().find_map(|f| f.own.as_ref());
        own.filter(|(own, _)| own == object)
            .and_then(|(_, class)| self.classes.get(*class))
            .is_some_and(|class| !class.is_symbol && class.methods.contains(name))
    }

    /// The name and target of `object.name` as far as they can be told without following the
    /// type of `object`.
    fn without_type(
        &self,
        object: Node,
        name: &str,
        is_call: bool,
        place: &Place,
    ) -> (String, RefTarget) {
        let scope = &self.names().scope;
        if object.kind() == "identifier" {
            let receiver = self.text(object);
            if let (true, Some(class)) = (matches!(receiver, "self" | "cls"), place.class) {
                return (format!("{class}::{name}"), scope.own());
            }
            if !self.flow.hides(receiver) {
                // `Order.create()`: the receiver, whatever it is, comes from that module, and
                // `name` is a member of it.
                if let RefTarget::Module(module) = scope.qualified(receiver) {
                    let original = scope.original_name(receiver);
                    return (format!("{original}::{name}"), RefTarget::Module(module));
                }
            }
        } else if let Some(module) = self.inside_module(object) {
            return (format!("::{name}"), RefTarget::Module(module));
        }
        let target = match is_call {
            false => RefTarget::Member,
            true if BUILTIN_METHODS.contains(&name) => RefTarget::Builtin,
            true => RefTarget::Opaque,
        };
        (name.to_string(), target)
    }

    /// `package.module`, where `package` is an imported module.
    fn inside_module(&self, node: Node) -> Option<String> {
        let object = node.child_by_field_name("object")?;
        let outer = self.reader.module_of(object, &self.flow);
        let outer = outer.or_else(|| self.inside_module(object))?;
        let name = field_text(node, "attribute", self.reader.source)?;
        Some(format!("{outer}::{name}"))
    }

    fn call(&mut self, node: Node, place: &Place) {
        let source = self.reader.source;
        if let Some(callee) = node.child_by_field_name("function") {
            let mut last = None;
            match callee.kind() {
                "identifier" => {
                    let name = self.text(callee);
                    last = Some(name);
                    if !self.flow.hides(name) {
                        let (to_name, to_target) = self.bare(name);
                        self.record(place, to_name, to_target, EdgeKind::Calls);
                    }
                }
                "attribute" => {
                    if let (Some(object), Some(name)) = (
                        callee.child_by_field_name("object"),
                        field_text(callee, "attribute", source),
                    ) {
                        last = Some(name);
                        self.member(object, name, EdgeKind::Calls, place);
                        self.visit(object, place);
                    }
                }
                // A curried call (`register(name)(handler)`) calls whatever the inner call
                // returns, which has no name; the inner call has.
                _ => self.visit(callee, place),
            }
            let makes =
                last.is_some_and(|l| starts_uppercase(l) || matches!(l, "cls" | "__class__"));
            if makes && !self.is_rehearsing {
                self.construction(callee, node, place);
            }
        }
        let Some(arguments) = node.child_by_field_name("arguments") else {
            return;
        };
        if arguments.kind() == "generator_expression" {
            return self.visit(arguments, place);
        }
        for argument in named_children(arguments) {
            let value = argument.child_by_field_name("value");
            let inner = value.filter(|_| argument.kind() == "keyword_argument");
            let inner = inner.unwrap_or(argument);
            match inner.kind() {
                "lambda" => {
                    let given = self.reader.handed(node, inner, &self.flow);
                    self.lambda(inner, given, place);
                }
                _ => self.visit(argument, place),
            }
        }
    }

    /// What making something of a class uses: its `__init__`, or the fields that are named.
    fn construction(&mut self, callee: Node, call: Node, place: &Place) {
        let class = self.value(callee);
        let name = self.text(callee);
        let is_free = callee.kind() == "identifier" && !self.flow.hides(name);
        let otherwise = Some(self.bare(name))
            .filter(|(_, target)| is_free && matches!(target, RefTarget::Module(_)))
            .map(|(name, target)| {
                let name = name.trim_start_matches("::");
                (format!("{name}::__init__"), target)
            });
        self.follow(place, class.clone(), "__init__", otherwise, EdgeKind::Calls);
        if some(class.clone()) == Value::Unknown {
            return;
        }
        let of = Value::Member(Box::new(class), FIELDS.to_string());
        let arguments = call.child_by_field_name("arguments").map(named_children);
        for argument in arguments.into_iter().flatten() {
            if argument.kind() != "keyword_argument" {
                continue;
            }
            if let Some(name) = field_text(argument, "name", self.reader.source) {
                self.follow(place, of.clone(), name, None, EdgeKind::References);
            }
        }
    }

    fn assignment(&mut self, node: Node, place: &Place) {
        let right = node.child_by_field_name("right");
        let Some(left) = node.child_by_field_name("left") else {
            return;
        };
        if let Some(right) = right {
            self.visit(right, place);
        }
        self.visit_field(node, "type", place);
        self.visit(left, place);
        if self.level == Level::Module && left.kind() == "identifier" && self.renames(node, left) {
            return;
        }
        if let Some(given_out) = right.filter(|_| self.text(left) == "__all__") {
            self.given_out_by_module(given_out, place);
        }
        let types = &self.reader.types;
        let source = self.reader.source;
        let declared = match node.child_by_field_name("type") {
            Some(annotation) => Some(types.annotated(annotation, source)),
            None => types.commented(node, source),
        };
        let declared = declared.map(some);
        if let Some(declared) = declared.filter(|d| *d != Value::Unknown) {
            return self.bind(left, declared, true);
        }
        let parts = match (left.kind(), right) {
            (_, None) => Parts::Whole(Value::Unknown),
            ("pattern_list" | "tuple_pattern" | "list_pattern", Some(right)) => {
                self.reader.taken_apart(right, &self.flow)
            }
            (_, Some(right)) => Parts::Whole(self.value(right)),
        };
        self.bind_parts(left, parts);
    }

    /// The names in `__all__ = ["Cart", "User"]`.
    fn given_out_by_module(&mut self, names: Node, place: &Place) {
        if self.level != Level::Module {
            return;
        }
        for name in named_children(names) {
            match python_string_text(name, self.reader.source) {
                Some(name) if self.names().scope.knows(&name) => {
                    let (to_name, to_target) = self.bare(&name);
                    self.record(place, to_name, to_target, EdgeKind::References);
                }
                // `from ._api import *` has it, which mostly is a module of the package itself.
                Some(name) if self.names().has_wildcard => {
                    let target = self.names().scope.own();
                    self.record(place, format!("::{name}"), target, EdgeKind::References);
                }
                Some(_) => {}
                // `[...] + [...]`
                None => self.given_out_by_module(name, place),
            }
        }
    }

    /// Whether an assignment of the module makes another name for a type, which is noted.
    fn renames(&mut self, assignment: Node, left: Node) -> bool {
        let source = self.reader.source;
        let types = &self.reader.types;
        let Some(right) = assignment.child_by_field_name("right") else {
            return false;
        };
        let annotation = assignment.child_by_field_name("type");
        let is_said = annotation
            .and_then(|a| types.typing_name(a, source))
            .is_some_and(|name| name == "TypeAlias");
        let means = match right.kind() {
            _ if is_said => types.written(right, source),
            _ if annotation.is_some() => return false,
            "call" if types.is_variable(right, source) => Written::Unknown,
            "call" => {
                let callee = right.child_by_field_name("function");
                let made = callee.and_then(|c| types.typing_name(c, source));
                match (made.as_deref(), arguments(right).get(1)) {
                    (Some("NewType"), Some(of)) => types.written(*of, source),
                    _ => return false,
                }
            }
            "subscript" => {
                let of = right.child_by_field_name("value");
                let class = of.map(|of| match types.typing_name(of, source) {
                    Some(name) => named(&name, Vec::new()),
                    None => match starts_uppercase(self.reader.text(of)) {
                        true => types.written(of, source),
                        false => Written::Unknown,
                    },
                });
                if class.is_none_or(|class| class == Written::Unknown) || is_constant(right, source)
                {
                    return false;
                }
                types.written(right, source)
            }
            "binary_operator" if field_text(right, "operator", source) == Some("|") => {
                match types.written(right, source) {
                    Written::OneOf(all) if !all.contains(&Written::Unknown) => Written::OneOf(all),
                    _ => return false,
                }
            }
            _ => return false,
        };
        self.fact(self.text(left), &[], Says::Means(means));
        true
    }

    fn type_alias(&mut self, node: Node, place: &Place) {
        self.visit_field(node, "right", place);
        let (Some(left), Some(right)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        ) else {
            return;
        };
        if self.level == Level::Module {
            let name = self.text(left).split('[').next().unwrap_or_default();
            let means = self.reader.types.written(right, self.reader.source);
            self.fact(name, &[], Says::Means(means));
        }
    }

    fn bind_parts(&mut self, target: Node, parts: Parts) {
        let mut all = Vec::new();
        self.reader
            .unpack(target, parts, &mut |name, value| all.push((name, value)));
        for (name, value) in all {
            self.bind(name, value, false);
        }
    }

    /// Takes in that `target` is set to `value`, or has an annotation saying so.
    fn bind(&mut self, target: Node, value: Value, is_declared: bool) {
        let name = self.text(target);
        match target.kind() {
            "identifier" => {
                let is_global = match self.functions.last() {
                    Some(function) => function.globals.contains(name),
                    None => self.level == Level::Module,
                };
                if !self.is_rehearsing {
                    if is_global {
                        self.globals.add(name, value.clone(), is_declared);
                    } else if self.level == Level::Class {
                        if let Some(class) = self.classes.last_mut() {
                            let value = match class.is_enum && !is_declared {
                                true => Value::Of(named("Self", Vec::new())),
                                false => value.clone(),
                            };
                            class.attributes.add(name, value, is_declared);
                        }
                    }
                }
                match is_declared {
                    true => self.flow.declare(name, Some(value), !is_global),
                    false => self.flow.set(name, value, !is_global),
                }
            }
            "attribute" => {
                let object = target.child_by_field_name("object");
                let attribute = field_text(target, "attribute", self.reader.source);
                let (Some(object), Some(attribute)) = (object, attribute) else {
                    return;
                };
                let object = self.text(object);
                let own = self.functions.iter().rev().find_map(|f| f.own.as_ref());
                let own = own
                    .filter(|(own, _)| own == object)
                    .map(|(_, class)| *class);
                let class = own.and_then(|class| self.classes.get_mut(class));
                if let Some(class) = class.filter(|_| !self.is_rehearsing) {
                    class.attributes.add(attribute, value.clone(), is_declared);
                }
                if let Some(path) = path(target, self.reader.source) {
                    self.flow.set(&path, value, false);
                }
            }
            _ => {}
        }
    }

    fn branches(&mut self, node: Node, place: &Place) {
        let mut ends = Vec::new();
        let condition = node.child_by_field_name("condition");
        let is_dead = self.is_dead;
        let mut otherwise = self.branch(condition, node, place, &mut ends);
        let mut cursor = node.walk();
        for alternative in node.children_by_field_name("alternative", &mut cursor) {
            self.flow = otherwise.clone();
            self.is_dead = is_dead;
            if alternative.kind() == "elif_clause" {
                let condition = alternative.child_by_field_name("condition");
                otherwise = self.branch(condition, alternative, place, &mut ends);
            } else {
                self.visit_field(alternative, "body", place);
                self.end(&mut ends);
                return self.go_on(ends);
            }
        }
        if !is_dead {
            ends.push(otherwise);
        }
        self.go_on(ends);
    }

    /// Goes through what runs under `condition`, and gives what is known if it isn't met.
    fn branch(
        &mut self,
        condition: Option<Node>,
        node: Node,
        place: &Place,
        ends: &mut Vec<Flow>,
    ) -> Flow {
        let mut otherwise = self.flow.clone();
        if let Some(condition) = condition {
            self.visit(condition, place);
            otherwise = self.flow.clone();
            self.reader.narrow(condition, false, &mut otherwise);
            self.reader.narrow(condition, true, &mut self.flow);
        }
        self.visit_field(node, "consequence", place);
        self.end(ends);
        otherwise
    }

    /// Notes what is known here, if the code goes on.
    fn end(&self, ends: &mut Vec<Flow>) {
        if !self.is_dead {
            ends.push(self.flow.clone());
        }
    }

    /// Goes on with what is known where all these ways through the code meet.
    fn go_on(&mut self, ends: Vec<Flow>) {
        match Flow::meet(ends) {
            Some(flow) => {
                self.flow = flow;
                self.is_dead = false;
            }
            None => self.is_dead = true,
        }
    }

    /// Goes through a loop, `start` being what happens at the start of each round. What one
    /// round leaves in the variables counts for the next.
    fn repeated(&mut self, node: Node, place: &Place, start: &dyn Fn(&mut Self, &Place)) {
        if !self.is_rehearsing {
            let before = self.flow.clone();
            self.is_rehearsing = true;
            let mut ends = self.round(node, place, start);
            self.is_rehearsing = false;
            ends.insert(0, before);
            self.go_on(ends);
        }
        let mut ends = vec![self.flow.clone()];
        ends.extend(self.round(node, place, start));
        self.go_on(ends);
        self.visit_field(node, "alternative", place);
    }

    fn round(&mut self, node: Node, place: &Place, start: &dyn Fn(&mut Self, &Place)) -> Vec<Flow> {
        self.exits.push(Vec::new());
        self.is_dead = false;
        start(self, place);
        self.visit_field(node, "body", place);
        let mut ends = self.exits.pop().unwrap_or_default();
        self.end(&mut ends);
        ends
    }

    fn attempt(&mut self, node: Node, place: &Place) {
        let before = self.flow.clone();
        self.visit_field(node, "body", place);
        // It can fail anywhere on the way.
        let failed = Flow::meet(vec![before, self.flow.clone()]).unwrap_or_default();
        let mut ends = Vec::new();
        let clauses = named_children(node);
        for clause in clauses.iter().filter(|c| c.kind() == "else_clause") {
            self.visit(*clause, place);
        }
        self.end(&mut ends);
        for clause in clauses.iter().filter(|c| c.kind() == "except_clause") {
            self.flow = failed.clone();
            self.is_dead = false;
            self.caught(*clause, place);
            self.end(&mut ends);
        }
        self.go_on(ends);
        let is_dead = self.is_dead;
        for clause in clauses.iter().filter(|c| c.kind() == "finally_clause") {
            if is_dead {
                self.flow = failed.clone();
            }
            self.visit(*clause, place);
        }
        self.is_dead |= is_dead;
    }

    /// `except (Failure, Refusal) as error:`
    fn caught(&mut self, clause: Node, place: &Place) {
        let (mut class, mut name) = (
            clause.child_by_field_name("value"),
            clause.child_by_field_name("alias"),
        );
        if let Some(both) = class.filter(|c| c.kind() == "as_pattern") {
            class = both.named_child(0);
            let alias = both.child_by_field_name("alias");
            name = alias.map(|a| a.named_child(0).unwrap_or(a));
        }
        if let Some(class) = class {
            self.visit(class, place);
            if let Some(name) = name {
                let class_of = |c: Node| self.reader.class(c, &self.flow);
                let caught = match class.kind() {
                    "tuple" => {
                        let all = named_children(class).into_iter();
                        Written::OneOf(all.map(class_of).collect())
                    }
                    _ => class_of(class),
                };
                let caught = some_written(caught);
                self.bind(name, caught, false);
            }
        }
        for block in named_children(clause) {
            if block.kind() == "block" {
                self.visit(block, place);
            }
        }
    }

    fn matched(&mut self, node: Node, place: &Place) {
        self.visit_field(node, "subject", place);
        let subject = node.child_by_field_name("subject");
        let subject = subject.and_then(|s| path(s, self.reader.source));
        let before = self.flow.clone();
        let is_dead = self.is_dead;
        let mut ends = vec![before.clone()];
        let cases = node.child_by_field_name("body").map(named_children);
        for case in cases.into_iter().flatten() {
            self.flow = before.clone();
            self.is_dead = is_dead;
            for part in named_children(case) {
                if part.kind() == "case_pattern" {
                    for name in captured(part) {
                        self.bind(name, Value::Unknown, false);
                    }
                    let class = part.named_child(0).filter(|p| p.kind() == "class_pattern");
                    if let (Some(class), Some(subject)) = (class, &subject) {
                        self.see_class(class, subject);
                    }
                }
                self.visit(part, place);
            }
            self.end(&mut ends);
        }
        self.go_on(ends);
    }

    /// `case Order():`
    fn see_class(&mut self, pattern: Node, subject: &str) {
        let Some(name) = pattern
            .named_child(0)
            .filter(|n| n.named_child_count() == 1)
        else {
            return;
        };
        let class = name.named_child(0);
        let class = class.map(|c| self.reader.types.written(c, self.reader.source));
        if let Some(class) = class.filter(|c| *c != Written::Unknown) {
            self.flow.see(subject, Value::Of(class));
        }
    }

    fn comprehension(&mut self, node: Node, place: &Place) {
        let before = self.flow.clone();
        // What is gone through first is still read outside.
        let clauses = named_children(node);
        let mut clauses: Vec<Node> = clauses
            .into_iter()
            .filter(|c| c.kind() != "comment")
            .collect();
        self.reader.enter_comprehension(node, &mut self.flow);
        let body = node.child_by_field_name("body");
        clauses.retain(|c| Some(*c) != body);
        for clause in clauses {
            self.visit(clause, place);
        }
        if let Some(body) = body {
            self.visit(body, place);
        }
        self.flow = before;
    }

    fn lambda(&mut self, node: Node, given: Value, place: &Place) {
        let before = self.flow.clone();
        let parameters = node.child_by_field_name("parameters");
        if let Some(parameters) = parameters {
            self.visit(parameters, place);
            let all = named_children(parameters);
            let is_one = all.len() == 1;
            for parameter in all {
                if let Some(name) = parameter_name(parameter) {
                    let value = is_one.then(|| given.clone());
                    self.flow.declare(self.text(name), value, true);
                }
            }
        }
        self.visit_field(node, "body", place);
        self.flow = before;
    }

    fn decorated(&mut self, node: Node, place: &Place) {
        // What a decorator uses, the definition under it depends on.
        let definition = node.child_by_field_name("definition");
        let owner = definition
            .and_then(|d| field_text(d, "name", self.reader.source))
            .map(|name| join_path(place.prefix, name));
        let decorated = Place {
            function: place.function.or(owner.as_deref()),
            ..*place
        };
        for part in named_children(node) {
            match part.kind() {
                "decorator" => self.visit(part, &decorated),
                _ => self.visit(part, place),
            }
        }
    }

    fn function(&mut self, node: Node, place: &Place) {
        let source = self.reader.source;
        let Some(name) = field_text(node, "name", source) else {
            return;
        };
        if self.is_rehearsing {
            self.flow.declare(name, None, true);
            return;
        }
        let qualified = join_path(place.prefix, name);
        let inner = Place {
            function: place.function.or(Some(&qualified)),
            ..*place
        };
        for field in ["parameters", "return_type"] {
            self.visit_field(node, field, &inner);
        }
        let decorators = decorator_names(node, source);
        let is_decorated = |by: &str| decorators.contains(&by);
        let is_method = self.level == Level::Class;
        let mut own = self.reader.types.declared(node, source);
        let parameters = node.child_by_field_name("parameters").map(named_children);
        let parameters = parameters.unwrap_or_default();
        let first = parameters.first().filter(|_| is_method);
        own.extend(first.and_then(|first| self.reader.types.own_type(*first, source)));
        self.reader.types.own.push(own);

        let body = node.child_by_field_name("body");
        let mut assigned = Assigned::default();
        if let Some(body) = body {
            assigned.collect(body, source);
        }
        let mut flow = match (is_method, self.level) {
            (true, _) => self.around_class.clone(),
            (_, Level::Function) => self.flow.clone(),
            _ => Flow::default(),
        };
        for name in &assigned.names {
            if !assigned.others.contains(*name) {
                flow.hide(name);
            }
        }
        for name in &assigned.globals {
            flow.forget(name);
        }
        let mut function = Function {
            globals: assigned.globals.iter().map(|n| n.to_string()).collect(),
            ..Function::default()
        };
        let mut is_first = is_method && !is_decorated("staticmethod");
        let is_fixture = is_decorated("fixture");
        for parameter in parameters {
            let Some(name) = parameter_name(parameter) else {
                continue;
            };
            let name = self.text(name);
            let value = if std::mem::take(&mut is_first) {
                function.own = Some((name.to_string(), self.classes.len().saturating_sub(1)));
                let is_class = is_decorated("classmethod")
                    || matches!(
                        field_text(node, "name", source),
                        Some("__new__" | "__init_subclass__" | "__class_getitem__")
                    );
                Some(self.own(is_class))
            } else {
                let asks = is_fixture || is_pytest_name(self.text_of(node, "name"));
                self.parameter(parameter, name, asks, is_method)
            };
            flow.declare(name, value, true);
        }
        let before = std::mem::replace(&mut self.flow, flow);
        let level = std::mem::replace(&mut self.level, Level::Function);
        let exits = std::mem::take(&mut self.exits);
        let is_dead = std::mem::replace(&mut self.is_dead, false);
        self.functions.push(function);
        if let Some(body) = body {
            self.visit(body, &inner);
        }
        let function = self.functions.pop().unwrap_or_default();
        self.flow = before;
        self.level = level;
        self.exits = exits;
        self.is_dead = is_dead;

        let gives = self.given_out(node, function);
        self.reader.types.own.pop();
        if place.function.is_some() {
            let made = match gives {
                Value::Of(written) => Value::Of(Written::Function(Vec::new(), Box::new(written))),
                _ => Value::Unknown,
            };
            if level == Level::Function {
                self.flow.set(name, made, true);
            }
            return;
        }
        self.function_facts(node, name, &decorators, gives, place);
    }

    fn text_of(&self, node: Node, field: &str) -> &'a str {
        field_text(node, field, self.reader.source).unwrap_or_default()
    }

    /// What a function gives, as its annotation says, or else what it returns.
    fn given_out(&mut self, node: Node, function: Function) -> Value {
        if let Some(annotation) = node.child_by_field_name("return_type") {
            self.reader.types.is_result = true;
            let gives = self.reader.types.annotated(annotation, self.reader.source);
            self.reader.types.is_result = false;
            return gives;
        }
        if !function.yields.is_empty() {
            return list(some(one_of(function.yields)));
        }
        match function.returns.is_empty() {
            true => Value::Unknown,
            false => one_of(function.returns),
        }
    }

    fn function_facts(
        &mut self,
        node: Node,
        name: &str,
        decorators: &[&str],
        gives: Value,
        place: &Place,
    ) {
        if decorators.contains(&"fixture") {
            // Nothing calls it but the tests that name it, which get what it yields.
            let yields = match &gives {
                Value::List(_) => true,
                Value::Of(Written::Named(name, _)) => {
                    name.ends_with("Iterator") || name.ends_with("Generator") || name == "Iterable"
                }
                _ => false,
            };
            let given = match yields {
                true => element(gives),
                false => gives,
            };
            let renamed = fixtures::given_name(node, self.reader.source);
            let name = renamed.as_deref().unwrap_or(name).to_string();
            return self.fact(&name, place.types, Says::Gives(Vec::new(), given));
        }
        let is_property = accessor(node, self.reader.source).is_some();
        let says = |value: Value| match is_property {
            true => Says::Holds(value),
            false => Says::Gives(Vec::new(), value),
        };
        if accessor(node, self.reader.source) == Some(Accessor::Setter) {
            return;
        }
        // What the linker calls the functions that run without being named.
        let operator = match name {
            "__iter__" | "__aiter__" => Some("begin"),
            "__next__" | "__anext__" => Some("operator*"),
            "__getitem__" => Some("subscript"),
            "__call__" => Some("operator()"),
            _ => None,
        };
        if let Some(operator) = operator.filter(|_| !place.types.is_empty()) {
            self.fact(operator, place.types, says(gives.clone()));
        }
        self.fact(name, place.types, says(gives));
    }

    /// `self`, or `cls` in a class method.
    fn own(&self, is_class: bool) -> Value {
        match (self.classes.last(), is_class) {
            (Some(class), true) if !class.is_symbol => Value::Type(class.stands_for.clone()),
            (Some(class), false) if !class.is_symbol => Value::Of(class.stands_for.clone()),
            (_, true) => Value::Type(named("Self", Vec::new())),
            (_, false) => Value::Own,
        }
    }

    fn parameter(
        &self,
        parameter: Node,
        name: &str,
        asks_for_fixtures: bool,
        is_method: bool,
    ) -> Option<Value> {
        let splat = match parameter.kind() {
            "typed_parameter" => parameter.named_child(0).map(|n| n.kind()),
            kind => Some(kind),
        };
        let annotation = parameter.child_by_field_name("type");
        let Some(annotation) = annotation else {
            return match splat {
                Some("list_splat_pattern") => Some(known("tuple")),
                Some("dictionary_splat_pattern") => Some(known("dict")),
                Some("identifier") if asks_for_fixtures => {
                    let seen = self.fixtures.as_ref()?;
                    Some(seen.value(name, is_method))
                }
                _ => None,
            };
        };
        let source = self.reader.source;
        let types = &self.reader.types;
        match splat {
            Some("list_splat_pattern") => Some(Value::Of(named(
                "tuple",
                vec![types.written(annotation, source)],
            ))),
            Some("dictionary_splat_pattern") => {
                let each = vec![named("str", Vec::new()), types.written(annotation, source)];
                Some(Value::Of(named("dict", each)))
            }
            _ => Some(types.annotated(annotation, source)),
        }
    }

    fn class(&mut self, node: Node, place: &Place) {
        let source = self.reader.source;
        let Some(name) = field_text(node, "name", source) else {
            return;
        };
        if self.is_rehearsing {
            self.flow.declare(name, None, true);
            return;
        }
        let qualified = join_path(place.prefix, name);
        let path = place
            .class
            .map_or_else(|| name.to_string(), |outer| format!("{outer}::{name}"));
        let superclasses = node.child_by_field_name("superclasses").map(named_children);
        let mut bases = superclasses.unwrap_or_default();
        for base in &bases {
            let inner = Place {
                function: place.function.or(Some(&qualified)),
                ..*place
            };
            match self.base(*base) {
                Some((to_name, to_target)) => self.out.push(RefDecl {
                    from_qualified_path: qualified.clone(),
                    to_name,
                    kind: EdgeKind::Extends,
                    to_target,
                }),
                None => self.visit(*base, &inner),
            }
        }
        bases.retain(|b| !matches!(b.kind(), "keyword_argument" | "comment"));

        let is_symbol = place.function.is_none();
        let mut parameters = self.reader.types.declared(node, source);
        parameters.extend(self.reader.types.used_by_bases(&bases, source));
        let names = parameters.iter().map(|(name, _)| name.clone()).collect();
        self.reader.types.around.push(names);
        let mut extended: Vec<Written> = bases.iter().map(|b| self.extended(*b)).collect();
        let body = node.child_by_field_name("body");
        let methods = body.map(|body| methods(body, source)).unwrap_or_default();
        if methods.contains("__getattr__") {
            // It can have any member.
            extended.push(Written::Unknown);
        }
        let mut types = place.types.to_vec();
        if is_symbol {
            types.insert(0, format!("::{qualified}"));
            let says = Says::Extends(parameters, extended.clone());
            self.fact(name, &types, says);
            if self.is_data(node, &bases) {
                self.fact(FIELDS, &types, Says::Holds(Value::Own));
            }
        }
        let stands_for = match extended.len() {
            0 => named("object", Vec::new()),
            1 => extended[0].clone(),
            _ => Written::All(extended),
        };
        self.classes.push(Class {
            attributes: Settings::default(),
            is_symbol,
            is_enum: bases.iter().any(|b| {
                let last = self.text(*b).rsplit('.').next().unwrap_or_default();
                last.ends_with("Enum") || last.ends_with("Flag")
            }),
            stands_for: stands_for.clone(),
            methods,
        });
        let flow = self.flow.clone();
        let level = std::mem::replace(&mut self.level, Level::Class);
        let seen = match level {
            Level::Function => flow.clone(),
            Level::Class => self.around_class.clone(),
            Level::Module => Flow::default(),
        };
        let around_class = std::mem::replace(&mut self.around_class, seen);
        // The functions around aren't the ones that what is set here belongs to.
        let functions = std::mem::take(&mut self.functions);
        if let Some(body) = body {
            let inner = Place {
                prefix: &qualified,
                class: Some(&path),
                function: place.function,
                types: &types,
            };
            self.visit_inside(body, &inner);
        }
        self.functions = functions;
        self.around_class = around_class;
        self.level = level;
        self.flow = flow;
        self.reader.types.around.pop();
        let Some(class) = self.classes.pop() else {
            return;
        };
        if is_symbol {
            for (name, value) in class.attributes.held() {
                if !class.methods.contains(&name) {
                    self.fact(&name, &types, Says::Holds(value));
                }
            }
        }
        if level != Level::Module {
            let made = match is_symbol {
                true => Value::Unknown,
                false => Value::Type(stands_for),
            };
            self.flow.declare(name, Some(made), true);
        }
    }

    /// The type a class extends by naming this one.
    fn extended(&self, base: Node) -> Written {
        match self.reader.types.written(base, self.reader.source) {
            // `class Row(namedtuple("Row", "a b"))`
            Written::Unknown if base.kind() == "call" => {
                let callee = base.child_by_field_name("function");
                match callee.map(|c| self.text(c)) {
                    Some(name) if name.ends_with("namedtuple") => named("tuple", Vec::new()),
                    _ => Written::Unknown,
                }
            }
            // `object` has nothing of the project.
            Written::Unknown if self.text(base) == "object" => named("object", Vec::new()),
            written => written,
        }
    }

    /// Whether making one of the class names its fields.
    fn is_data(&self, node: Node, bases: &[Node]) -> bool {
        let decorators = decorator_names(node, self.reader.source);
        let is_made_so = |name: &&str| {
            matches!(
                *name,
                "dataclass" | "define" | "frozen" | "mutable" | "attrs" | "attrib"
            )
        };
        decorators.iter().any(is_made_so)
            || bases.iter().any(|b| {
                let last = self.text(*b).rsplit('.').next();
                matches!(last, Some("NamedTuple" | "TypedDict" | "BaseModel"))
            })
    }

    /// The class a base in `class Order(Model)` names, when this file imports or defines it.
    /// `Generic[T]` and `metaclass=...` aren't names, and are left to the ordinary walk.
    fn base(&self, base: Node) -> Option<(String, RefTarget)> {
        let declared = dotted_type(base, self.reader.source)?;
        if let Some((outer, name)) = base.child_by_field_name("object").zip(field_text(
            base,
            "attribute",
            self.reader.source,
        )) {
            if let Some(module) = self.reader.module_of(outer, &self.flow) {
                return Some((name.to_string(), RefTarget::Module(module)));
            }
        }
        let scope = &self.names().scope;
        let (head, class) = match declared.split_once("::") {
            Some((head, rest)) => (head, rest.to_string()),
            None => (
                declared.as_str(),
                scope.original_name(&declared).to_string(),
            ),
        };
        match scope.qualified(head) {
            target @ RefTarget::Module(_) => Some((class, target)),
            _ => None,
        }
    }
}

/// The names a function's own code sets.
#[derive(Default)]
struct Assigned<'s> {
    names: Vec<&'s str>,
    /// `global`
    globals: Vec<&'s str>,
    /// `global` and `nonlocal`.
    others: HashSet<&'s str>,
}

impl<'s> Assigned<'s> {
    fn collect(&mut self, node: Node, source: &'s [u8]) {
        let target = match node.kind() {
            "function_definition" | "class_definition" => {
                self.names.extend(field_text(node, "name", source));
                return;
            }
            "lambda" => return,
            "global_statement" | "nonlocal_statement" => {
                for name in named_children(node) {
                    let name = name.utf8_text(source).unwrap_or_default();
                    self.others.insert(name);
                    if node.kind() == "global_statement" {
                        self.globals.push(name);
                    }
                }
                return;
            }
            "assignment" | "augmented_assignment" | "for_statement" => {
                node.child_by_field_name("left")
            }
            "named_expression" => node.child_by_field_name("name"),
            "as_pattern" | "except_clause" => node.child_by_field_name("alias"),
            "case_pattern" => {
                let captured = captured(node).into_iter();
                self.names
                    .extend(captured.filter_map(|n| n.utf8_text(source).ok()));
                return;
            }
            _ => None,
        };
        if let Some(target) = target {
            self.names.extend(bound_names(target, source));
        }
        for child in named_children(node) {
            self.collect(child, source);
        }
    }
}

/// The names a `case` gives what it finds.
fn captured(pattern: Node) -> Vec<Node> {
    let mut found = Vec::new();
    for part in named_children(pattern) {
        match part.kind() {
            "dotted_name" if pattern.kind() == "class_pattern" => {}
            "dotted_name" if part.named_child_count() == 1 => found.extend(part.named_child(0)),
            "identifier" if matches!(pattern.kind(), "as_pattern" | "splat_pattern") => {
                found.push(part);
            }
            _ => found.extend(captured(part)),
        }
    }
    found
}

/// The functions right inside a class.
fn methods(body: Node, source: &[u8]) -> HashSet<String> {
    let definitions = named_children(body)
        .into_iter()
        .filter_map(|c| match c.kind() {
            "decorated_definition" => c.child_by_field_name("definition"),
            _ => Some(c),
        });
    definitions
        .filter(|d| d.kind() == "function_definition")
        .filter_map(|d| field_text(d, "name", source).map(str::to_string))
        .collect()
}

pub(crate) fn parameter_name(parameter: Node) -> Option<Node> {
    let name = match parameter.kind() {
        "identifier" => Some(parameter),
        "default_parameter" | "typed_default_parameter" => parameter.child_by_field_name("name"),
        // `name: Type`, `*args: Type`, `*args`.
        "typed_parameter" | "list_splat_pattern" | "dictionary_splat_pattern" => {
            return parameter_name(parameter.named_child(0)?)
        }
        _ => None,
    };
    name.filter(|n| n.kind() == "identifier")
}

/// Whether an identifier names what is being bound rather than something being used.
fn is_binding_position(identifier: Node) -> bool {
    identifier.parent().is_some_and(|parent| {
        let field = match parent.kind() {
            "assignment" | "for_statement" | "for_in_clause" => "left",
            "default_parameter" | "typed_default_parameter" | "named_expression" => "name",
            "parameters" | "lambda_parameters" => return true,
            "typed_parameter" => return parent.named_child(0) == Some(identifier),
            _ => return false,
        };
        parent.child_by_field_name(field) == Some(identifier)
    })
}

/// Whether what is in brackets is a literal: `HEADERS["accept"]` and `ROWS[0]` are no types.
fn is_constant(subscript: Node, source: &[u8]) -> bool {
    let at = subscript.child_by_field_name("subscript");
    let is_name = field_text(subscript, "value", source)
        .is_some_and(|name| name.chars().any(char::is_lowercase));
    !is_name || at.is_some_and(|at| matches!(at.kind(), "integer" | "slice" | "unary_operator"))
}

/// `None` alone doesn't say what something will hold later.
fn some(value: Value) -> Value {
    match value == none() {
        true => Value::Unknown,
        false => value,
    }
}

fn some_written(written: Written) -> Value {
    match written {
        Written::Unknown => Value::Unknown,
        written => Value::Of(written),
    }
}

/// What calling `of` gives.
pub(crate) fn called(of: Value) -> Value {
    Value::Call(Box::new(of), vec![Given::Spread])
}
