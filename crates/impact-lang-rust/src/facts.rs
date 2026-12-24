//! What the declarations of a file say about types (see `impact_core::followed`).

use std::collections::HashMap;

use impact_core::receivers::{Fact, Says, Value, Written};
use impact_core::{EdgeKind, ParameterShape, RefDecl, RefTarget};
use tree_sitter::Node;

use crate::methods::{impl_type_name, Methods};
use crate::types::{named_children, plain, without_references, Types, View};
use crate::{field_text, join_path};

pub(crate) struct Facts<'a> {
    types: &'a Types<'a>,
    /// A symbol of the file, which the linker knows the file by.
    from: String,
    found: Vec<RefDecl>,
}

/// The facts of the file whose tree `root` is, which has the symbol `from`.
pub(crate) fn facts(
    types: &Types,
    root: Node,
    prefix: &str,
    methods: &Methods,
    from: &str,
) -> Vec<RefDecl> {
    let mut facts = Facts {
        types,
        from: from.to_string(),
        found: Vec::new(),
    };
    facts.items(root, prefix, &[]);
    for method in methods.all.iter().filter(|m| m.body.is_some()) {
        let place = method.base.rsplit_once("::").map_or("", |(place, _)| place);
        let module = types.names.module(method.node.start_byte());
        let of = types.by_name(method.type_name, Vec::new(), method.node, &[]);
        facts.place(module, &format!("::{place}"), of);
    }
    facts.settle();
    facts.found
}

fn shape() -> ParameterShape {
    ParameterShape {
        label: "_".to_string(),
        is_optional: Some(false),
        is_variadic: false,
        is_function: false,
        is_async: false,
    }
}

impl<'a> Facts<'a> {
    fn add(&mut self, module: &str, around: &[String], name: &str, says: Says) {
        self.found.push(RefDecl {
            from_qualified_path: self.from.clone(),
            to_name: name.to_string(),
            kind: EdgeKind::HasType,
            to_target: RefTarget::Fact(Box::new(Fact {
                module: module.to_string(),
                types: around.to_vec(),
                says,
            })),
        });
    }

    /// Says which type the members at `place` belong to.
    fn place(&mut self, module: &str, place: &str, of: Written) {
        let name = place.rsplit("::").next().unwrap_or(place).to_string();
        self.add(module, &[place.to_string()], &name, Says::Means(of));
    }

    /// Where a type has one name for several types, as `Output` for each version of a trait,
    /// nothing is known about it.
    fn settle(&mut self) {
        let mut known: HashMap<(String, String), Option<Written>> = HashMap::new();
        let key = |r: &RefDecl| match &r.to_target {
            RefTarget::Fact(fact) => match (&fact.says, fact.types.first()) {
                (Says::Means(of), Some(place)) => {
                    Some(((place.clone(), r.to_name.clone()), of.clone()))
                }
                _ => None,
            },
            _ => None,
        };
        for (key, of) in self.found.iter().filter_map(key) {
            let same = known.entry(key).or_insert_with(|| Some(of.clone()));
            if same.as_ref() != Some(&of) {
                *same = None;
            }
        }
        for r in &mut self.found {
            let is_unclear = key(r).is_some_and(|(key, _)| known.get(&key) == Some(&None));
            if let (true, RefTarget::Fact(fact)) = (is_unclear, &mut r.to_target) {
                fact.says = Says::Means(Written::Unknown);
            }
        }
    }

    fn items(&mut self, node: Node<'a>, prefix: &str, around: &[String]) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.item(child, prefix, around);
        }
    }

    fn item(&mut self, node: Node<'a>, prefix: &str, around: &[String]) {
        let types = self.types;
        let field = |name: &str| node.child_by_field_name(name);
        let written = |of: Node| types.here(of, View::Outside);
        let name = field_text(node, "name", types.source).unwrap_or_default();
        let module = types.names.module(node.start_byte()).to_string();
        let module = module.as_str();
        match node.kind() {
            "mod_item" => {
                if let Some(body) = field("body") {
                    self.items(body, &join_path(prefix, name), &[]);
                }
            }
            "struct_item" | "enum_item" | "union_item" => {
                let own = [format!("::{}", join_path(prefix, name))];
                let parameters = open(types.names_of(node));
                self.add(module, &own, name, Says::Extends(parameters, Vec::new()));
                if is_derived(node, types.source, "Default") {
                    let made = Value::Of(plain("Self"));
                    self.add(module, &own, "default", Says::Gives(Vec::new(), made));
                }
                let Some(body) = field("body") else {
                    return;
                };
                if node.kind() != "enum_item" {
                    self.fields(body, module, &own, "");
                    return;
                }
                for variant in named_children(body) {
                    let name = field_text(variant, "name", types.source).unwrap_or_default();
                    let made = Value::Of(plain("Self"));
                    let Some(body) = variant.child_by_field_name("body") else {
                        self.add(module, &own, name, Says::Holds(made));
                        continue;
                    };
                    let takes = self.fields(body, module, &own, &format!("{name}."));
                    self.add(module, &own, name, Says::Gives(takes, made));
                }
            }
            "trait_item" => {
                let own = [format!("::{}", join_path(prefix, name))];
                let parameters = open(types.names_of(node));
                let bounds = field("bounds").map(named_children).unwrap_or_default();
                let inside = types.parameters(node, View::Outside);
                let extended = match types.all_of(bounds, &inside) {
                    Written::All(all) => all,
                    one => vec![one],
                };
                self.add(module, &own, name, Says::Extends(parameters, extended));
                if let Some(body) = field("body") {
                    self.items(body, prefix, &own);
                }
            }
            "impl_item" => {
                let (Some(type_name), Some(of)) =
                    (impl_type_name(node, types.source), field("type"))
                else {
                    return;
                };
                let place = format!("::{}", join_path(prefix, type_name));
                let is_every = types
                    .names_of(node)
                    .iter()
                    .any(|own| own == types.text(without_references(of)));
                let meant = match is_every {
                    true => Written::Any,
                    false => without_arguments(written(of)),
                };
                self.place(module, &place, meant);
                let own = [place];
                let parameters = open(types.arguments_named(node));
                let extended = field("trait").map(|of| {
                    let mut extended = written(of);
                    // `Iterator<Item = Row>`
                    if let Written::Named(_, arguments) | Written::In(_, _, arguments) =
                        &mut extended
                    {
                        let inner = field("body").map(named_children).into_iter().flatten();
                        let inner = inner.filter(|c| c.kind() == "type_item");
                        arguments.extend(
                            inner
                                .filter_map(|c| c.child_by_field_name("type"))
                                .map(written),
                        );
                        arguments.push(Written::Unknown);
                    }
                    extended
                });
                let extended = extended.into_iter().collect();
                self.add(module, &own, type_name, Says::Extends(parameters, extended));
                if let Some(body) = field("body") {
                    self.items(body, prefix, &own);
                }
            }
            "function_item" | "function_signature_item" => {
                let takes = field("parameters").map(named_children);
                let takes = takes.into_iter().flatten();
                let takes = takes.filter_map(|p| p.child_by_field_name("type"));
                let takes = takes.map(|of| (shape(), written(of))).collect();
                let gives = field("return_type").map_or(plain(""), written);
                let mut cursor = node.walk();
                let is_async = node
                    .children(&mut cursor)
                    .any(|c| c.kind() == "function_modifiers" && types.text(c).contains("async"));
                let gives = match is_async {
                    true => Written::Named("Future".to_string(), vec![gives]),
                    false => gives,
                };
                self.add(module, around, name, Says::Gives(takes, Value::Of(gives)));
            }
            "const_item" | "static_item" => {
                if let Some(of) = field("type") {
                    let holds = Says::Holds(Value::Of(written(of)));
                    self.add(module, around, name, holds);
                }
            }
            "type_item" => {
                if let Some(of) = field("type") {
                    let of = self.alias(node, of);
                    self.add(module, around, name, Says::Means(of));
                }
            }
            "associated_type" => {
                let of = field("bounds").map_or(Written::Unknown, |bounds| {
                    let inside = types.parameters(node, View::Outside);
                    types.all_of(named_children(bounds), &inside)
                });
                self.add(module, around, name, Says::Means(of));
            }
            _ => {}
        }
    }

    /// What another name for a type means. In `type Outcome<T> = Result<T, Broken>` the type
    /// is made with what the name is given.
    fn alias(&self, item: Node<'a>, of: Node<'a>) -> Written {
        let own = self.types.names_of(item);
        let given = of.child_by_field_name("type_arguments").map(named_children);
        let given = given
            .into_iter()
            .flatten()
            .filter(|a| a.kind() != "lifetime");
        let given: Vec<&str> = given.map(|a| self.types.text(a)).collect();
        let is_handed_on = !own.is_empty() && given.iter().zip(&own).all(|(a, b)| a == b);
        let mut parameters = self.types.parameters(item, View::Outside).to_vec();
        let ordinary = |name: &str| {
            let list = item.child_by_field_name("type_parameters");
            let mut list = list.map(named_children).into_iter().flatten();
            let own = list.find(|p| field_text(*p, "name", self.types.source) == Some(name))?;
            own.child_by_field_name("default_type")
        };
        let mut has_ordinary = false;
        for (name, stands_for) in &mut parameters {
            if own.contains(name) {
                *stands_for = Written::Unknown;
                if let Some(of) = ordinary(name) {
                    has_ordinary = true;
                    *stands_for = self.types.here(of, View::Outside);
                }
            }
        }
        let of = self.types.written(of, &parameters);
        // `type Request<T = Body>` nearly always is one of a `Body`.
        match is_handed_on && !has_ordinary && given.len() >= own.len() {
            true => without_arguments(of),
            false => of,
        }
    }

    /// Notes the fields in `body`, with `case` in front of their names, and gives what they
    /// hold.
    fn fields(
        &mut self,
        body: Node<'a>,
        module: &str,
        own: &[String],
        case: &str,
    ) -> Vec<(ParameterShape, Written)> {
        let types = self.types;
        let is_named = body.kind() == "field_declaration_list";
        let mut takes = Vec::new();
        for field in named_children(body) {
            let (name, of) = match is_named {
                true => (
                    field_text(field, "name", types.source).map(str::to_string),
                    field.child_by_field_name("type"),
                ),
                false if field.kind() == "visibility_modifier" => continue,
                false => (Some(takes.len().to_string()), Some(field)),
            };
            let (Some(name), Some(of)) = (name, of) else {
                continue;
            };
            let of = types.here(of, View::Outside);
            let holds = Says::Holds(Value::Of(of.clone()));
            self.add(module, own, &format!("{case}{name}"), holds);
            takes.push((shape(), of));
        }
        takes
    }
}

/// Type parameters that stand for whatever they are given.
fn open(names: Vec<String>) -> Vec<(String, Written)> {
    let names = names.into_iter();
    names.map(|name| (name, Written::Unknown)).collect()
}

fn without_arguments(of: Written) -> Written {
    match of {
        Written::Named(name, _) => Written::Named(name, Vec::new()),
        Written::In(module, name, _) => Written::In(module, name, Vec::new()),
        other => other,
    }
}

/// Whether `item` has a `#[derive(..)]` of this trait.
fn is_derived(item: Node, source: &[u8], name: &str) -> bool {
    let mut before = item.prev_sibling();
    while let Some(node) = before {
        match node.kind() {
            "attribute_item" => {
                let text = node.utf8_text(source).unwrap_or_default();
                let mut words = text.split(|c: char| !(c.is_alphanumeric() || c == '_'));
                if text.contains("derive") && words.any(|word| word == name) {
                    return true;
                }
            }
            "line_comment" | "block_comment" => {}
            _ => return false,
        }
        before = node.prev_sibling();
    }
    false
}
