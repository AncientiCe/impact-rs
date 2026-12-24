//! What annotations and other places that name a type say, for the linker to follow (see
//! `impact_core::receivers`).

use impact_core::receivers::{Value, Written};
use tree_sitter::Node;

use crate::imports::{Meaning, Names};
use crate::{
    field_text, is_nesting, named_children, python_string_text, starts_uppercase, PythonAdapter,
};

/// The modules whose names are read as the types they stand for.
const TYPING: &[&str] = &[
    "typing",
    "typing_extensions",
    "collections",
    "collections::abc",
    "contextlib",
    "builtins",
];

/// The types that `typing` has a second name for.
const RENAMED: &[(&str, &str)] = &[
    ("List", "list"),
    ("Dict", "dict"),
    ("Set", "set"),
    ("FrozenSet", "frozenset"),
    ("Tuple", "tuple"),
    ("Type", "type"),
    ("Deque", "deque"),
    ("DefaultDict", "defaultdict"),
    ("Text", "str"),
    ("AnyStr", "str"),
    ("LiteralString", "str"),
];

/// Python's own types that need no import.
const BUILTIN: &[&str] = &[
    "bool",
    "bytearray",
    "bytes",
    "complex",
    "dict",
    "float",
    "frozenset",
    "int",
    "list",
    "memoryview",
    "range",
    "set",
    "slice",
    "str",
    "tuple",
    "type",
];

/// A type parameter, with what it has to be.
pub(crate) type Parameter = (String, Written);

/// Reads the types written in a file.
pub(crate) struct Types<'n> {
    pub(crate) names: &'n Names,
    /// The type variables the file makes.
    variables: Vec<Parameter>,
    /// The type parameters of the classes around, which the linker knows the meaning of.
    pub(crate) around: Vec<Vec<String>>,
    /// Those of the functions around.
    pub(crate) own: Vec<Vec<Parameter>>,
    /// Whether what is read is what a function gives: there a type variable is whatever the
    /// call makes of it, and not only its bound.
    pub(crate) is_result: bool,
}

impl<'n> Types<'n> {
    pub(crate) fn new(root: Node, source: &[u8], names: &'n Names) -> Self {
        let mut types = Self {
            names,
            variables: Vec::new(),
            around: Vec::new(),
            own: Vec::new(),
            is_result: false,
        };
        types.collect_variables(root, source);
        types
    }

    /// The type variables made here, also those under `if TYPE_CHECKING:`.
    fn collect_variables(&mut self, block: Node, source: &[u8]) {
        for statement in named_children(block) {
            if is_nesting(statement) {
                self.collect_variables(statement, source);
            }
            let assignment = Some(statement)
                .filter(|s| s.kind() == "expression_statement")
                .and_then(|s| s.named_child(0))
                .filter(|a| a.kind() == "assignment");
            let made = assignment.and_then(|a| {
                let name = field_text(a, "left", source)?;
                let call = a.child_by_field_name("right")?;
                self.is_variable(call, source)
                    .then(|| (name.to_string(), self.bound(call, source)))
            });
            self.variables.extend(made);
        }
    }

    /// Whether this is `TypeVar("T")` or the like.
    pub(crate) fn is_variable(&self, call: Node, source: &[u8]) -> bool {
        let function = call.child_by_field_name("function");
        let made = function.and_then(|f| self.typing_name(f, source));
        matches!(
            made.as_deref(),
            Some("TypeVar" | "ParamSpec" | "TypeVarTuple")
        )
    }

    fn bound(&self, call: Node, source: &[u8]) -> Written {
        let arguments = call.child_by_field_name("arguments").map(named_children);
        let bound = arguments.into_iter().flatten().find(|a| {
            a.kind() == "keyword_argument" && field_text(*a, "name", source) == Some("bound")
        });
        let bound = bound.and_then(|b| b.child_by_field_name("value"));
        bound.map_or(Written::Unknown, |b| self.written(b, source))
    }

    /// The type parameters in `[T, S: Base]` behind the name of a class or function.
    pub(crate) fn declared(&self, declaration: Node, source: &[u8]) -> Vec<Parameter> {
        let list = declaration.child_by_field_name("type_parameters");
        let each = list.map(named_children).into_iter().flatten();
        each.filter_map(|parameter| {
            let inner = parameter.named_child(0)?;
            let (name, bound) = match inner.kind() {
                "constrained_type" => {
                    let parts = named_children(inner);
                    let bound = parts.get(1).map(|b| self.written(*b, source));
                    (*parts.first()?, bound)
                }
                _ => (inner, None),
            };
            let name = name.utf8_text(source).ok()?.trim_start_matches('*');
            Some((name.to_string(), bound.unwrap_or(Written::Unknown)))
        })
        .collect()
    }

    /// The type variable that `def __enter__(self: T) -> T` has for the class itself.
    pub(crate) fn own_type(&self, first: Node, source: &[u8]) -> Option<Parameter> {
        let mut annotation = first.child_by_field_name("type")?;
        if let Some((_, arguments)) = generic(annotation) {
            annotation = *arguments.first()?;
        }
        let name = type_name(annotation, source)?;
        let mut known = self.own.iter().flatten().chain(&self.variables);
        known
            .any(|(own, _)| own == name)
            .then(|| (name.to_string(), named("Self", Vec::new())))
    }

    /// The type parameters a class has through its bases: `Store[T]`, `Generic[T]`.
    pub(crate) fn used_by_bases(&self, bases: &[Node], source: &[u8]) -> Vec<Parameter> {
        let mut found: Vec<Parameter> = Vec::new();
        for base in bases {
            let Some((outer, arguments)) = generic(*base) else {
                continue;
            };
            let outer = self.typing_name(outer, source);
            let lists_them = matches!(outer.as_deref(), Some("Generic" | "Protocol"));
            for argument in arguments {
                let Some(name) = type_name(argument, source) else {
                    continue;
                };
                let known = self.variables.iter().find(|(own, _)| own == name);
                let parameter = match known {
                    Some(known) => known.clone(),
                    None if lists_them => (name.to_string(), Written::Unknown),
                    None => continue,
                };
                if !found.iter().any(|(own, _)| own == name) {
                    found.push(parameter);
                }
            }
        }
        found
    }

    /// The name `typing` or a module like it has for this, or Python itself.
    pub(crate) fn typing_name(&self, node: Node, source: &[u8]) -> Option<String> {
        let name = match node.kind() {
            "identifier" => {
                let name = node.utf8_text(source).ok()?;
                match self.names.meaning(name) {
                    Meaning::Import(module, original) if TYPING.contains(&module.as_str()) => {
                        original
                    }
                    Meaning::Builtin if BUILTIN.contains(&name) => name,
                    _ => return None,
                }
            }
            "attribute" => {
                let module = self.module(node.child_by_field_name("object")?, source)?;
                let is_typing = TYPING.contains(&module.as_str());
                field_text(node, "attribute", source).filter(|_| is_typing)?
            }
            "type" => return self.typing_name(node.named_child(0)?, source),
            _ => return None,
        };
        let renamed = RENAMED.iter().find(|(other, _)| *other == name);
        Some(renamed.map_or(name, |(_, own)| own).to_string())
    }

    /// The module that `shop` or `shop.cart` is, if an `import` says that it is one.
    pub(crate) fn module(&self, node: Node, source: &[u8]) -> Option<String> {
        match node.kind() {
            "identifier" => match self.names.meaning(node.utf8_text(source).ok()?) {
                Meaning::Module(module) => Some(module.to_string()),
                _ => None,
            },
            "attribute" => {
                let outer = self.module(node.child_by_field_name("object")?, source)?;
                let name = field_text(node, "attribute", source)?;
                let path = format!("{outer}::{name}");
                TYPING.contains(&path.as_str()).then_some(path)
            }
            _ => None,
        }
    }

    /// What something annotated like this is.
    pub(crate) fn annotated(&self, annotation: Node, source: &[u8]) -> Value {
        if let Some(inner) = quoted(annotation, source) {
            return parsed(&inner, |node, source| self.annotated(node, source))
                .unwrap_or(Value::Unknown);
        }
        if annotation.kind() == "type" {
            let inner = annotation.named_child(0);
            return inner.map_or(Value::Unknown, |inner| self.annotated(inner, source));
        }
        let Some((outer, arguments)) = generic(annotation) else {
            return of(self.written(annotation, source));
        };
        let first = arguments.first();
        match self.typing_name(outer, source).as_deref() {
            Some("type") => match first.map(|a| self.written(*a, source)) {
                None | Some(Written::Unknown) => Value::Unknown,
                Some(written) => Value::Type(written),
            },
            Some(name) if is_transparent(name) => {
                first.map_or(Value::Unknown, |a| self.annotated(*a, source))
            }
            _ => of(self.written(annotation, source)),
        }
    }

    /// What `rows = []  # type: List[Row]` says that `rows` is.
    pub(crate) fn commented(&self, assignment: Node, source: &[u8]) -> Option<Value> {
        let statement = assignment.parent()?;
        let comment = statement.next_named_sibling()?;
        let is_beside = comment.kind() == "comment"
            && comment.start_position().row == statement.end_position().row;
        let text = comment.utf8_text(source).ok().filter(|_| is_beside)?;
        let said = text.trim_start_matches('#').trim_start();
        let said = said.strip_prefix("type:")?.split('#').next()?.trim();
        if said.starts_with("ignore") {
            return None;
        }
        parsed(said, |node, source| self.annotated(node, source))
    }

    pub(crate) fn written(&self, node: Node, source: &[u8]) -> Written {
        if let Some(inner) = quoted(node, source) {
            return parsed(&inner, |node, source| self.written(node, source))
                .unwrap_or(Written::Unknown);
        }
        if let Some((outer, arguments)) = generic(node) {
            return self.generic(outer, &arguments, source);
        }
        match node.kind() {
            "type" | "parenthesized_expression" => node
                .named_child(0)
                .map_or(Written::Unknown, |inner| self.written(inner, source)),
            "none" => named("None", Vec::new()),
            "identifier" => self.by_name(node, source),
            "attribute" | "member_type" => self
                .typing_name(node, source)
                .map(|name| typing(&name))
                .or_else(|| self.dotted(node, source))
                .unwrap_or(Written::Unknown),
            "binary_operator" | "union_type" => {
                let all = named_children(node).into_iter();
                one_of(all.map(|part| self.written(part, source)).collect())
            }
            _ => Written::Unknown,
        }
    }

    fn by_name(&self, node: Node, source: &[u8]) -> Written {
        let Ok(name) = node.utf8_text(source) else {
            return Written::Unknown;
        };
        let own = self.own.iter().rev().flatten();
        if let Some((_, bound)) = own.chain(&self.variables).find(|(own, _)| own == name) {
            let is_around = self.around.iter().flatten().any(|own| own == name);
            return match is_around {
                true => named(name, Vec::new()),
                false if self.is_result && *bound != named("Self", Vec::new()) => Written::Unknown,
                false => bound.clone(),
            };
        }
        if self.around.iter().flatten().any(|own| own == name) {
            return named(name, Vec::new());
        }
        if let Some(name) = self.typing_name(node, source) {
            return typing(&name);
        }
        match self.names.meaning(name) {
            Meaning::Import(module, original) => {
                Written::In(module, original.to_string(), Vec::new())
            }
            Meaning::Own => {
                let module = self.names.scope.module();
                Written::In(module.to_string(), name.to_string(), Vec::new())
            }
            Meaning::Builtin
                if ["Error", "Exception", "Exit", "Interrupt", "Warning"]
                    .iter()
                    .any(|end| name.ends_with(end)) =>
            {
                named(name, Vec::new())
            }
            _ => Written::Unknown,
        }
    }

    /// `models.Order`, `shop.models.Order`, `Order.Line`.
    fn dotted(&self, node: Node, source: &[u8]) -> Option<Written> {
        let text = node.utf8_text(source).ok()?;
        let (head, rest) = text.split_once('.')?;
        let (module, inner) = match self.names.meaning(head) {
            Meaning::Module(module) => (module.to_string(), None),
            Meaning::Import(module, name) if starts_uppercase(name) => (module, Some(name)),
            Meaning::Import(module, name) => (join(&module, name), None),
            Meaning::Own => (self.names.scope.module().to_string(), Some(head)),
            _ => return None,
        };
        // Modules are lowercase and classes aren't.
        let mut path = module;
        let mut class: Vec<&str> = inner.into_iter().collect();
        for part in rest.split('.') {
            match class.is_empty() && !starts_uppercase(part) {
                true => path = join(&path, part),
                false => class.push(part),
            }
        }
        if class.is_empty() {
            let (outer, last) = path.rsplit_once("::")?;
            return Some(Written::In(outer.to_string(), last.to_string(), Vec::new()));
        }
        Some(Written::In(path, class.join("::"), Vec::new()))
    }

    fn generic(&self, outer: Node, arguments: &[Node], source: &[u8]) -> Written {
        let each = || -> Vec<Written> {
            let each = arguments.iter().map(|a| self.written(*a, source));
            each.collect()
        };
        let first = || {
            let first = arguments.first();
            first.map_or(Written::Unknown, |a| self.written(*a, source))
        };
        let Some(name) = self.typing_name(outer, source) else {
            return match self.written(outer, source) {
                Written::In(module, name, _) => Written::In(module, name, each()),
                Written::Named(name, _) => Written::Named(name, each()),
                other => other,
            };
        };
        match name.as_str() {
            _ if is_transparent(&name) => first(),
            "Optional" => one_of(vec![first(), named("None", Vec::new())]),
            "Union" => one_of(each()),
            // What `await` gives is what these are.
            "Awaitable" => first(),
            "Coroutine" => each().pop().unwrap_or(Written::Unknown),
            "Literal" => named("", Vec::new()),
            "TypeGuard" | "TypeIs" => named("bool", Vec::new()),
            // One of these is a type itself, which can only be said of a whole annotation.
            "type" => Written::Unknown,
            "Callable" => Written::Function(
                Vec::new(),
                Box::new(each().pop().unwrap_or(Written::Unknown)),
            ),
            "tuple" => match arguments {
                [_, rest] if rest.kind() == "ellipsis" || is_ellipsis(*rest, source) => {
                    named("tuple", vec![first()])
                }
                _ => Written::Tuple(each().into_iter().map(|w| (String::new(), w)).collect()),
            },
            _ => named(&name, each()),
        }
    }
}

/// Whether `name[X]` is just an `X`.
fn is_transparent(name: &str) -> bool {
    matches!(
        name,
        "Annotated" | "ClassVar" | "Final" | "InitVar" | "Required" | "NotRequired" | "ReadOnly"
    )
}

/// The type `typing` has under this name, written without anything behind it.
fn typing(name: &str) -> Written {
    match name {
        "Any" | "Callable" | "type" | "Optional" | "Union" => Written::Unknown,
        _ if is_transparent(name) => Written::Unknown,
        "Hashable" | "Sized" => Written::Unknown,
        _ => named(name, Vec::new()),
    }
}

pub(crate) fn named(name: &str, arguments: Vec<Written>) -> Written {
    Written::Named(name.to_string(), arguments)
}

fn of(written: Written) -> Value {
    match written {
        Written::Unknown => Value::Unknown,
        written => Value::Of(written),
    }
}

/// One of these, leaving out `None`, which has no members.
pub(crate) fn one_of(all: Vec<Written>) -> Written {
    let none = named("None", Vec::new());
    let mut found: Vec<Written> = Vec::new();
    for one in all {
        let several = match one {
            Written::OneOf(several) => several,
            one => vec![one],
        };
        for one in several {
            if one != none && !found.contains(&one) {
                found.push(one);
            }
        }
    }
    match found.len() {
        0 => none,
        1 => found.remove(0),
        _ => Written::OneOf(found),
    }
}

pub(crate) fn join(module: &str, name: &str) -> String {
    match module.is_empty() {
        true => name.to_string(),
        false => format!("{module}::{name}"),
    }
}

/// `list` and `[Order]` of `list[Order]`, which is parsed in two ways.
fn generic(node: Node) -> Option<(Node, Vec<Node>)> {
    match node.kind() {
        "type" => generic(node.named_child(0)?),
        "generic_type" => {
            let parts = named_children(node);
            let arguments = parts.get(1).copied().map(named_children);
            Some((*parts.first()?, arguments.unwrap_or_default()))
        }
        "subscript" => {
            let mut cursor = node.walk();
            let arguments = node.children_by_field_name("subscript", &mut cursor);
            Some((node.child_by_field_name("value")?, arguments.collect()))
        }
        _ => None,
    }
}

fn type_name<'s>(node: Node, source: &'s [u8]) -> Option<&'s str> {
    match node.kind() {
        "type" => type_name(node.named_child(0)?, source),
        "identifier" => node.utf8_text(source).ok(),
        _ => None,
    }
}

fn is_ellipsis(node: Node, source: &[u8]) -> bool {
    node.utf8_text(source) == Ok("...")
}

/// The annotation inside a string.
fn quoted(node: Node, source: &[u8]) -> Option<String> {
    match node.kind() {
        "type" => quoted(node.named_child(0)?, source),
        _ => python_string_text(node, source),
    }
}

/// What `read` makes of an expression written like this.
fn parsed<T>(text: &str, read: impl Fn(Node, &[u8]) -> T) -> Option<T> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&PythonAdapter::language()).ok()?;
    let text = text.trim();
    let tree = parser.parse(text, None)?;
    let expression = tree.root_node().named_child(0)?.named_child(0)?;
    // A string in a string would never end.
    (expression.kind() != "string").then(|| read(expression, text.as_bytes()))
}
