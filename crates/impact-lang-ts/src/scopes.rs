//! What the names in a file are bound to, block by block.

use std::collections::HashMap;

use tree_sitter::Node;

use crate::symbols::is_proxy_trap;
use crate::{is_function, is_function_value, join_path};

/// What a name is bound to, and which part of that it is.
#[derive(Clone)]
pub(crate) struct Binding<'t> {
    pub(crate) from: From<'t>,
    pub(crate) steps: Vec<Step<'t>>,
}

#[derive(Clone)]
pub(crate) enum From<'t> {
    Parameter {
        parameter: Node<'t>,
        function: Node<'t>,
        at: usize,
        count: usize,
    },
    Variable(Node<'t>),
    /// What `for (.. of ..)` goes through.
    Loop(Node<'t>),
    Function(Node<'t>),
    /// A class, interface, enum or alias.
    Type(Node<'t>),
    /// Type parameter number so and so of a declaration.
    TypeParameter(Node<'t>, Node<'t>, usize),
    /// Something of the class that this expression stands for.
    InstanceOf(Node<'t>),
    /// Something of which `typeof` says this.
    TypeOf(&'t str),
    /// One that code has checked in a way that isn't followed.
    Checked,
}

/// One step into something that is taken apart.
#[derive(Clone)]
pub(crate) enum Step<'t> {
    /// `{ cart }`
    Property(&'t str),
    /// `[cart]`
    Item(usize),
    /// `{ cart = other }`
    Or(Node<'t>),
    /// `...rest`
    Rest,
}

/// What `this` is.
#[derive(Clone, Copy)]
pub(crate) enum This<'t> {
    Class(Node<'t>),
    /// An object literal having the method.
    Object(Node<'t>),
    /// Whatever the function is called on.
    Function(Node<'t>),
}

#[derive(Default)]
struct Scope<'t> {
    start: usize,
    end: usize,
    around: usize,
    inner: Vec<usize>,
    names: HashMap<&'t str, Vec<Binding<'t>>>,
    /// What variables declared here without a value are set to.
    set: HashMap<&'t str, Vec<Node<'t>>>,
    this: Option<This<'t>>,
}

pub(crate) struct Scopes<'t> {
    source: &'t str,
    is_test: bool,
    scopes: Vec<Scope<'t>>,
    /// What is around each function, object or anything else that takes its type from there.
    parents: HashMap<usize, Node<'t>>,
    /// The paths of what is declared somewhere and indexed.
    paths: HashMap<usize, String>,
    /// What each function returns, and which one a `return` is in.
    returned: HashMap<usize, Vec<Node<'t>>>,
    returning: HashMap<usize, Node<'t>>,
    assigned: Vec<(Node<'t>, Node<'t>)>,
    /// What `this.name` is set to in each class.
    fields: HashMap<usize, Vec<(&'t str, Node<'t>)>>,
}

/// Where the walk is.
#[derive(Clone)]
struct Place<'t> {
    scope: usize,
    prefix: String,
    is_indexed: bool,
    function: Option<Node<'t>>,
    class: Option<Node<'t>>,
}

impl<'t> Scopes<'t> {
    pub(crate) fn new(root: Node<'t>, source: &'t str, prefix: &str, is_test: bool) -> Self {
        let mut scopes = Self {
            source,
            is_test,
            scopes: vec![Scope {
                end: usize::MAX,
                ..Scope::default()
            }],
            parents: HashMap::new(),
            paths: HashMap::new(),
            returned: HashMap::new(),
            returning: HashMap::new(),
            assigned: Vec::new(),
            fields: HashMap::new(),
        };
        let place = Place {
            scope: 0,
            prefix: prefix.to_string(),
            is_indexed: true,
            function: None,
            class: None,
        };
        scopes.visit_block(root, &place);
        for (left, right) in std::mem::take(&mut scopes.assigned) {
            let name = scopes.text(left);
            if let Some((at, _)) = scopes.find_all(name, left.start_byte()) {
                scopes.scopes[at].set.entry(name).or_default().push(right);
            }
        }
        scopes
    }

    pub(crate) fn text(&self, node: Node) -> &'t str {
        self.source.get(node.byte_range()).unwrap_or_default()
    }

    pub(crate) fn parent(&self, node: Node) -> Option<Node<'t>> {
        self.parents.get(&node.id()).copied()
    }

    /// The path of what `declaration` declares, if it is a symbol.
    pub(crate) fn path(&self, declaration: Node) -> Option<&str> {
        self.paths.get(&declaration.id()).map(String::as_str)
    }

    pub(crate) fn returned(&self, function: Node) -> &[Node<'t>] {
        self.returned.get(&function.id()).map_or(&[], Vec::as_slice)
    }

    /// The function that a `return` leaves.
    pub(crate) fn returning(&self, statement: Node) -> Option<Node<'t>> {
        self.returning.get(&statement.id()).copied()
    }

    pub(crate) fn fields(&self, class: Node) -> &[(&'t str, Node<'t>)] {
        self.fields.get(&class.id()).map_or(&[], Vec::as_slice)
    }

    fn at(&self, position: usize) -> usize {
        let mut scope = 0;
        loop {
            let inner = &self.scopes[scope].inner;
            let next = inner.partition_point(|s| self.scopes[*s].start <= position);
            match next.checked_sub(1).map(|at| inner[at]) {
                Some(found) if position < self.scopes[found].end => scope = found,
                _ => return scope,
            }
        }
    }

    fn find_all(&self, name: &str, position: usize) -> Option<(usize, &[Binding<'t>])> {
        let mut scope = self.at(position);
        loop {
            if let Some(found) = self.scopes[scope].names.get(name) {
                return Some((scope, found));
            }
            if scope == 0 {
                return None;
            }
            scope = self.scopes[scope].around;
        }
    }

    /// The value that `name` stands for at `position`, and whether the file itself declares it.
    pub(crate) fn value(&self, name: &str, position: usize) -> Option<(&Binding<'t>, bool)> {
        let is_value = |b: &&Binding| match b.from {
            From::Type(node) => matches!(
                node.kind(),
                "class_declaration" | "abstract_class_declaration" | "enum_declaration"
            ),
            From::TypeParameter(..) => false,
            _ => true,
        };
        self.find(name, position, is_value)
    }

    /// The type that `name` stands for at `position`.
    pub(crate) fn type_named(&self, name: &str, position: usize) -> Option<(&Binding<'t>, bool)> {
        let is_type = |b: &&Binding| matches!(b.from, From::Type(_) | From::TypeParameter(..));
        self.find(name, position, is_type)
    }

    fn find(
        &self,
        name: &str,
        position: usize,
        is_meant: impl Fn(&&Binding<'t>) -> bool,
    ) -> Option<(&Binding<'t>, bool)> {
        let mut scope = self.at(position);
        loop {
            let found = self.scopes[scope].names.get(name);
            if let Some(found) = found.and_then(|all| all.iter().find(&is_meant)) {
                return Some((found, scope == 0));
            }
            if scope == 0 {
                return None;
            }
            scope = self.scopes[scope].around;
        }
    }

    /// The only thing that the variable `name` is set to after it is declared.
    pub(crate) fn only_set(&self, name: &str, position: usize) -> Option<Node<'t>> {
        let (scope, _) = self.find_all(name, position)?;
        match self.scopes[scope].set.get(name).map(Vec::as_slice) {
            Some([only]) => Some(*only),
            _ => None,
        }
    }

    pub(crate) fn this(&self, position: usize) -> Option<This<'t>> {
        let mut scope = self.at(position);
        loop {
            if let Some(this) = self.scopes[scope].this {
                return Some(this);
            }
            if scope == 0 {
                return None;
            }
            scope = self.scopes[scope].around;
        }
    }

    /// The paths of the classes around, the nearest first.
    pub(crate) fn types_around(&self, position: usize) -> Vec<String> {
        let mut found = Vec::new();
        let mut scope = self.at(position);
        loop {
            if let Some(This::Class(class)) = self.scopes[scope].this {
                found.extend(self.path(class).map(|path| format!("::{path}")));
            }
            if scope == 0 {
                return found;
            }
            scope = self.scopes[scope].around;
        }
    }

    fn open(&mut self, start: usize, end: usize, around: usize) -> usize {
        let scope = self.scopes.len();
        self.scopes.push(Scope {
            start,
            end,
            around,
            ..Scope::default()
        });
        self.scopes[around].inner.push(scope);
        scope
    }

    fn bind(&mut self, scope: usize, name: &'t str, from: From<'t>, steps: Vec<Step<'t>>) {
        let names = &mut self.scopes[scope].names;
        names.entry(name).or_default().push(Binding { from, steps });
    }

    /// Binds every name of a pattern: `cart`, or each of `{ a, b: { c }, ...rest }`.
    fn bind_pattern(
        &mut self,
        scope: usize,
        pattern: Node<'t>,
        from: &From<'t>,
        steps: &[Step<'t>],
    ) {
        let and = |step: Step<'t>| -> Vec<Step<'t>> { [steps, &[step]].concat() };
        match pattern.kind() {
            "identifier" => self.bind(scope, self.text(pattern), from.clone(), steps.to_vec()),
            "shorthand_property_identifier_pattern" => {
                let name = self.text(pattern);
                self.bind(scope, name, from.clone(), and(Step::Property(name)));
            }
            "pair_pattern" => {
                let key = pattern.child_by_field_name("key");
                if let (Some(key), Some(value)) = (key, pattern.child_by_field_name("value")) {
                    let step = match property_name(key, self.source) {
                        Some(name) => Step::Property(name),
                        None => Step::Rest,
                    };
                    self.bind_pattern(scope, value, from, &and(step));
                }
            }
            "object_assignment_pattern" => {
                let left = pattern.child_by_field_name("left");
                let right = pattern.child_by_field_name("right");
                if let (Some(left), Some(right)) = (left, right) {
                    let name = self.text(left);
                    let steps = [steps, &[Step::Property(name), Step::Or(right)]].concat();
                    self.bind(scope, name, from.clone(), steps);
                }
            }
            "assignment_pattern" => {
                let left = pattern.child_by_field_name("left");
                let right = pattern.child_by_field_name("right");
                if let (Some(left), Some(right)) = (left, right) {
                    self.bind_pattern(scope, left, from, &and(Step::Or(right)));
                }
            }
            "rest_pattern" => {
                if let Some(inner) = pattern.named_child(0) {
                    self.bind_pattern(scope, inner, from, &and(Step::Rest));
                }
            }
            "object_pattern" => {
                let mut cursor = pattern.walk();
                for part in pattern.named_children(&mut cursor) {
                    self.bind_pattern(scope, part, from, steps);
                }
            }
            "array_pattern" => {
                let mut cursor = pattern.walk();
                let mut at = 0;
                for part in pattern.children(&mut cursor) {
                    match part.kind() {
                        "," => at += 1,
                        _ if part.is_named() => {
                            self.bind_pattern(scope, part, from, &and(Step::Item(at)));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn visit_block(&mut self, block: Node<'t>, place: &Place<'t>) {
        let mut place = place.clone();
        let mut cursor = block.walk();
        for statement in block.children(&mut cursor) {
            self.visit(statement, block, &place);
            // `if (!(cart instanceof Cart)) return` holds for the rest.
            if statement.kind() != "if_statement"
                || statement.child_by_field_name("alternative").is_some()
            {
                continue;
            }
            let leaves = statement
                .child_by_field_name("consequence")
                .is_some_and(always_leaves);
            let condition = statement.child_by_field_name("condition");
            let known = condition.map_or(Vec::new(), |c| self.checked(c, false));
            if leaves && !known.is_empty() {
                place.scope = self.open(statement.end_byte(), block.end_byte(), place.scope);
                self.bind_checked(place.scope, known);
            }
        }
    }

    fn bind_checked(&mut self, scope: usize, known: Vec<(&'t str, From<'t>)>) {
        for (name, from) in known {
            self.bind(scope, name, from, Vec::new());
        }
    }

    fn visit_children(&mut self, node: Node<'t>, place: &Place<'t>) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.visit(child, node, place);
        }
    }

    /// Visits what only runs if `condition` is (or isn't) so.
    fn visit_if(
        &mut self,
        node: Node<'t>,
        parent: Node<'t>,
        condition: Node<'t>,
        is_so: bool,
        place: &Place<'t>,
    ) {
        let known = self.checked(condition, is_so);
        if known.is_empty() {
            return self.visit(node, parent, place);
        }
        let scope = self.open(node.start_byte(), node.end_byte(), place.scope);
        self.bind_checked(scope, known);
        let place = Place {
            scope,
            ..place.clone()
        };
        self.visit(node, parent, &place);
    }

    fn visit(&mut self, node: Node<'t>, parent: Node<'t>, around: &Place<'t>) {
        if !node.is_named() {
            return;
        }
        let kind = node.kind();
        let mut place = around.clone();
        if self.is_test && !is_walked_in_tests(kind) {
            place.is_indexed = false;
        }
        if takes_its_type(kind) {
            self.parents.insert(node.id(), parent);
        }
        let name = node.child_by_field_name("name");
        match kind {
            _ if is_function(node) || kind == "function_signature" => {
                self.visit_function(node, parent, &place);
            }
            "class_declaration" | "abstract_class_declaration" | "class" => {
                let mut inner = place.clone();
                if let Some(name) = name.map(|n| self.text(n)).filter(|_| kind != "class") {
                    let path = join_path(&place.prefix, name);
                    if place.is_indexed {
                        self.paths.insert(node.id(), path.clone());
                    }
                    self.bind(place.scope, name, From::Type(node), Vec::new());
                    inner.prefix = path;
                }
                inner.scope = self.open(node.start_byte(), node.end_byte(), place.scope);
                inner.class = Some(node);
                inner.function = None;
                self.scopes[inner.scope].this = Some(This::Class(node));
                self.bind_type_parameters(node, inner.scope);
                self.visit_children(node, &inner);
            }
            "interface_declaration" | "type_alias_declaration" | "enum_declaration" => {
                if let Some(name) = name.map(|n| self.text(n)) {
                    if place.is_indexed {
                        let path = join_path(&place.prefix, name);
                        self.paths.insert(node.id(), path);
                    }
                    self.bind(place.scope, name, From::Type(node), Vec::new());
                }
                place.scope = self.open(node.start_byte(), node.end_byte(), place.scope);
                self.bind_type_parameters(node, place.scope);
                self.visit_children(node, &place);
            }
            "function_type"
            | "constructor_type"
            | "call_signature"
            | "construct_signature"
            | "method_signature"
            | "abstract_method_signature" => {
                if node.child_by_field_name("type_parameters").is_some() {
                    place.scope = self.open(node.start_byte(), node.end_byte(), place.scope);
                    self.bind_type_parameters(node, place.scope);
                }
                self.visit_children(node, &place);
            }
            "variable_declarator" => {
                if let Some(name) = name {
                    self.bind_pattern(place.scope, name, &From::Variable(node), &[]);
                }
                if place.is_indexed && is_function_value_of(node) {
                    let name = name.map_or("", |n| self.text(n));
                    let path = join_path(&place.prefix, name);
                    self.paths.insert(node.id(), path);
                }
                self.visit_children(node, &place);
            }
            "statement_block" => {
                place.scope = self.open(node.start_byte(), node.end_byte(), place.scope);
                self.visit_block(node, &place);
            }
            "for_statement" | "catch_clause" | "switch_body" => {
                place.scope = self.open(node.start_byte(), node.end_byte(), place.scope);
                if let Some(error) = node.child_by_field_name("parameter") {
                    self.bind_pattern(place.scope, error, &From::Checked, &[]);
                }
                self.visit_children(node, &place);
            }
            "for_in_statement" => {
                place.scope = self.open(node.start_byte(), node.end_byte(), place.scope);
                if let Some(left) = node.child_by_field_name("left") {
                    if node.child_by_field_name("kind").is_some() {
                        self.bind_pattern(place.scope, left, &From::Loop(node), &[]);
                    }
                }
                self.visit_children(node, &place);
            }
            "if_statement" | "ternary_expression" | "while_statement" => {
                let condition = node.child_by_field_name("condition");
                let mut cursor = node.walk();
                let children: Vec<Node> = node.named_children(&mut cursor).collect();
                for child in children {
                    let is_at = |field: &str| node.child_by_field_name(field) == Some(child);
                    match condition {
                        Some(condition) if is_at("consequence") || is_at("body") => {
                            self.visit_if(child, node, condition, true, &place);
                        }
                        Some(condition) if is_at("alternative") => {
                            self.visit_if(child, node, condition, false, &place);
                        }
                        _ => self.visit(child, node, &place),
                    }
                }
            }
            "binary_expression" => {
                let left = node.child_by_field_name("left");
                let right = node.child_by_field_name("right");
                let operator = node.child_by_field_name("operator").map(|o| o.kind());
                if let (Some(left), Some(right)) = (left, right) {
                    self.visit(left, node, &place);
                    match operator {
                        Some("&&") => self.visit_if(right, node, left, true, &place),
                        Some("||") => self.visit_if(right, node, left, false, &place),
                        _ => self.visit(right, node, &place),
                    }
                }
            }
            "assignment_expression" => {
                let left = node.child_by_field_name("left");
                let right = node.child_by_field_name("right");
                if let (Some(left), Some(right)) = (left, right) {
                    match left.kind() {
                        "identifier" => self.assigned.push((left, right)),
                        "member_expression" => {
                            let object = left.child_by_field_name("object");
                            let is_own = object.is_some_and(|o| o.kind() == "this");
                            let field = left.child_by_field_name("property");
                            if let (true, Some(class), Some(field)) = (is_own, place.class, field) {
                                let field = self.text(field);
                                let fields = self.fields.entry(class.id()).or_default();
                                fields.push((field, right));
                            }
                        }
                        _ => {}
                    }
                }
                self.visit_children(node, &place);
            }
            "return_statement" => {
                if let Some(function) = place.function {
                    self.returning.insert(node.id(), function);
                    let returned = self.returned.entry(function.id()).or_default();
                    returned.extend(node.named_child(0).filter(|n| n.kind() != "comment"));
                }
                self.visit_children(node, &place);
            }
            _ => self.visit_children(node, &place),
        }
    }

    fn visit_function(&mut self, node: Node<'t>, parent: Node<'t>, around: &Place<'t>) {
        let mut place = around.clone();
        let name = node.child_by_field_name("name").map(|n| self.text(n));
        let is_declared = matches!(
            node.kind(),
            "function_declaration" | "generator_function_declaration"
        );
        let is_symbol = is_declared
            || node.kind() == "method_definition" && !is_proxy_trap(node, self.source.as_bytes());
        if let Some(name) = name.filter(|_| is_symbol && place.is_indexed) {
            let path = join_path(&place.prefix, name);
            self.paths.insert(node.id(), path);
        }
        if let Some(name) = name.filter(|_| is_declared || node.kind() == "function_signature") {
            self.bind(place.scope, name, From::Function(node), Vec::new());
        }
        place.scope = self.open(node.start_byte(), node.end_byte(), place.scope);
        place.function = Some(node);
        let scope = place.scope;
        match node.kind() {
            "arrow_function" => {}
            "method_definition" if parent.kind() == "class_body" => {}
            "method_definition" => self.scopes[scope].this = Some(This::Object(parent)),
            "function_expression" | "generator_function" => {
                self.scopes[scope].this = Some(match (parent.kind(), self.parent(parent)) {
                    ("pair", Some(object)) => This::Object(object),
                    _ => This::Function(node),
                });
                if let Some(name) = name {
                    self.bind(scope, name, From::Function(node), Vec::new());
                }
            }
            _ => self.scopes[scope].this = Some(This::Function(node)),
        }
        self.bind_type_parameters(node, scope);
        if let Some(only) = node.child_by_field_name("parameter") {
            let from = From::Parameter {
                parameter: only,
                function: node,
                at: 0,
                count: 1,
            };
            self.bind_pattern(scope, only, &from, &[]);
        }
        let parameters = parameters(node);
        let count = parameters.len();
        for (at, parameter) in parameters.into_iter().enumerate() {
            // Plain JavaScript puts the pattern there with no wrapper.
            let pattern = parameter
                .child_by_field_name("pattern")
                .unwrap_or(parameter);
            let from = From::Parameter {
                parameter,
                function: node,
                at,
                count,
            };
            // The type is that of the whole `...rest`.
            let pattern = match pattern.kind() {
                "rest_pattern" => pattern.named_child(0).unwrap_or(pattern),
                _ => pattern,
            };
            self.bind_pattern(scope, pattern, &from, &[]);
        }
        self.visit_children(node, &place);
    }

    fn bind_type_parameters(&mut self, of: Node<'t>, scope: usize) {
        for (at, parameter) in type_parameters(of).into_iter().enumerate() {
            if let Some(name) = parameter.child_by_field_name("name") {
                let from = From::TypeParameter(parameter, of, at);
                self.bind(scope, self.text(name), from, Vec::new());
            }
        }
    }

    /// What is known of variables, and of members written the same way, where `condition` is
    /// (or isn't) so.
    fn checked(&self, condition: Node<'t>, is_so: bool) -> Vec<(&'t str, From<'t>)> {
        let field = |name: &str| condition.child_by_field_name(name);
        let text = |node: Node| self.text(node);
        match condition.kind() {
            "parenthesized_expression" => condition
                .named_child(0)
                .map_or(Vec::new(), |inner| self.checked(inner, is_so)),
            "unary_expression" => match (field("operator"), field("argument")) {
                (Some(operator), Some(argument)) if operator.kind() == "!" => {
                    self.checked(argument, !is_so)
                }
                _ => Vec::new(),
            },
            "call_expression" if is_so => {
                let callee = field("function").map_or("", text);
                let callee = callee.rsplit('.').next().unwrap_or(callee);
                let mut rest = callee.strip_prefix("is").unwrap_or("").chars();
                let is_check = rest.next().is_some_and(char::is_uppercase);
                let given = field("arguments").and_then(|a| a.named_child(0));
                given
                    .filter(|given| is_check && is_plain(*given))
                    .map_or(Vec::new(), |given| vec![(text(given), From::Checked)])
            }
            "binary_expression" => {
                let (Some(left), Some(right)) = (field("left"), field("right")) else {
                    return Vec::new();
                };
                let operator = field("operator").map_or("", |o| o.kind());
                match operator {
                    "&&" if is_so => {
                        let mut known = self.checked(left, true);
                        known.extend(self.checked(right, true));
                        known
                    }
                    "||" if !is_so => {
                        let mut known = self.checked(left, false);
                        known.extend(self.checked(right, false));
                        known
                    }
                    "||" => {
                        let mut known = self.checked(left, true);
                        known.extend(self.checked(right, true));
                        known.iter_mut().for_each(|(_, from)| *from = From::Checked);
                        known
                    }
                    "instanceof" if is_so && is_plain(left) => {
                        vec![(text(left), From::InstanceOf(right))]
                    }
                    "in" if is_so && is_plain(right) => vec![(text(right), From::Checked)],
                    "===" | "==" | "!==" | "!=" if left.kind() == "unary_expression" => {
                        let of = left.child_by_field_name("argument");
                        let is_type_of = text(left).starts_with("typeof");
                        let is_equal = operator.starts_with('=') == is_so;
                        match of.filter(|of| is_type_of && is_equal && is_plain(*of)) {
                            Some(of) => {
                                let said = text(right).trim_matches(['"', '\'']);
                                vec![(text(of), From::TypeOf(said))]
                            }
                            None => Vec::new(),
                        }
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }
}

/// Whether this is a name, or names with dots between them.
fn is_plain(node: Node) -> bool {
    match node.kind() {
        "identifier" | "this" => true,
        "member_expression" => node.child_by_field_name("object").is_some_and(is_plain),
        _ => false,
    }
}

/// Whether what is behind this statement never runs after it.
fn always_leaves(statement: Node) -> bool {
    match statement.kind() {
        "return_statement" | "throw_statement" | "continue_statement" | "break_statement" => true,
        "statement_block" => {
            let last = statement.named_child_count().checked_sub(1);
            last.and_then(|last| statement.named_child(last))
                .is_some_and(always_leaves)
        }
        _ => false,
    }
}

/// The statements and members that symbols are looked for in where a test file declares them.
fn is_walked_in_tests(kind: &str) -> bool {
    matches!(
        kind,
        "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class_body"
            | "method_definition"
            | "public_field_definition"
            | "field_definition"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration"
            | "lexical_declaration"
            | "variable_declaration"
            | "variable_declarator"
            | "expression_statement"
    )
}

/// Whether the type of what is in there, or of this itself, can come from around it.
fn takes_its_type(kind: &str) -> bool {
    matches!(
        kind,
        "arrow_function"
            | "function_expression"
            | "generator_function"
            | "method_definition"
            | "object"
            | "array"
            | "pair"
            | "arguments"
            | "call_expression"
            | "new_expression"
            | "parenthesized_expression"
            | "ternary_expression"
            | "binary_expression"
            | "as_expression"
            | "satisfies_expression"
            | "await_expression"
            | "jsx_expression"
            | "jsx_attribute"
    )
}

fn is_function_value_of(declarator: Node) -> bool {
    declarator
        .child_by_field_name("value")
        .is_some_and(is_function_value)
}

/// The parameters a function is called with, which `this` isn't.
pub(crate) fn parameters(function: Node) -> Vec<Node> {
    let Some(list) = function.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let mut cursor = list.walk();
    list.named_children(&mut cursor)
        .filter(|p| p.kind() != "comment")
        .filter(|p| p.child_by_field_name("pattern").unwrap_or(*p).kind() != "this")
        .collect()
}

pub(crate) fn type_parameters(of: Node) -> Vec<Node> {
    let Some(list) = of.child_by_field_name("type_parameters") else {
        return Vec::new();
    };
    let mut cursor = list.walk();
    list.named_children(&mut cursor)
        .filter(|p| p.kind() == "type_parameter")
        .collect()
}

/// The name of a property, however it is written: `cart`, `'cart'`, `#cart`, `['cart']`.
pub(crate) fn property_name<'t>(key: Node, source: &'t str) -> Option<&'t str> {
    match key.kind() {
        "property_identifier"
        | "private_property_identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern"
        | "identifier"
        | "type_identifier"
        | "number" => source.get(key.byte_range()),
        "string" => {
            let written = source.get(key.byte_range())?;
            Some(written.trim_matches(['"', '\'']))
        }
        "computed_property_name" => {
            let inner = key.named_child(0).filter(|k| k.kind() == "string")?;
            property_name(inner, source)
        }
        _ => None,
    }
}
