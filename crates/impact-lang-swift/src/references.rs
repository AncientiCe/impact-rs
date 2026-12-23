//! What the code of a Swift file calls, reads and hands on.

use std::collections::HashMap;

use impact_core::visible::{Given, Place, Use};
use impact_core::{EdgeKind, FileAst, NodeKind, RefDecl, RefTarget};
use tree_sitter::Node;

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
struct Around<'t> {
    /// The path of the symbol it is part of.
    symbol: &'t str,
    /// The types around it, the nearest first.
    types: Vec<String>,
    /// What the nearest type extends.
    supertypes: Vec<&'t str>,
    /// The names of parameters and variables, and whether a call of one can only be of it.
    locals: std::rc::Rc<HashMap<&'t str, bool>>,
}

struct Reader<'t> {
    source: &'t str,
    module: String,
    paths: HashMap<usize, &'t Declared<'t>>,
    found: Vec<RefDecl>,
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
        self.found.push(RefDecl {
            from_qualified_path: around.symbol.to_string(),
            to_name: name.trim_matches('`').to_string(),
            kind,
            to_target: RefTarget::Visible(Use {
                module: self.module.clone(),
                place,
                given,
            }),
        });
    }

    fn read(&mut self, node: Node<'t>, around: &Around<'t>) {
        let mut inner = None;
        if let Some(declared) = self.paths.get(&node.id()).copied() {
            let mut entered = around.clone();
            entered.symbol = &declared.path;
            if matches!(declared.kind, NodeKind::Type | NodeKind::Trait) {
                let name = declared_name(node, self.source).unwrap_or_default();
                entered.types.insert(0, name.replace('.', "::"));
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
                entered.locals = std::rc::Rc::new(locals);
            }
            inner = Some(entered);
        }
        let around = inner.as_ref().unwrap_or(around);
        match node.kind() {
            _ if is_call(node) => self.call(node, around),
            "navigation_expression" => self.member(node, around),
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
            "property_declaration" if self.is_held(node, around) => {
                let name = declared_name(node, self.source).unwrap_or_default();
                self.refer(around, EdgeKind::HasType, name, Place::Unknown, None);
                self.children(node, around);
            }
            "enum_entry" => {
                let mut cursor = node.walk();
                let names: Vec<Node> = node.children_by_field_name("name", &mut cursor).collect();
                for name in names {
                    let name = text(name, self.source);
                    self.refer(around, EdgeKind::HasType, name, Place::Unknown, None);
                }
                self.children(node, around);
            }
            "attribute" => self.attribute(node, around),
            "prefix_expression" if is_implicit_member(node) => {
                self.implicit_member(node, None, around);
            }
            _ => self.children(node, around),
        }
    }

    /// Whether it is a type's property that isn't indexed.
    fn is_held(&self, property: Node<'t>, around: &Around<'t>) -> bool {
        let body = property.parent();
        !self.paths.contains_key(&property.id())
            && !around.types.is_empty()
            && body.is_some_and(|b| matches!(b.kind(), "class_body" | "enum_class_body"))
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
        let mut given = Vec::new();
        let declaration = node.parent().and_then(|modifiers| modifiers.parent());
        if declaration.is_some_and(|d| d.child_by_field_name("value").is_some()) {
            given.push(Given::Argument("wrappedValue".to_string()));
        }
        let mut named = None;
        let mut label = "_";
        for child in named_children(node) {
            if child.kind() == "user_type" {
                named = self.type_name(child);
            } else if child.next_sibling().is_some_and(|c| c.kind() == ":") {
                label = text(child, self.source);
            } else if !text(child, self.source).is_empty() {
                given.push(Given::Argument(label.to_string()));
                label = "_";
                self.read(child, around);
            }
        }
        if let Some(named) = named {
            self.construct(&named, given, around);
        }
    }

    /// `.disk` and `.init(name: "x")`, members of whatever type is wanted there.
    fn implicit_member(&mut self, node: Node<'t>, given: Option<Vec<Given>>, around: &Around<'t>) {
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
                let mut own = Vec::new();
                for suffix in rest {
                    self.arguments(*suffix, &mut own);
                }
                given = Some(own);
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
        let is_labelled = given.iter().flatten().any(is_labelled);
        let place = match self.wanted(node) {
            Some(named) => Place::Named(named),
            // Every type has one of these.
            None if name == "init" && !is_labelled => return,
            None if LIBRARY.contains(&name) => Place::Builtin,
            None => Place::Unknown,
        };
        self.refer(around, kind, name, place, given);
    }

    /// The type written next to a value: `Rule` for the `.spare` in `let rule: Rule = .spare`
    /// and in `func apply(rule: Rule = .spare)`.
    fn wanted(&self, value: Node<'t>) -> Option<String> {
        let mut value = value;
        let mut holder = value.parent()?;
        if holder.kind() == "call_expression" {
            (value, holder) = (holder, holder.parent()?);
        }
        let is_value = holder.kind() == "property_declaration"
            && holder.child_by_field_name("value") == Some(value);
        let of = match is_value {
            true => child_of_kind(holder, "type_annotation")?,
            false => value
                .prev_named_sibling()
                .filter(|p| p.kind() == "parameter")?,
        };
        self.type_name(child_of_kind(of, "user_type")?)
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
        match of.kind() {
            "self_expression" => Place::Own(around.types.clone()),
            "super_expression" => match around.supertypes.first() {
                Some(supertype) => Place::Named(supertype.to_string()),
                None => Place::Unknown,
            },
            _ => match self.type_name(of) {
                Some(own) if own == "Self" => Place::Own(around.types.clone()),
                Some(named) => Place::Named(named),
                None if LIBRARY.contains(&name) => Place::Builtin,
                None => Place::Unknown,
            },
        }
    }

    fn call(&mut self, node: Node<'t>, around: &Around<'t>) {
        let mut children = named_children(node);
        // The grammar can take `Rule(help: "x") { ... }` for a call of what `Rule(help: "x")`
        // gives.
        while let [callee, behind @ ..] = &children[..] {
            let is_closure = |s: &Node| child_of_kind(*s, "value_arguments").is_none();
            if !is_call(*callee) || !behind.iter().all(is_closure) {
                break;
            }
            children = [named_children(*callee), behind.to_vec()].concat();
        }
        let [callee, behind @ ..] = &children[..] else {
            return;
        };
        let mut given = Vec::new();
        for suffix in behind {
            self.arguments(*suffix, &mut given);
        }
        let callee = self.called(*callee, around);
        match callee.kind() {
            "simple_identifier" => {
                let name = text(callee, self.source);
                let is_labelled = given.iter().any(is_labelled);
                if let Some(named) = self.type_name(callee) {
                    self.construct(&named, given, around);
                } else if is_labelled || around.locals.get(name) != Some(&true) {
                    let place = Place::Bare(around.types.clone());
                    self.refer(around, EdgeKind::Calls, name, place, Some(given));
                }
            }
            "navigation_expression" => match (self.type_name(callee), self.parts(callee)) {
                (Some(named), _) => self.construct(&named, given, around),
                (None, Some((of, name))) => {
                    let place = self.place(of, name, around);
                    // `type(of: cart).init(...)` says nothing about the type.
                    if name != "init" || !matches!(place, Place::Unknown | Place::Builtin) {
                        self.refer(around, EdgeKind::Calls, name, place, Some(given));
                    }
                    self.receiver(of, around);
                }
                _ => self.read(callee, around),
            },
            "prefix_expression" => self.implicit_member(callee, Some(given), around),
            "user_type" => {
                if let Some(named) = self.type_name(callee) {
                    self.construct(&named, given, around);
                }
            }
            _ => self.read(callee, around),
        }
        for suffix in behind {
            self.read(*suffix, around);
        }
    }

    /// `Cart(rows: rows)`: a use of the type, which the linker follows to its initializer.
    fn construct(&mut self, named: &str, given: Vec<Given>, around: &Around<'t>) {
        let named = match (named, around.types.first()) {
            ("Self", Some(own)) => own.as_str(),
            _ => named,
        };
        let (place, name) = match named.rsplit_once("::") {
            Some((outer, name)) => (Place::Named(outer.to_string()), name),
            None => (Place::Bare(around.types.clone()), named),
        };
        self.refer(around, EdgeKind::Calls, name, place, Some(given));
    }

    /// What is really called. In `a + b(1)` and `!b(1)` the grammar puts everything in front
    /// of the parentheses into the callee; the rest of it is read here.
    fn called(&mut self, callee: Node<'t>, around: &Around<'t>) -> Node<'t> {
        let mut callee = callee;
        loop {
            let is_operation = match callee.kind() {
                "prefix_expression" => !is_implicit_member(callee),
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
            };
            let mut parts = named_children(callee);
            let Some(last) = parts.pop().filter(|_| is_operation) else {
                return callee;
            };
            for part in parts {
                self.read(part, around);
            }
            callee = last;
        }
    }

    fn arguments(&self, suffix: Node<'t>, given: &mut Vec<Given>) {
        if let Some(arguments) = child_of_kind(suffix, "value_arguments") {
            for argument in named_children(arguments) {
                let label = argument.child_by_field_name("name");
                let label = label.map_or("_", |l| text(l, self.source));
                given.push(Given::Argument(label.trim_matches('`').to_string()));
            }
        }
        let mut label = None;
        for child in named_children(suffix) {
            match child.kind() {
                "simple_identifier" => label = Some(text(child, self.source)),
                "lambda_literal" => given.push(match label.take() {
                    Some(label) => Given::Argument(label.to_string()),
                    None => Given::Closure,
                }),
                _ => {}
            }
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

fn is_implicit_member(prefix: Node) -> bool {
    prefix.child(0).is_some_and(|c| c.kind() == ".")
}
