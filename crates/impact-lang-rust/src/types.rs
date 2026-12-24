//! Types as the code writes them, for the linker to find (see `impact_core::followed`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use impact_core::receivers::Written;
use tree_sitter::Node;

use crate::field_text;
use crate::names::{Named, Names};
use crate::references::{path_segments, starts_uppercase};

/// Who a type is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum View {
    /// The code inside, for which a type parameter is what its bounds say.
    Inside,
    /// Whoever uses the declaration, for whom it is whatever they give.
    Outside,
}

/// The type parameters in sight, the outer ones first, with what each stands for.
pub(crate) type Parameters = Rc<Vec<(String, Written)>>;

pub(crate) struct Types<'a> {
    pub(crate) source: &'a [u8],
    pub(crate) names: &'a Names,
    known: RefCell<HashMap<(usize, View), Parameters>>,
}

/// The library's name for what `Written::Named` calls a tuple.
pub(crate) const TUPLE: &str = "tuple";

/// Traits that don't make a type say what their functions give.
const CLOSED: &[&str] = &[
    "AsMut",
    "AsRef",
    "Borrow",
    "BufRead",
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Deref",
    "Display",
    "Eq",
    "Error",
    "Hash",
    "Into",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Read",
    "Seek",
    "Send",
    "Serialize",
    "Serializer",
    "Sized",
    "Sync",
    "ToString",
    "Unpin",
    "Write",
];

pub(crate) fn named_children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    let children = node.named_children(&mut cursor);
    children
        .filter(|c| {
            !matches!(
                c.kind(),
                "line_comment" | "block_comment" | "attribute_item"
            )
        })
        .collect()
}

/// The type of what gives nothing.
pub(crate) const UNIT: &str = "()";

pub(crate) fn plain(name: &str) -> Written {
    Written::Named(name.to_string(), Vec::new())
}

fn is_closed(of: &Written) -> bool {
    matches!(of, Written::Named(name, _) | Written::In(_, name, _) if CLOSED.contains(&name.as_str()))
}

impl<'a> Types<'a> {
    pub(crate) fn new(source: &'a [u8], names: &'a Names) -> Self {
        Self {
            source,
            names,
            known: RefCell::new(HashMap::new()),
        }
    }

    pub(crate) fn text(&self, node: Node) -> &'a str {
        node.utf8_text(self.source).unwrap_or_default()
    }

    /// The type `node`, as the code right there means it.
    pub(crate) fn here(&self, node: Node, view: View) -> Written {
        self.written(node, &self.parameters(node, view))
    }

    /// The type parameters in sight at `node`.
    pub(crate) fn parameters(&self, node: Node, view: View) -> Parameters {
        let mut around = Some(node);
        while let Some(one) = around {
            if matches!(
                one.kind(),
                "function_item"
                    | "function_signature_item"
                    | "impl_item"
                    | "trait_item"
                    | "struct_item"
                    | "enum_item"
                    | "union_item"
                    | "type_item"
            ) {
                return self.parameters_in(one, view);
            }
            around = one.parent();
        }
        Rc::default()
    }

    /// Those in sight inside `declaration`.
    fn parameters_in(&self, declaration: Node, view: View) -> Parameters {
        let key = (declaration.id(), view);
        if let Some(known) = self.known.borrow().get(&key) {
            return known.clone();
        }
        let mut all = match declaration.parent() {
            Some(outer) => self.parameters(outer, view).to_vec(),
            None => Vec::new(),
        };
        let own = self.names_of(declaration);
        let first = all.len();
        let is_function = declaration.kind().starts_with("function");
        // The arguments of the type say what these stand for.
        let of_type = match declaration.kind() {
            "impl_item" => self.arguments_named(declaration),
            _ => own.clone(),
        };
        let is_open = |name: &String| {
            view == View::Outside && !is_function && of_type.contains(name) && !name.is_empty()
        };
        // Bounds can name the others.
        for name in &own {
            let stands_for = match is_open(name) {
                true => plain(name),
                false => Written::Unknown,
            };
            all.push((name.clone(), stands_for));
        }
        // In `impl<T> Shout for T` it is the type itself.
        let every = declaration.child_by_field_name("type");
        let every = every.map(|of| self.text(without_references(of)));
        let every = every.filter(|_| declaration.kind() == "impl_item");
        for (at, name) in own.iter().enumerate() {
            let bounds = self.bounds_of(declaration, name, &all);
            let stands_for = match (view, bounds) {
                (_, function @ Written::Function(..)) => function,
                (View::Outside, _) if every == Some(name) => plain("Self"),
                (View::Outside, _) => continue,
                (View::Inside, bounds) => bounds,
            };
            all[first + at].1 = stands_for;
        }
        let all = Rc::new(all);
        self.known.borrow_mut().insert(key, all.clone());
        all
    }

    /// The names of a declaration's own type parameters.
    pub(crate) fn names_of(&self, declaration: Node) -> Vec<String> {
        let list = declaration.child_by_field_name("type_parameters");
        let list = list.map(named_children).into_iter().flatten();
        list.filter(|p| matches!(p.kind(), "type_parameter" | "const_parameter"))
            .filter_map(|p| field_text(p, "name", self.source))
            .map(str::to_string)
            .collect()
    }

    /// What an `impl` calls the type parameters of the type it is for, in the order the type
    /// has them. Those it gives something else have no name.
    pub(crate) fn arguments_named(&self, item: Node) -> Vec<String> {
        let own = self.names_of(item);
        let of = item.child_by_field_name("type").map(without_references);
        let given = of.and_then(|of| of.child_by_field_name("type_arguments"));
        let given = given.map(named_children).into_iter().flatten();
        given
            .filter(|a| a.kind() != "lifetime")
            .map(|a| self.text(a).to_string())
            .map(|name| match own.contains(&name) {
                true => name,
                false => String::new(),
            })
            .collect()
    }

    /// What the type parameter `name` has to be.
    fn bounds_of(
        &self,
        declaration: Node,
        name: &str,
        parameters: &[(String, Written)],
    ) -> Written {
        let list = declaration.child_by_field_name("type_parameters");
        let list = list.map(named_children).into_iter().flatten();
        let own = list
            .filter(|p| field_text(*p, "name", self.source) == Some(name))
            .filter_map(|p| p.child_by_field_name("bounds"));
        let mut cursor = declaration.walk();
        let clause = declaration
            .children(&mut cursor)
            .find(|c| c.kind() == "where_clause");
        let clause = clause.map(named_children).into_iter().flatten();
        let further = clause
            .filter(|p| field_text(*p, "left", self.source) == Some(name))
            .filter_map(|p| p.child_by_field_name("bounds"));
        let bounds = own.chain(further).flat_map(named_children);
        self.all_of(bounds.collect(), parameters)
    }

    /// Something that has all of these traits.
    pub(crate) fn all_of(&self, bounds: Vec<Node>, parameters: &[(String, Written)]) -> Written {
        let mut all = Vec::new();
        for bound in bounds {
            self.add_bound(bound, parameters, &mut all);
        }
        let function = all.iter().position(|b| matches!(b, Written::Function(..)));
        match function {
            Some(at) => all.swap_remove(at),
            None if all.len() == 1 => all.remove(0),
            None => Written::All(all),
        }
    }

    fn add_bound(&self, bound: Node, parameters: &[(String, Written)], all: &mut Vec<Written>) {
        match bound.kind() {
            "lifetime" | "removed_trait_bound" | "use_bounds" => {}
            "bounded_type" => {
                for part in named_children(bound) {
                    self.add_bound(part, parameters, all);
                }
            }
            "higher_ranked_trait_bound" => {
                if let Some(of) = bound.child_by_field_name("type") {
                    self.add_bound(of, parameters, all);
                }
            }
            _ => all.push(match self.written(bound, parameters) {
                written @ (Written::Named(..) | Written::In(..)) if is_closed(&written) => written,
                // What the type behind it really is, and so what it gives, stays open.
                Written::Named(name, mut arguments) => {
                    arguments.push(Written::Unknown);
                    Written::Named(name, arguments)
                }
                Written::In(module, name, mut arguments) => {
                    arguments.push(Written::Unknown);
                    Written::In(module, name, arguments)
                }
                other => other,
            }),
        }
    }

    pub(crate) fn written(&self, node: Node, parameters: &[(String, Written)]) -> Written {
        let field = |name: &str| node.child_by_field_name(name);
        let inner = |of: Option<Node>| match of {
            Some(of) => self.written(of, parameters),
            None => Written::Unknown,
        };
        match node.kind() {
            "reference_type" | "pointer_type" => inner(field("type")),
            "primitive_type" => plain(self.text(node)),
            "unit_type" => plain(UNIT),
            "type_identifier" | "identifier" => {
                self.by_name(self.text(node), Vec::new(), node, parameters)
            }
            "generic_type" => {
                let given = field("type_arguments").map(named_children);
                let given = given.into_iter().flatten().filter(|a| {
                    !matches!(
                        a.kind(),
                        "lifetime" | "trait_bounds" | "block" | "integer_literal"
                    )
                });
                let arguments = given.map(|a| match a.kind() {
                    "type_binding" => inner(a.child_by_field_name("type")),
                    _ => self.written(a, parameters),
                });
                let arguments = arguments.collect();
                match field("type") {
                    Some(of) if of.kind().starts_with("scoped") => {
                        self.by_path(of, arguments, parameters)
                    }
                    Some(of) => self.by_name(self.text(of), arguments, node, parameters),
                    None => Written::Unknown,
                }
            }
            "scoped_type_identifier" | "scoped_identifier" => {
                self.by_path(node, Vec::new(), parameters)
            }
            "tuple_type" => {
                let parts = named_children(node).into_iter();
                let parts = parts.map(|part| self.written(part, parameters));
                Written::Named(TUPLE.to_string(), parts.collect())
            }
            "array_type" => Written::Named("Array".to_string(), vec![inner(field("element"))]),
            "function_type" => {
                let takes = field("parameters").map(named_children);
                let takes = takes.into_iter().flatten().map(|p| match p.kind() {
                    "parameter" => inner(p.child_by_field_name("type")),
                    _ => self.written(p, parameters),
                });
                let gives = match field("return_type") {
                    Some(gives) => self.written(gives, parameters),
                    None => plain(UNIT),
                };
                Written::Function(takes.collect(), Box::new(gives))
            }
            "abstract_type" | "dynamic_type" => {
                self.all_of(field("trait").into_iter().collect(), parameters)
            }
            // `dyn Named + Send` is one of these around the `dyn Named`.
            "bounded_type" => {
                let parts = named_children(node).into_iter();
                let first = parts.filter(|p| p.kind() != "lifetime").map(|p| {
                    let written = self.written(p, parameters);
                    (p.kind().ends_with("_type"), written)
                });
                let mut first: Vec<(bool, Written)> = first.collect();
                first.sort_by_key(|(is_main, _)| !is_main);
                match first.is_empty() {
                    true => Written::Unknown,
                    false => first.remove(0).1,
                }
            }
            _ => Written::Unknown,
        }
    }

    /// The type called `name` by the code at `at`.
    pub(crate) fn by_name(
        &self,
        name: &str,
        arguments: Vec<Written>,
        at: Node,
        parameters: &[(String, Written)],
    ) -> Written {
        if name == "Self" {
            return plain("Self");
        }
        if let Some((_, stands_for)) = parameters.iter().rev().find(|(own, _)| own == name) {
            return stands_for.clone();
        }
        match self.names.find(name, at.start_byte()) {
            Named::In(module, name) => Written::In(module, name, arguments),
            // Not indexed, and not the one from elsewhere that is called the same.
            Named::Local => Written::Named(format!("{name} here"), arguments),
            Named::Outside => Written::Named(name.to_string(), arguments),
        }
    }

    fn by_path(
        &self,
        path: Node,
        arguments: Vec<Written>,
        parameters: &[(String, Written)],
    ) -> Written {
        let (Some(of), Some(name)) = (
            path.child_by_field_name("path"),
            field_text(path, "name", self.source),
        ) else {
            return Written::Unknown;
        };
        let mut segments = Vec::new();
        path_segments(of, self.source, &mut segments);
        self.in_path(&segments, name, arguments, path, parameters)
    }

    /// The type `name` behind the path `segments`.
    pub(crate) fn in_path(
        &self,
        segments: &[String],
        name: &str,
        arguments: Vec<Written>,
        at: Node,
        parameters: &[(String, Written)],
    ) -> Written {
        let is_parameter = |s: &String| parameters.iter().any(|(own, _)| own == s);
        match segments {
            [own] if own == "Self" => plain(&format!("Self::{name}")),
            // `T::Item`, `<T as Named>::Name`
            [first, ..] if is_parameter(first) || first.starts_with('<') => Written::Unknown,
            [.., last] if starts_uppercase(last) => Written::Unknown,
            _ => match self.names.module_at(segments, at.start_byte()) {
                Some(module) => Written::In(module, name.to_string(), arguments),
                None => Written::Unknown,
            },
        }
    }
}

/// `Row` of `&mut Row`.
pub(crate) fn without_references(of: Node) -> Node {
    match of.child_by_field_name("type") {
        Some(inner) if of.kind() == "reference_type" => without_references(inner),
        _ => of,
    }
}
