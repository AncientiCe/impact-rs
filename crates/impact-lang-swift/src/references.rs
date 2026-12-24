//! What the code of a Swift file calls, reads and hands on.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use impact_core::receivers::{Argument, Handed, Value};
use impact_core::visible::{Given, Place, Use};
use impact_core::{EdgeKind, FileAst, Manner, NodeKind, RefDecl, RefTarget};
use tree_sitter::Node;

use crate::values::Bindings;
use crate::{
    child_of_kind, declared_name, first_identifier, holds_function, is_call, module_prefix,
    module_scope, named_children, supertypes, text, Declared,
};

/// Members the standard library's types also have. A call of one on something unknown is
/// more likely theirs than the project's.
const LIBRARY: &[&str] = &[
    "append",
    "contains",
    "count",
    "description",
    "dropFirst",
    "dropLast",
    "filter",
    "first",
    "flatMap",
    "forEach",
    "index",
    "insert",
    "isEmpty",
    "joined",
    "last",
    "map",
    "max",
    "min",
    "next",
    "prefix",
    "reduce",
    "remove",
    "removeAll",
    "removeLast",
    "replaceSubrange",
    "sorted",
    "split",
    "starts",
    "suffix",
    "value",
];

pub(crate) fn extract(ast: &FileAst, outline: &[Declared]) -> Vec<RefDecl> {
    let mut reader = Reader {
        source: &ast.source,
        module: module_prefix(&ast.path),
        paths: outline.iter().map(|d| (d.node.id(), d)).collect(),
        found: Vec::new(),
        stack: Vec::new(),
        last: None,
        function_locals: HashMap::new(),
        bindings: RefCell::default(),
        values: RefCell::default(),
    };
    let module = module_scope(&ast.path);
    let around = Around {
        symbol: &module,
        types: Vec::new(),
        supertypes: Vec::new(),
        locals: Default::default(),
    };
    reader.read(ast.tree.root_node(), &around);
    reader.found
}

/// Where code sits.
#[derive(Clone)]
pub(crate) struct Around<'t> {
    /// The path of the symbol it is part of.
    pub(crate) symbol: &'t str,
    /// The path of each type around it, the nearest first.
    pub(crate) types: Vec<String>,
    /// What the nearest type extends.
    supertypes: Vec<&'t str>,
    /// The names of parameters and variables, and whether a call of one can only be of it.
    locals: Locals<'t>,
}

/// What a call gives, and the same as far as its type can be found.
type Call = (Vec<Given>, Vec<Argument>);

type Locals<'t> = Rc<HashMap<&'t str, bool>>;

pub(crate) struct Reader<'t> {
    pub(crate) source: &'t str,
    pub(crate) module: String,
    paths: HashMap<usize, &'t Declared<'t>>,
    pub(crate) found: Vec<RefDecl>,
    /// Where the code of the last declaration read sits.
    last: Option<Around<'t>>,
    /// The nodes being read, the innermost last.
    pub(crate) stack: Vec<Node<'t>>,
    /// The `Around::locals` of each function read so far.
    pub(crate) function_locals: HashMap<usize, Locals<'t>>,
    /// The `Bindings` of each block they were needed of.
    pub(crate) bindings: RefCell<HashMap<usize, Rc<Bindings<'t>>>>,
    /// What variables are set to, by where that stands and how far it could be followed.
    pub(crate) values: RefCell<HashMap<(usize, usize), Value>>,
}

impl<'t> Reader<'t> {
    fn refer(
        &mut self,
        around: &Around<'t>,
        kind: EdgeKind,
        name: &str,
        place: Place,
        given: Option<Vec<Given>>,
    ) {
        self.refer_with(around, kind, name, place, given.map(|g| (g, Vec::new())));
    }

    fn refer_with(
        &mut self,
        around: &Around<'t>,
        kind: EdgeKind,
        name: &str,
        place: Place,
        call: Option<Call>,
    ) {
        let manner = match call {
            Some(_) => self.manner(),
            None => Manner::Unknown,
        };
        let (given, arguments) = call.unzip();
        let is_telling = |argument: &Argument| *argument != Argument::Value(Value::Unknown);
        let arguments = arguments.filter(|arguments| arguments.iter().any(is_telling));
        let handed = arguments.map(|arguments| {
            Box::new(Handed {
                arguments,
                types: around.types.clone(),
                is_converting: false,
            })
        });
        self.found.push(RefDecl {
            from_qualified_path: around.symbol.to_string(),
            to_name: name.trim_matches('`').to_string(),
            kind,
            to_target: RefTarget::Visible(Use {
                module: self.module.clone(),
                place,
                given,
                handed,
                manner,
            }),
        });
    }

    /// Whether the code being read is awaited: an `await` in front counts for all behind it.
    fn manner(&self) -> Manner {
        for node in self.stack.iter().rev() {
            match node.kind() {
                "await_expression" => return Manner::Awaited,
                "lambda_literal" | "function_declaration" => break,
                // `async let row = load()`
                "property_declaration" if text(*node, self.source).starts_with("async") => {
                    return Manner::Awaited;
                }
                _ => {}
            }
        }
        Manner::Unawaited
    }

    fn read(&mut self, node: Node<'t>, around: &Around<'t>) {
        self.stack.push(node);
        self.read_inside(node, around);
        self.stack.pop();
    }

    fn read_inside(&mut self, node: Node<'t>, around: &Around<'t>) {
        let mut inner = None;
        if let Some(declared) = self.paths.get(&node.id()).copied() {
            let mut entered = around.clone();
            entered.symbol = &declared.path;
            if matches!(declared.kind, NodeKind::Type | NodeKind::Trait) {
                let name = declared_name(node, self.source).unwrap_or_default();
                let name = name.replace('.', "::");
                let path = match entered.types.first() {
                    Some(outer) => format!("{outer}::{name}"),
                    None => name,
                };
                entered.types.insert(0, path);
                entered.supertypes = supertypes(node, self.source);
                entered.locals = Default::default();
                for supertype in entered.supertypes.clone() {
                    let place = Place::Bare(Vec::new());
                    self.refer(&entered, EdgeKind::Extends, supertype, place, None);
                }
            } else {
                let mut locals = HashMap::new();
                self.collect_locals(node, &mut locals);
                if declared.kind == NodeKind::Field {
                    locals.remove(declared_name(node, self.source).unwrap_or_default());
                }
                entered.locals = Rc::new(locals);
                self.function_locals
                    .insert(node.id(), entered.locals.clone());
            }
            self.last = Some(entered.clone());
            inner = Some(entered);
        }
        let around = inner.as_ref().unwrap_or(around);
        self.note(node, around);
        match node.kind() {
            "source_file" => self.file(node, around),
            _ if is_call(node) => self.call(node, around),
            "navigation_expression" => self.member(node, around),
            // The case of an enum: `if case .sold = state`.
            "simple_identifier" if self.is_case(node) => {}
            "simple_identifier" => {
                let name = text(node, self.source);
                if !around.locals.contains_key(name) && !name.starts_with('$') {
                    let place = Place::Bare(around.types.clone());
                    self.refer(around, EdgeKind::References, name, place, None);
                }
            }
            // Names that aren't uses of anything.
            "import_declaration"
            | "value_argument_label"
            | "pattern"
            | "user_type"
            | "type_annotation"
            | "lambda_function_type"
            | "directive" => {}
            "attribute" => self.attribute(node, around),
            _ if is_implicit(node) => self.implicit_member(node, node, None, around),
            _ => self.children(node, around),
        }
    }

    /// Only a `main.swift` has code outside every declaration. In other files that is what
    /// is left of one that the parser couldn't read to its end.
    fn file(&mut self, node: Node<'t>, around: &Around<'t>) {
        let mut lost: Option<Around<'t>> = None;
        let children = named_children(node);
        for (at, child) in children.iter().enumerate() {
            let is_code = match child.kind() {
                // A variable in there, if what it is in is only closed further down.
                "property_declaration" => {
                    let is_other = |n: &&Node| {
                        n.is_error()
                            || n.kind().ends_with("_declaration") && n.kind() != child.kind()
                    };
                    let next = children[at..].iter().find(is_other);
                    next.is_some_and(|n| text(*n, self.source).starts_with('}'))
                }
                kind => !kind.ends_with("_declaration") && !child.is_error(),
            };
            self.last = None;
            self.read(*child, lost.as_ref().filter(|_| is_code).unwrap_or(around));
            if child.is_error() {
                lost = self.last.take().or(lost);
            } else if !is_code {
                lost = None;
            }
        }
    }

    fn is_case(&self, name: Node<'t>) -> bool {
        let around = self.stack.iter().rev().nth(1).map_or("", Node::kind);
        matches!(
            around,
            "if_statement" | "guard_statement" | "while_statement"
        ) && name.prev_sibling().is_some_and(|p| p.kind() == ".")
    }

    fn children(&mut self, node: Node<'t>, around: &Around<'t>) {
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        for (index, child) in children.into_iter().enumerate() {
            let field = node.field_name_for_child(index as u32);
            let is_name = matches!(field, Some("name" | "bound_identifier" | "external_name"));
            if child.is_named() && !(is_name && child.kind() == "simple_identifier") {
                self.read(child, around);
            }
        }
    }

    /// `@Setting(name: "limit") var limit = 3` makes a `Setting`, and gives it the 3 as well.
    fn attribute(&mut self, node: Node<'t>, around: &Around<'t>) {
        let given = attribute_arguments(node, self.source);
        for argument in given.iter().filter_map(|(_, argument)| *argument) {
            self.read(argument, around);
        }
        let named = child_of_kind(node, "user_type").and_then(|named| self.type_name(named));
        if let Some(named) = named {
            let given = given.into_iter().map(|(given, argument)| {
                let unknown = Argument::Value(Value::Unknown);
                (given, argument.map_or(unknown, |a| self.argument(a)))
            });
            let given = given.unzip();
            self.construct(&named, given, around);
        }
    }

    /// `.disk` and `.init(name: "x")`, members of whatever type is wanted where `whole`
    /// stands.
    fn implicit_member(
        &mut self,
        node: Node<'t>,
        whole: Node<'t>,
        given: Option<Call>,
        around: &Around<'t>,
    ) {
        let Some(mut named) = node.child_by_field_name("target") else {
            return;
        };
        let mut given = given;
        // The grammar takes all of `.disk + .cache` for the name.
        while named.kind() != "simple_identifier" {
            let parts = named_children(named);
            let [first, rest @ ..] = &parts[..] else {
                return;
            };
            if is_call(named) {
                given = Some(self.given(rest));
            }
            for part in rest {
                self.read(*part, around);
            }
            named = *first;
        }
        let name = text(named, self.source);
        let kind = match given {
            Some(_) => EdgeKind::Calls,
            None => EdgeKind::References,
        };
        let is_labelled = given.iter().any(|(given, _)| given.iter().any(is_labelled));
        let place = match self.wanted(whole) {
            // Every type has one of these.
            Value::Unknown if name == "init" && !is_labelled => return,
            of => on(of, name, around),
        };
        self.refer_with(around, kind, name, place, given);
    }

    /// `cart.total`, read or handed on.
    fn member(&mut self, node: Node<'t>, around: &Around<'t>) {
        let Some((of, name)) = self.parts(node) else {
            return self.children(node, around);
        };
        let place = self.place(of, name, around);
        self.refer(around, EdgeKind::References, name, place, None);
        self.receiver(of, around);
    }

    /// Reads what a member is used on. `self` and the names of types are part of the use.
    fn receiver(&mut self, of: Node<'t>, around: &Around<'t>) {
        if self.type_name(of).is_none() {
            self.read(of, around);
        }
    }

    fn parts(&self, navigation: Node<'t>) -> Option<(Node<'t>, &'t str)> {
        let of = navigation.child_by_field_name("target")?;
        let suffix = navigation.child_by_field_name("suffix")?;
        let name = suffix.child_by_field_name("suffix")?;
        (name.kind() == "simple_identifier").then(|| (of, text(name, self.source)))
    }

    /// `Outer::Inner` for an expression that is the name of a type.
    fn type_name(&self, node: Node<'t>) -> Option<String> {
        let is_type = |name: &str| name.starts_with(|c: char| c.is_uppercase());
        match node.kind() {
            "simple_identifier" => {
                let name = text(node, self.source);
                is_type(name).then(|| name.to_string())
            }
            "navigation_expression" => {
                let (of, name) = self.parts(node)?;
                let of = self.type_name(of)?;
                is_type(name).then(|| format!("{of}::{name}"))
            }
            "user_type" => {
                let name = text(node, self.source);
                let name = name.split('<').next().unwrap_or(name);
                Some(name.replace('.', "::"))
            }
            _ => None,
        }
    }

    fn place(&self, of: Node<'t>, name: &str, around: &Around<'t>) -> Place {
        // `"a" + b.c` is parsed as `("a" + b).c`.
        let of = really_called(of);
        match of.kind() {
            "self_expression" => Place::Own(around.types.clone()),
            "super_expression" => match around.supertypes.first() {
                Some(supertype) => Place::Named(supertype.to_string()),
                None => Place::Unknown,
            },
            _ => match self.type_name(of) {
                Some(own) if own == "Self" => Place::Own(around.types.clone()),
                Some(named) if self.is_local_type(&named, of) => {
                    on(self.value_here(of), name, around)
                }
                Some(named) => match self.type_parameter(&named) {
                    Some(of) => on(of, name, around),
                    None => Place::Named(named),
                },
                None => on(self.value_here(of), name, around),
            },
        }
    }

    fn call(&mut self, node: Node<'t>, around: &Around<'t>) {
        let Some((callee, behind)) = taken_apart(node) else {
            return;
        };
        let given = self.given(&behind);
        let callee = self.called(callee, around);
        match callee.kind() {
            "simple_identifier" => {
                let name = text(callee, self.source);
                let is_labelled = given.0.iter().any(is_labelled);
                if let Some(named) = self.type_name(callee) {
                    self.construct(&named, given, around);
                } else if is_labelled || around.locals.get(name) != Some(&true) {
                    let place = Place::Bare(around.types.clone());
                    self.refer_with(around, EdgeKind::Calls, name, place, Some(given));
                }
            }
            "navigation_expression" => match (self.type_name(callee), self.parts(callee)) {
                (Some(named), _) => self.construct(&named, given, around),
                (None, Some((of, name))) => {
                    let place = self.place(of, name, around);
                    // `type(of: cart).init(...)` says nothing about the type.
                    if name != "init" || !matches!(place, Place::Unknown) {
                        self.refer_with(around, EdgeKind::Calls, name, place, Some(given));
                    }
                    self.receiver(of, around);
                }
                _ => self.read(callee, around),
            },
            "prefix_expression" => self.implicit_member(callee, node, Some(given), around),
            "user_type" => {
                if let Some(named) = self.type_name(callee) {
                    self.construct(&named, given, around);
                }
            }
            _ => self.read(callee, around),
        }
        for suffix in behind {
            self.read(suffix, around);
        }
    }

    /// `Cart(rows: rows)`: a use of the type, which the linker follows to its initializer.
    fn construct(&mut self, named: &str, given: Call, around: &Around<'t>) {
        let named = match (named, around.types.first()) {
            ("Self", Some(own)) => own.as_str(),
            _ => named,
        };
        let (place, name) = match named.rsplit_once("::") {
            Some((outer, name)) => (Place::Named(outer.to_string()), name),
            None => (Place::Bare(around.types.clone()), named),
        };
        self.refer_with(around, EdgeKind::Calls, name, place, Some(given));
    }

    fn given(&self, behind: &[Node<'t>]) -> Call {
        let given = arguments(behind, self.source).into_iter();
        given
            .map(|(given, argument)| (given, self.argument(argument)))
            .unzip()
    }

    /// What is really called. In `a + b(1)` and `!b(1)` the grammar puts everything in front
    /// of the parentheses into the callee; the rest of it is read here.
    fn called(&mut self, callee: Node<'t>, around: &Around<'t>) -> Node<'t> {
        let mut callee = callee;
        loop {
            let mut parts = named_children(callee);
            let Some(last) = parts.pop().filter(|_| is_operation(callee)) else {
                return callee;
            };
            for part in parts {
                self.read(part, around);
            }
            callee = last;
        }
    }

    /// Every name a function's code binds, and whether what it holds is a function: calling
    /// `next` after `let next = next()` still means the method.
    fn collect_locals(&self, node: Node<'t>, locals: &mut HashMap<&'t str, bool>) {
        let mut bind = |name: Node<'t>, is_function: bool| {
            let known = locals.entry(text(name, self.source)).or_default();
            *known |= is_function;
        };
        match node.kind() {
            "parameter" | "lambda_parameter" => {
                let children = named_children(node);
                let name = children.iter().rfind(|c| c.kind() == "simple_identifier");
                if let Some(name) = name {
                    bind(*name, children.iter().any(|c| holds_function(*c)));
                }
            }
            "property_declaration" => {
                let children = named_children(node);
                let is_function = children.iter().any(|c| {
                    c.kind() == "lambda_literal"
                        || (c.kind() == "type_annotation" && holds_function(*c))
                });
                if let Some(name) = node.child_by_field_name("name").and_then(first_identifier) {
                    bind(name, is_function);
                }
            }
            "function_declaration" if !self.paths.contains_key(&node.id()) => {
                if let Some(name) = node.child_by_field_name("name") {
                    bind(name, true);
                }
            }
            _ => {}
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        for (index, child) in children.into_iter().enumerate() {
            let is_bound = node.field_name_for_child(index as u32) == Some("bound_identifier");
            if is_bound || (node.kind() == "pattern" && child.kind() == "simple_identifier") {
                locals.entry(text(child, self.source)).or_default();
            }
            if child.is_named() {
                self.collect_locals(child, locals);
            }
        }
    }
}

fn is_labelled(given: &Given) -> bool {
    matches!(given, Given::Argument(label) if label != "_")
}

/// What an attribute gives the type it makes, with where it stands. The value of the
/// property behind it has no place in the attribute.
pub(crate) fn attribute_arguments<'t>(
    attribute: Node<'t>,
    source: &str,
) -> Vec<(Given, Option<Node<'t>>)> {
    let mut given = Vec::new();
    let declaration = attribute.parent().and_then(|modifiers| modifiers.parent());
    if declaration.is_some_and(|d| d.child_by_field_name("value").is_some()) {
        given.push((Given::Argument("wrappedValue".to_string()), None));
    }
    let mut label = "_";
    for child in named_children(attribute) {
        if child.kind() == "user_type" {
            continue;
        }
        if child.next_sibling().is_some_and(|c| c.kind() == ":") {
            label = text(child, source);
        } else if !text(child, source).is_empty() {
            given.push((Given::Argument(label.to_string()), Some(child)));
            label = "_";
        }
    }
    given
}

/// Whether `node` is `.spare`.
pub(crate) fn is_implicit(node: Node) -> bool {
    node.kind() == "prefix_expression" && node.child(0).is_some_and(|c| c.kind() == ".")
}

/// The member `name` of what `of` stands for.
fn on(of: Value, name: &str, around: &Around) -> Place {
    let is_builtin = LIBRARY.contains(&name);
    match of {
        Value::Unknown if is_builtin => Place::Builtin,
        Value::Unknown => Place::Unknown,
        of => Place::On {
            of: Box::new(of),
            types: around.types.clone(),
            is_builtin,
        },
    }
}

/// What a call calls, and the parentheses and closures behind it.
pub(crate) fn taken_apart(call: Node) -> Option<(Node, Vec<Node>)> {
    let mut children = named_children(call);
    // The grammar can take `Rule(help: "x") { ... }` for a call of what `Rule(help: "x")`
    // gives.
    while let [callee, behind @ ..] = &children[..] {
        let is_closure = |s: &Node| child_of_kind(*s, "value_arguments").is_none();
        // And `try load(1) { ... }` for one of what `try load(1)` gives.
        let callee = without_try(*callee);
        if !is_call(callee) || !behind.iter().all(is_closure) {
            break;
        }
        children = [named_children(callee), behind.to_vec()].concat();
    }
    let (callee, behind) = children.split_first()?;
    Some((*callee, behind.to_vec()))
}

fn without_try(node: Node) -> Node {
    match node.child_by_field_name("expr") {
        Some(inner) if matches!(node.kind(), "try_expression" | "await_expression") => {
            without_try(inner)
        }
        _ => node,
    }
}

/// Everything a call gives, with where it stands.
pub(crate) fn arguments<'t>(behind: &[Node<'t>], source: &str) -> Vec<(Given, Node<'t>)> {
    let mut found = Vec::new();
    for suffix in behind {
        if let Some(arguments) = child_of_kind(*suffix, "value_arguments") {
            for argument in named_children(arguments) {
                let label = argument.child_by_field_name("name");
                let label = label.map_or("_", |l| text(l, source));
                let label = label.trim_matches('`').to_string();
                found.push((Given::Argument(label), argument));
            }
        }
        let mut label = None;
        for child in named_children(*suffix) {
            match child.kind() {
                "simple_identifier" => label = Some(text(child, source)),
                "lambda_literal" => {
                    let given = match label.take() {
                        Some(label) => Given::Argument(label.to_string()),
                        None => Given::Closure,
                    };
                    found.push((given, child));
                }
                _ => {}
            }
        }
    }
    found
}

/// Whether the grammar can put an operation where the callee is, as it does with all of
/// `a + b` in `a + b(1)`.
fn is_operation(node: Node) -> bool {
    match node.kind() {
        "prefix_expression" => !is_implicit(node),
        "additive_expression"
        | "multiplicative_expression"
        | "comparison_expression"
        | "equality_expression"
        | "conjunction_expression"
        | "disjunction_expression"
        | "bitwise_operation"
        | "nil_coalescing_expression"
        | "range_expression"
        | "infix_expression"
        | "ternary_expression"
        | "try_expression"
        | "await_expression" => true,
        _ => false,
    }
}

/// The part of a callee that is called.
pub(crate) fn really_called(callee: Node) -> Node {
    match named_children(callee).pop() {
        Some(last) if is_operation(callee) => really_called(last),
        _ => callee,
    }
}
