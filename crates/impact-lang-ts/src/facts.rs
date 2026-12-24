//! What the declarations of a file say about types, for the linker (see
//! `impact_core::receivers`).

use std::collections::HashSet;

use impact_core::receivers::{Fact, Says, Value, Written};
use impact_core::{EdgeKind, ParameterShape, RefDecl, RefTarget, MODULE_SCOPE};
use tree_sitter::Node;

use crate::scopes::{parameters, property_name, From};
use crate::symbols::{accessor, anonymous_default_function, DEFAULT_EXPORT};
use crate::values::{any, has_child, is_deep, member_name, Reader};
use crate::written::{intersected, is_rest, object_types};
use crate::{is_function_value, join_path};

/// What calling something of a type is, to the linker.
const CALLED: &str = "operator()";

/// What `of[key]` is.
const INDEXED: &str = "subscript";

pub(crate) struct Facts<'r, 't> {
    reader: &'r Reader<'t>,
    from: String,
    out: Vec<RefDecl>,
}

/// Everything the file says, each as a reference of its module scope.
pub(crate) fn facts<'t>(reader: &Reader<'t>, root: Node<'t>) -> Vec<RefDecl> {
    let mut facts = Facts {
        reader,
        from: join_path(reader.names.module(), MODULE_SCOPE),
        out: Vec::new(),
    };
    facts.top_level(root);
    facts.types_in(root);
    facts.out
}

impl<'t> Facts<'_, 't> {
    fn add(&mut self, name: &str, types: Vec<String>, says: Says) {
        let is_deep = match &says {
            Says::Holds(_) | Says::Implements(..) => false,
            Says::Gives(takes, _) => takes.iter().any(|(_, w)| is_deep(w)),
            Says::Means(written) => is_deep(written),
            Says::Extends(of, extended) => {
                let of = of.iter().map(|(_, w)| w);
                of.chain(extended).any(is_deep)
            }
        };
        if is_deep {
            return;
        }
        self.out.push(RefDecl {
            from_qualified_path: self.from.clone(),
            to_name: name.to_string(),
            kind: EdgeKind::HasType,
            to_target: RefTarget::Fact(Box::new(Fact {
                module: self.reader.names.module().to_string(),
                types,
                says,
            })),
        });
    }

    fn text(&self, node: Node) -> &'t str {
        self.reader.text(node)
    }

    fn name_of(&self, node: Node<'t>) -> Option<&'t str> {
        let name = node
            .child_by_field_name("name")
            .or_else(|| node.child_by_field_name("property"))?;
        property_name(name, self.reader.source)
    }

    fn top_level(&mut self, root: Node<'t>) {
        let mut declared = Vec::new();
        let mut cursor = root.walk();
        for statement in root.named_children(&mut cursor) {
            self.exported_default(statement);
            match statement.kind() {
                "export_statement" | "ambient_declaration" => {
                    let mut inner = statement.walk();
                    declared.extend(statement.named_children(&mut inner));
                }
                _ => declared.push(statement),
            }
        }
        // The implementation of an overloaded function can't be called as it is written.
        let signatures = declared.iter().filter(|d| d.kind() == "function_signature");
        let overloaded: HashSet<&str> = signatures.filter_map(|d| self.name_of(*d)).collect();
        for node in declared {
            match (node.kind(), self.name_of(node)) {
                ("function_signature", Some(name)) => {
                    let says = self.function(node);
                    self.add(name, Vec::new(), says);
                }
                ("function_declaration" | "generator_function_declaration", Some(name))
                    if !overloaded.contains(name) =>
                {
                    let says = self.function(node);
                    self.add(name, Vec::new(), says);
                }
                ("lexical_declaration" | "variable_declaration", _) => self.variables(node),
                _ => {}
            }
        }
    }

    fn exported_default(&mut self, statement: Node<'t>) {
        if statement.kind() != "export_statement" || !has_child(statement, "default") {
            return;
        }
        let says = match (
            anonymous_default_function(statement),
            statement.child_by_field_name("value"),
        ) {
            (Some(function), _) => self.function(function),
            (None, Some(value)) => {
                let is_type = value.kind() == "identifier" && {
                    let bound = self
                        .reader
                        .scopes
                        .type_named(self.text(value), value.start_byte());
                    bound.is_some()
                };
                // The linker finds those by what they are called.
                if is_type {
                    return;
                }
                Says::Holds(self.reader.value(value))
            }
            _ => return,
        };
        self.add(DEFAULT_EXPORT, Vec::new(), says);
    }

    fn variables(&mut self, declaration: Node<'t>) {
        let mut cursor = declaration.walk();
        for declarator in declaration.named_children(&mut cursor) {
            let Some(pattern) = declarator.child_by_field_name("name") else {
                continue;
            };
            let value = declarator.child_by_field_name("value");
            let is_stated = declarator.child_by_field_name("type").is_some();
            match value {
                Some(function) if !is_stated && is_function_value(function) => {
                    let says = self.function(function);
                    self.add(self.text(pattern), Vec::new(), says);
                }
                _ => {
                    let mut names = Vec::new();
                    names_in(pattern, &mut names);
                    for name in names {
                        let value = self.reader.declared(name);
                        self.add(self.text(name), Vec::new(), Says::Holds(value));
                    }
                }
            }
        }
    }

    /// What a function that is declared here takes and gives.
    fn function(&self, function: Node<'t>) -> Says {
        let takes = match function.child_by_field_name("parameter") {
            Some(_) => vec![(shape(false, false), Written::Unknown)],
            None => self.takes(function),
        };
        Says::Gives(takes, self.reader.result(function, Some(function)))
    }

    fn takes(&self, function: Node<'t>) -> Vec<(ParameterShape, Written)> {
        let mut takes = Vec::new();
        for parameter in parameters(function) {
            let stated = parameter.child_by_field_name("type");
            let written =
                stated.map_or(Written::Unknown, |t| self.reader.written(t, Some(function)));
            // Without types nothing says how it has to be called.
            let is_optional = parameter.kind() != "required_parameter"
                || parameter.child_by_field_name("value").is_some()
                || self.reader.is_plain;
            match (is_rest(parameter), written) {
                (true, Written::Tuple(parts)) => {
                    let parts = parts.into_iter().map(|(_, w)| (shape(true, false), w));
                    takes.extend(parts);
                }
                (true, Written::Named(name, mut of)) if name == "Array" && of.len() == 1 => {
                    takes.push((shape(true, true), of.remove(0)));
                }
                (true, _) => takes.push((shape(true, true), Written::Unknown)),
                (false, written) => takes.push((shape(is_optional, false), written)),
            }
        }
        takes
    }

    fn types_in(&mut self, node: Node<'t>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            let path = self.reader.scopes.path(child);
            let own = path.map(|path| vec![format!("::{path}")]);
            match (child.kind(), own, self.name_of(child)) {
                (
                    "class_declaration" | "abstract_class_declaration" | "interface_declaration",
                    Some(own),
                    Some(name),
                ) => {
                    let of = self.reader.parameters_of(child);
                    let extended = self.reader.extended(child);
                    self.add(name, own.clone(), Says::Extends(of, extended));
                    if let Some(body) = child.child_by_field_name("body") {
                        self.members(body, &own);
                    }
                    self.assigned(child, &own);
                }
                ("type_alias_declaration", Some(own), Some(name)) => {
                    self.alias(child, own, name);
                }
                ("enum_declaration", Some(own), Some(name)) => {
                    self.add(name, own.clone(), Says::Extends(Vec::new(), Vec::new()));
                    if let Some(body) = child.child_by_field_name("body") {
                        let module = self.reader.names.module().to_string();
                        let of = Written::In(module, name.to_string(), Vec::new());
                        for member in enum_members(body) {
                            if let Some(name) = property_name(member, self.reader.source) {
                                let says = Says::Holds(Value::Of(of.clone()));
                                self.add(&member_name(name), own.clone(), says);
                            }
                        }
                    }
                }
                ("object", ..) => self.implementing(child),
                _ => {}
            }
            self.types_in(child);
        }
    }

    /// The methods of an object literal are those of the type it has to have.
    fn implementing(&mut self, object: Node<'t>) {
        let mut cursor = object.walk();
        for method in object.named_children(&mut cursor) {
            let path = self.reader.scopes.path(method);
            let name = self.name_of(method).filter(|_| path.is_some());
            let of = name.map_or(Value::Unknown, |_| self.reader.wanted(object));
            if let (Some(name), true) = (name, of != Value::Unknown) {
                let line = method.start_position().row + 1;
                self.add(name, Vec::new(), Says::Implements(of, line));
            }
        }
    }

    fn alias(&mut self, alias: Node<'t>, own: Vec<String>, name: &str) {
        let Some(value) = alias.child_by_field_name("value") else {
            return;
        };
        let Some(objects) = object_types(alias, self.reader.source) else {
            let written = self.reader.written(value, Some(alias));
            return self.add(name, Vec::new(), Says::Means(written));
        };
        let mut parts = Vec::new();
        if value.kind() == "intersection_type" {
            intersected(value, &mut parts);
        }
        let others = parts.into_iter().filter(|p| !objects.contains(p));
        let extended = others.map(|p| self.reader.written(p, None)).collect();
        let of = self.reader.parameters_of(alias);
        self.add(name, own.clone(), Says::Extends(of, extended));
        for object in objects {
            self.members(object, &own);
        }
    }

    /// The members of a class, an interface or an object type.
    fn members(&mut self, body: Node<'t>, own: &[String]) {
        let mut cursor = body.walk();
        let members: Vec<Node> = body.named_children(&mut cursor).collect();
        let is_signature = |m: &Node| m.kind() == "method_signature";
        let signatures = members.iter().filter(|m| is_signature(m));
        let overloaded: HashSet<&str> = signatures.filter_map(|m| self.name_of(*m)).collect();
        for member in members {
            let name = match member.kind() {
                "call_signature" | "construct_signature" => {
                    let says = self.function(member);
                    self.add(CALLED, own.to_vec(), says);
                    continue;
                }
                "index_signature" => {
                    let of = member.child_by_field_name("type");
                    let of = of.map_or(Value::Unknown, |t| self.reader.of_type(t, None));
                    let key = vec![(shape(false, false), Written::Unknown)];
                    self.add(INDEXED, own.to_vec(), Says::Gives(key, of));
                    continue;
                }
                _ => match self.name_of(member) {
                    Some(name) => name,
                    None => continue,
                },
            };
            let says = match member.kind() {
                "method_definition" if name == "constructor" => {
                    self.properties(member, own);
                    if overloaded.contains(name) {
                        continue;
                    }
                    let says = Says::Gives(self.takes(member), Value::Unknown);
                    self.add("init", own.to_vec(), says);
                    continue;
                }
                "method_signature" if name == "constructor" => {
                    let says = Says::Gives(self.takes(member), Value::Unknown);
                    self.add("init", own.to_vec(), says);
                    continue;
                }
                "method_definition" | "method_signature" | "abstract_method_signature" => {
                    match accessor(member) {
                        Some("get") => Says::Holds(self.reader.result(member, None)),
                        Some(_) => continue,
                        None if member.kind() == "method_definition"
                            && overloaded.contains(name) =>
                        {
                            continue
                        }
                        None => self.function(member),
                    }
                }
                "property_signature" | "public_field_definition" | "field_definition" => {
                    self.field(member)
                }
                _ => continue,
            };
            self.add(&member_name(name), own.to_vec(), says);
        }
    }

    fn field(&self, field: Node<'t>) -> Says {
        let stated = field.child_by_field_name("type");
        match (stated, field.child_by_field_name("value")) {
            (Some(stated), _) => Says::Holds(self.reader.of_type(stated, None)),
            (None, Some(function)) if is_function_value(function) => self.function(function),
            (None, Some(value)) => Says::Holds(self.reader.value(value)),
            (None, None) => Says::Holds(Value::Unknown),
        }
    }

    /// `constructor(readonly cart: Cart)`
    fn properties(&mut self, constructor: Node<'t>, own: &[String]) {
        for parameter in parameters(constructor) {
            let pattern = parameter.child_by_field_name("pattern");
            if let Some(pattern) = pattern.filter(|_| is_property(parameter)) {
                let value = self.reader.declared(pattern);
                self.add(
                    &member_name(self.text(pattern)),
                    own.to_vec(),
                    Says::Holds(value),
                );
            }
        }
    }

    /// `this.cart = makeCart()`, for a class that doesn't declare what it has.
    fn assigned(&mut self, class: Node<'t>, own: &[String]) {
        if !self.reader.is_plain {
            return;
        }
        let mut seen = HashSet::new();
        for (name, _) in self.reader.scopes.fields(class) {
            if seen.insert(*name) {
                let all = self.reader.scopes.fields(class).iter();
                let set = all.filter(|(own, _)| own == name);
                let value = any(set.map(|(_, value)| self.reader.value(*value)).collect());
                self.add(&member_name(name), own.to_vec(), Says::Holds(value));
            }
        }
    }
}

impl<'t> Reader<'t> {
    /// What the name being declared at `name` holds.
    fn declared(&self, name: Node<'t>) -> Value {
        let bound = self.scopes.value(self.text(name), name.start_byte());
        match bound {
            Some((binding, _)) if !matches!(binding.from, From::Function(_)) => {
                self.bound(name, binding)
            }
            _ => Value::Unknown,
        }
    }
}

/// Whether a parameter of a constructor is a property as well.
pub(crate) fn is_property(parameter: Node) -> bool {
    ["accessibility_modifier", "override_modifier", "readonly"]
        .iter()
        .any(|kind| has_child(parameter, kind))
}

/// The names in the body of an enum.
pub(crate) fn enum_members(body: Node) -> Vec<Node> {
    let mut cursor = body.walk();
    body.named_children(&mut cursor)
        .filter_map(|member| match member.kind() {
            "enum_assignment" => member.child_by_field_name("name"),
            "comment" => None,
            _ => Some(member),
        })
        .collect()
}

/// Every name that a pattern binds.
fn names_in<'t>(pattern: Node<'t>, out: &mut Vec<Node<'t>>) {
    match pattern.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => out.push(pattern),
        "pair_pattern" => {
            if let Some(value) = pattern.child_by_field_name("value") {
                names_in(value, out);
            }
        }
        "assignment_pattern" | "object_assignment_pattern" => {
            if let Some(left) = pattern.child_by_field_name("left") {
                names_in(left, out);
            }
        }
        _ => {
            let mut cursor = pattern.walk();
            for part in pattern.named_children(&mut cursor) {
                names_in(part, out);
            }
        }
    }
}

fn shape(is_optional: bool, is_variadic: bool) -> ParameterShape {
    ParameterShape {
        label: "_".to_string(),
        is_optional: Some(is_optional),
        is_variadic,
        is_function: false,
        is_async: false,
    }
}
