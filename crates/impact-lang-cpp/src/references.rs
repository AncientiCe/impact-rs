//! What the code of a C++ file calls, constructs and hands on.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use impact_core::receivers::{Argument, Handed, Value};
use impact_core::visible::{Given, Place, Use};
use impact_core::{EdgeKind, FileAst, Manner, NodeKind, RefDecl, RefTarget};
use tree_sitter::Node;

use crate::{
    arguments_of_block, child_of_kind, declared_name, function_declarator, is_class_name, macros,
    module_prefix, module_scope, named_children, parameters, segments, text, Declared,
};

/// Functions of C's library that are called without a namespace.
const C_LIBRARY: &[&str] = &[
    "abort",
    "atoi",
    "calloc",
    "exit",
    "fclose",
    "fflush",
    "fgets",
    "fopen",
    "fprintf",
    "fputs",
    "fread",
    "free",
    "fwrite",
    "getenv",
    "malloc",
    "memchr",
    "memcmp",
    "memcpy",
    "memmove",
    "memset",
    "perror",
    "printf",
    "putchar",
    "puts",
    "realloc",
    "snprintf",
    "sprintf",
    "sscanf",
    "strchr",
    "strcmp",
    "strcpy",
    "strlen",
    "strncmp",
    "strncpy",
    "strstr",
    "strtol",
    "strtoul",
    "vfprintf",
    "vprintf",
    "vsnprintf",
];

/// Members the standard library's types also have. A call of one on something unknown is
/// more likely theirs than the project's.
const LIBRARY: &[&str] = &[
    "append",
    "assign",
    "at",
    "back",
    "begin",
    "c_str",
    "clear",
    "close",
    "compare",
    "count",
    "data",
    "emplace",
    "emplace_back",
    "empty",
    "end",
    "erase",
    "find",
    "flush",
    "front",
    "get",
    "insert",
    "join",
    "length",
    "load",
    "lock",
    "open",
    "pop_back",
    "push_back",
    "release",
    "reserve",
    "reset",
    "resize",
    "size",
    "store",
    "str",
    "substr",
    "swap",
    "unlock",
    "value",
    "what",
    "write",
];

pub(crate) fn extract(ast: &FileAst, outline: &[Declared]) -> Vec<RefDecl> {
    let mut reader = Reader {
        source: &ast.source,
        module: module_prefix(&ast.path),
        paths: outline.iter().map(|d| (d.node.id(), d)).collect(),
        found: Vec::new(),
        stack: Vec::new(),
        declaring: RefCell::default(),
    };
    let module = module_scope(&ast.path);
    let around = Around {
        symbol: &module,
        types: Vec::new(),
        locals: Rc::default(),
        is_code: false,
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
    /// The names of parameters and variables.
    locals: Rc<HashSet<&'t str>>,
    /// Whether it is inside a function.
    pub(crate) is_code: bool,
}

pub(crate) struct Reader<'t> {
    pub(crate) source: &'t str,
    pub(crate) module: String,
    paths: HashMap<usize, &'t Declared<'t>>,
    pub(crate) found: Vec<RefDecl>,
    /// The nodes being read, the innermost last.
    pub(crate) stack: Vec<Node<'t>>,
    /// What can declare something in each block that was looked at.
    pub(crate) declaring: RefCell<HashMap<usize, Rc<Vec<Node<'t>>>>>,
}

impl<'t> Reader<'t> {
    /// Whether this file has a function of this name.
    fn declares(&self, name: &str) -> bool {
        let mut own = self.paths.values();
        own.any(|d| d.path.rsplit("::").next() == Some(name))
    }

    fn refer(
        &mut self,
        around: &Around<'t>,
        kind: EdgeKind,
        name: &str,
        place: Place,
        given: Option<Vec<Given>>,
    ) {
        self.refer_with(around, kind, name, place, given, Vec::new());
    }

    /// A call with these arguments.
    fn refer_with(
        &mut self,
        around: &Around<'t>,
        kind: EdgeKind,
        name: &str,
        place: Place,
        given: Option<Vec<Given>>,
        arguments: Vec<Argument>,
    ) {
        let manner = match given {
            Some(_) => self.manner(&place),
            None => Manner::Unknown,
        };
        let is_telling = arguments
            .iter()
            .any(|argument| *argument != Argument::Value(Value::Unknown));
        let handed = is_telling.then(|| {
            Box::new(Handed {
                arguments,
                types: around.types.clone(),
                is_converting: true,
            })
        });
        self.found.push(RefDecl {
            from_qualified_path: around.symbol.to_string(),
            to_name: name.to_string(),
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

    fn read(&mut self, node: Node<'t>, around: &Around<'t>) {
        self.stack.push(node);
        self.read_inside(node, around);
        self.stack.pop();
    }

    fn read_inside(&mut self, node: Node<'t>, around: &Around<'t>) {
        let entered = self
            .paths
            .get(&node.id())
            .copied()
            .map(|declared| self.enter(node, declared, around));
        let around = entered.as_ref().unwrap_or(around);
        self.note(node, around);
        match node.kind() {
            "call_expression" => self.call(node, around),
            "new_expression" => {
                let given = node.child_by_field_name("arguments");
                if let Some(of) = node.child_by_field_name("type") {
                    self.construct(of, given, around);
                }
                self.children(node, around);
            }
            "field_initializer" => self.initializer(node, around),
            "field_expression" => {
                self.member(node, EdgeKind::References, None, Vec::new(), around);
            }
            "initializer_pair" => {
                self.designated(node, around);
                self.children(node, around);
            }
            "declaration" if around.is_code => self.declaration(node, around),
            "declaration" => {
                self.prototypes(node, around);
                self.children(node, around);
            }
            // A function of a class inside a function.
            "function_definition" if around.is_code && !self.paths.contains_key(&node.id()) => {
                let mut inner = around.clone();
                let locals = Rc::make_mut(&mut inner.locals);
                self.collect_locals(node, locals);
                self.children(node, &inner);
            }
            "init_declarator" => {
                if !around.is_code {
                    self.initialized(node, around);
                }
                if let Some(value) = node.child_by_field_name("value") {
                    self.read(value, around);
                }
            }
            "identifier" if is_value(node) => {
                let name = text(node, self.source);
                if !around.locals.contains(name) {
                    let place = Place::Bare(around.types.clone());
                    self.refer(around, EdgeKind::References, name, place, None);
                }
            }
            // `size_ + 1` can only read a member.
            "identifier" if around.is_code && !around.types.is_empty() => {
                let name = text(node, self.source);
                if !around.locals.contains(name) {
                    let place = Place::Field(around.types.clone());
                    self.refer(around, EdgeKind::References, name, place, None);
                }
            }
            "qualified_identifier" => {
                if let Some((place, name)) = self.qualified(node).filter(|_| is_value(node)) {
                    self.refer(around, EdgeKind::References, &name, place, None);
                }
            }
            "field_declaration" => {
                self.prototypes(node, around);
                self.children(node, around);
            }
            _ => self.children(node, around),
        }
    }

    fn children(&mut self, node: Node<'t>, around: &Around<'t>) {
        for child in named_children(node) {
            self.read(child, around);
        }
    }

    fn enter(
        &mut self,
        node: Node<'t>,
        declared: &'t Declared<'t>,
        around: &Around<'t>,
    ) -> Around<'t> {
        let mut entered = around.clone();
        entered.symbol = &declared.path;
        match declared.kind {
            NodeKind::Type => {
                let name = node.child_by_field_name("name");
                let name = name.map_or("", |n| text(n, self.source));
                let name = segments(name).join("::");
                let path = match entered.types.first() {
                    Some(outer) => format!("{outer}::{name}"),
                    None => name,
                };
                entered.types.insert(0, path);
                if let Some(bases) = child_of_kind(node, "base_class_clause") {
                    for base in named_children(bases)
                        .into_iter()
                        .filter(|b| is_class_name(*b))
                    {
                        if let Some(name) = segments(text(base, self.source)).last() {
                            let place = Place::Bare(Vec::new());
                            self.refer(&entered, EdgeKind::Extends, name, place, None);
                        }
                    }
                }
            }
            NodeKind::Function => {
                entered.is_code = true;
                let declarator = node
                    .child_by_field_name("declarator")
                    .and_then(function_declarator);
                let name = declarator.and_then(|d| d.child_by_field_name("declarator"));
                let name = name.map_or("", |n| text(n, self.source));
                // `void Table::Row::Add()` is code of both.
                let own = segments(name);
                for depth in 1..own.len() {
                    entered.types.insert(0, own[..depth].join("::"));
                }
                // A test can use what the class it names has.
                if macros::is_test_name(name) {
                    let given = declarator.map(|d| arguments_of_block(d, self.source));
                    let fixture = given.into_iter().flatten().next();
                    entered
                        .types
                        .extend(fixture.filter(|f| !f.starts_with('"')));
                }
                let mut locals = HashSet::new();
                self.collect_locals(node, &mut locals);
                entered.locals = Rc::new(locals);
            }
            _ => {}
        }
        entered
    }

    /// What the functions that `node` says there are have default values for.
    fn prototypes(&mut self, node: Node<'t>, around: &Around<'t>) {
        let mut cursor = node.walk();
        let functions: Vec<Node> = node
            .children_by_field_name("declarator", &mut cursor)
            .filter_map(function_declarator)
            .collect();
        for function in functions {
            let takes: Vec<Given> = parameters(function, self.source, true)
                .iter()
                .map(|p| match p.shape.is_optional {
                    Some(true) => Given::Omissible,
                    _ => Given::Argument("_".to_string()),
                })
                .collect();
            let name = function.child_by_field_name("declarator");
            let name = name.map(|n| segments(text(n, self.source)));
            if let Some(name) = name.as_ref().and_then(|n| n.last()) {
                if takes.contains(&Given::Omissible) {
                    self.refer(around, EdgeKind::HasType, name, Place::Unknown, Some(takes));
                }
            }
        }
    }

    fn call(&mut self, node: Node<'t>, around: &Around<'t>) {
        let arguments = node.child_by_field_name("arguments");
        let given = Some(given(arguments));
        let handed = self.handed(arguments);
        if let Some(callee) = node.child_by_field_name("function") {
            let named = match callee.kind() {
                "template_function" => callee.child_by_field_name("name").unwrap_or(callee),
                _ => callee,
            };
            match named.kind() {
                "identifier" => {
                    let name = text(named, self.source);
                    if !around.locals.contains(name) {
                        let is_library = C_LIBRARY.contains(&name) && !self.declares(name);
                        let place = match is_library {
                            true => Place::Named("std".to_string()),
                            false => Place::Bare(around.types.clone()),
                        };
                        self.refer_with(around, EdgeKind::Calls, name, place, given, handed);
                    }
                }
                "qualified_identifier" => {
                    if let Some((place, name)) = self.qualified(named) {
                        self.refer_with(around, EdgeKind::Calls, &name, place, given, handed);
                    }
                }
                "field_expression" => self.member(named, EdgeKind::Calls, given, handed, around),
                _ => self.read(named, around),
            }
        }
        if let Some(arguments) = arguments {
            self.read(arguments, around);
        }
    }

    /// `block->Read(1)`, or `block->size`, which gives nothing.
    fn member(
        &mut self,
        callee: Node<'t>,
        kind: EdgeKind,
        given: Option<Vec<Given>>,
        handed: Vec<Argument>,
        around: &Around<'t>,
    ) {
        let field = callee.child_by_field_name("field");
        let of = callee.child_by_field_name("argument");
        let (Some(field), Some(of)) = (field, of) else {
            return self.children(callee, around);
        };
        let own = segments(text(field, self.source));
        if let Some((name, outer)) = own.split_last() {
            let place = match of.kind() {
                // `block->Base::Read(1)`
                _ if !outer.is_empty() => Place::Named(outer.join("::")),
                "this" => Place::Own(around.types.clone()),
                _ => {
                    let is_builtin = LIBRARY.contains(&name.as_str());
                    match self.receiver_here(callee) {
                        Value::Unknown if is_builtin => Place::Builtin,
                        Value::Unknown => Place::Unknown,
                        of => Place::On {
                            of: Box::new(of),
                            types: around.types.clone(),
                            is_builtin,
                        },
                    }
                }
            };
            self.refer_with(around, kind, name, place, given, handed);
        }
        self.read(of, around);
    }

    /// What stands in front of the last part of a name, and that part. Nothing for a name of
    /// the standard library.
    fn qualified(&self, node: Node<'t>) -> Option<(Place, String)> {
        let mut own = segments(text(node, self.source));
        if own.first().is_some_and(|first| first == "std") {
            return None;
        }
        let name = own.pop()?;
        let place = match own.is_empty() {
            true => Place::Bare(Vec::new()),
            false => Place::Named(own.join("::")),
        };
        Some((place, name))
    }

    /// A use of the type `of`, which the linker follows to the constructor taking
    /// `arguments`.
    fn construct(&mut self, of: Node<'t>, arguments: Option<Node<'t>>, around: &Around<'t>) {
        if !is_class_name(of) {
            return;
        }
        if let Some((place, name)) = self.qualified(of) {
            let given = Some(given(arguments));
            let handed = self.handed(arguments);
            self.refer_with(around, EdgeKind::Calls, &name, place, given, handed);
        }
    }

    /// `Block::Block(int limit) : Base(limit), size_(measure(limit)) {}`. What isn't the name
    /// of a type has no constructor and leads nowhere.
    fn initializer(&mut self, node: Node<'t>, around: &Around<'t>) {
        let children = named_children(node);
        if let [named, arguments, ..] = &children[..] {
            if let Some(name) = segments(text(*named, self.source)).last() {
                let place = Place::Named(name.clone());
                let given = Some(given(Some(*arguments)));
                let handed = self.handed(Some(*arguments));
                self.refer_with(around, EdgeKind::Calls, name, place, given, handed);
                let place = Place::Field(around.types.clone());
                self.refer(around, EdgeKind::References, name, place, None);
            }
            self.read(*arguments, around);
        }
    }

    /// `Block{.size = 1}`, and `Block block = {.size = 1};`.
    fn designated(&mut self, node: Node<'t>, around: &Around<'t>) {
        let name = node.child_by_field_name("designator");
        let name = name.and_then(|d| child_of_kind(d, "field_identifier"));
        let of = self
            .stack
            .iter()
            .rev()
            .skip(2)
            .find_map(|n| match n.kind() {
                "init_declarator" | "field_initializer" => None,
                _ => Some(
                    n.child_by_field_name("type")
                        .filter(|of| is_class_name(*of)),
                ),
            });
        if let (Some(name), Some(of)) = (name, of.flatten()) {
            let of = segments(text(of, self.source)).join("::");
            let place = Place::Field(vec![of]);
            let name = text(name, self.source);
            self.refer(around, EdgeKind::References, name, place, None);
        }
    }

    /// The variables of a function: `Slice text("abc", 3);`.
    fn declaration(&mut self, node: Node<'t>, around: &Around<'t>) {
        let of = node.child_by_field_name("type");
        let is_extern = child_of_kind(node, "storage_class_specifier")
            .is_some_and(|s| text(s, self.source) == "extern");
        let mut cursor = node.walk();
        let declarators: Vec<Node> = node
            .children_by_field_name("declarator", &mut cursor)
            .collect();
        for declarator in declarators {
            let Some(of) = of.filter(|_| !is_extern) else {
                continue;
            };
            match declarator.kind() {
                "identifier" => self.construct(of, None, around),
                "init_declarator" => self.initialized(declarator, around),
                "function_declarator" => self.maybe_variable(of, declarator, around),
                _ => {}
            }
        }
        self.children(node, around);
    }

    /// `Slice text(data);` and `Table table(Options());` could as well declare functions, but
    /// hardly ever do inside another function.
    fn maybe_variable(&mut self, of: Node<'t>, declarator: Node<'t>, around: &Around<'t>) {
        let list = declarator.child_by_field_name("parameters");
        let parameters = list.map(named_children).unwrap_or_default();
        let is_argument = |p: &Node| {
            let is_name = p.child_by_field_name("type").is_some_and(is_class_name);
            let declarator = p.child_by_field_name("declarator");
            is_name && declarator.is_none_or(|d| d.kind() == "abstract_function_declarator")
        };
        if parameters.is_empty() || !parameters.iter().all(is_argument) {
            return;
        }
        self.construct(of, list, around);
        for parameter in parameters {
            let Some(named) = parameter.child_by_field_name("type") else {
                continue;
            };
            let Some((place, name)) = self.qualified(named) else {
                continue;
            };
            if around.locals.contains(name.as_str()) {
                continue;
            }
            let place = match place {
                Place::Bare(_) => Place::Bare(around.types.clone()),
                _ => place,
            };
            let called = parameter.child_by_field_name("declarator");
            let (kind, given) = match called {
                Some(called) => (
                    EdgeKind::Calls,
                    Some(given(called.child_by_field_name("parameters"))),
                ),
                None => (EdgeKind::References, None),
            };
            self.refer(around, kind, &name, place, given);
        }
    }

    fn initialized(&mut self, declarator: Node<'t>, around: &Around<'t>) {
        let of = declarator
            .parent()
            .and_then(|p| p.child_by_field_name("type"));
        let value = declarator.child_by_field_name("value");
        let is_plain = declarator
            .child_by_field_name("declarator")
            .is_some_and(|d| matches!(d.kind(), "identifier" | "qualified_identifier"));
        let is_given =
            value.is_some_and(|v| matches!(v.kind(), "argument_list" | "initializer_list"));
        if let Some(of) = of.filter(|_| is_plain && is_given) {
            self.construct(of, value, around);
        }
    }

    /// Every name a function's code binds. A function of a class inside it has its own.
    fn collect_locals(&self, function: Node<'t>, locals: &mut HashSet<&'t str>) {
        let declarator = function.child_by_field_name("declarator");
        for part in named_children(function) {
            if Some(part) != declarator {
                self.collect_bound(part, locals);
            }
        }
        let list = declarator
            .and_then(function_declarator)
            .and_then(|d| d.child_by_field_name("parameters"));
        if let Some(list) = list {
            self.collect_bound(list, locals);
        }
    }

    fn collect_bound(&self, node: Node<'t>, locals: &mut HashSet<&'t str>) {
        if node.kind() == "function_definition" {
            return;
        }
        let mut cursor = node.walk();
        for declarator in node.children_by_field_name("declarator", &mut cursor) {
            if let Some(name) = declared_name(declarator) {
                locals.insert(text(name, self.source));
            }
        }
        if node.kind() == "structured_binding_declarator" {
            for name in named_children(node) {
                locals.insert(text(name, self.source));
            }
        }
        for child in named_children(node) {
            self.collect_bound(child, locals);
        }
    }
}

/// What a call gives.
pub(crate) fn given(arguments: Option<Node>) -> Vec<Given> {
    let arguments = arguments.map(named_children).unwrap_or_default();
    arguments
        .into_iter()
        .map(|argument| match argument.kind() {
            "parameter_pack_expansion" => Given::Spread,
            _ => Given::Argument("_".to_string()),
        })
        .collect()
}

/// Whether a name stands where a function can be handed on.
fn is_value(name: Node) -> bool {
    let Some(parent) = name.parent() else {
        return false;
    };
    match parent.kind() {
        "argument_list"
        | "initializer_list"
        | "return_statement"
        | "pointer_expression"
        | "conditional_expression" => true,
        "init_declarator" => parent.child_by_field_name("value") == Some(name),
        "assignment_expression" => parent.child_by_field_name("right") == Some(name),
        "field_declaration" | "optional_parameter_declaration" => {
            parent.child_by_field_name("default_value") == Some(name)
        }
        _ => false,
    }
}
