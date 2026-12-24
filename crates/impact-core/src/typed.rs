//! Follows the types of expressions through a whole project, for a language where that is
//! the only way to tell what a call means: Kotlin, whose calls go by declared package,
//! inheritance, extension functions and the receivers lambdas are given.
//!
//! An adapter sees one file at a time, so it writes down what the file declares and every
//! expression that matters (`FileDeclarations`), and points each reference at one of those
//! expressions (`RefTarget::Expression`). `Typed` puts the files together.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use crate::adapter::{RefDecl, RefTarget};
use crate::graph::{Confidence, EdgeKind, NodeId, NodeKind, SymbolGraph};
use crate::library;

/// An index into `FileDeclarations::expressions`.
pub type ExpressionId = u32;

/// What one file declares, and the expressions its code is made of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileDeclarations {
    pub file: String,
    /// `com.example.shop`.
    pub package: String,
    pub imports: Vec<Import>,
    pub declarations: Vec<Declaration>,
    /// The first is the file's own.
    pub scopes: Vec<Scope>,
    pub expressions: Vec<Expression>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Import {
    /// `com.example.shop.Cart`, or just the package when everything in it is imported.
    pub path: String,
    /// What it goes by here. `*` for everything in `path`.
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeclarationKind {
    Type,
    /// A type with a single value of its own name.
    Object,
    /// The object whose members are used through its owner's name.
    Companion,
    Function,
    /// A property, or a constructor's parameter that declares one.
    Value,
    /// Another name for the type in `result`.
    Alias,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Declaration {
    /// The qualified path of its symbol, if it has one.
    pub path: String,
    pub name: String,
    pub kind: DeclarationKind,
    /// The type it is a member of, as an index into `FileDeclarations::declarations`.
    pub owner: Option<u32>,
    pub type_parameters: Vec<TypeParameter>,
    /// The type an extension is for.
    pub receiver: Option<TypeName>,
    /// Those of a function, or of a type's main constructor.
    pub parameters: Vec<Parameter>,
    pub supertypes: Vec<TypeName>,
    /// The type of a value or of what a function returns, when it is stated.
    pub result: Option<TypeName>,
    /// What a value is set to or a function returns, when its type isn't stated.
    pub value: Option<ExpressionId>,
    pub is_private: bool,
    /// Whether a type can't be constructed by its name.
    pub is_abstract: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypeParameter {
    pub name: String,
    pub bound: Option<TypeName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Parameter {
    pub name: String,
    pub type_name: TypeName,
    pub is_optional: bool,
    pub is_variadic: bool,
}

/// A type the way the source writes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TypeName {
    /// `Outer.Inner<Argument>`.
    Named {
        path: Vec<String>,
        arguments: Vec<TypeName>,
    },
    Function {
        receiver: Option<Box<TypeName>>,
        parameters: Vec<TypeName>,
        result: Box<TypeName>,
    },
    Unknown,
}

/// Where code sits, which decides whose members it can use without naming them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Scope {
    pub parent: Option<u32>,
    pub within: Within,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Within {
    File,
    /// A type or a function, as an index into `FileDeclarations::declarations`.
    Declaration(u32),
    /// The lambda that is argument number `argument` of a call.
    Lambda {
        call: ExpressionId,
        argument: u32,
    },
    /// A lambda something of this type is set to.
    Stated(TypeName),
    /// An object without a name, of these types.
    Anonymous(Vec<TypeName>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Expression {
    Unknown,
    /// A literal of a type from the language's own library.
    Literal(String),
    /// Something of a type the source states.
    Typed {
        type_name: TypeName,
        scope: u32,
    },
    Name {
        name: String,
        scope: u32,
        /// What the local variable or parameter of that name holds, if there is one.
        local: Option<ExpressionId>,
    },
    Member {
        of: ExpressionId,
        name: String,
    },
    Call {
        callee: ExpressionId,
        types: Vec<TypeName>,
        arguments: Vec<Argument>,
        scope: u32,
    },
    This {
        label: Option<String>,
        scope: u32,
    },
    Super {
        scope: u32,
    },
    /// A function without a name. Its parameters are counted only if it lists them.
    Lambda {
        parameters: Option<u32>,
        result: Option<ExpressionId>,
    },
    /// Parameter number `index` of the lambda that is argument number `argument` of `call`.
    LambdaParameter {
        call: ExpressionId,
        argument: u32,
        index: u32,
    },
    /// A function handed on without being called: `::open`, `Cart::open`.
    Callable {
        of: Option<ExpressionId>,
        name: String,
        scope: u32,
    },
    /// Parameter number `index` of a lambda of the type `of`.
    StatedParameter {
        of: TypeName,
        index: u32,
        scope: u32,
    },
    /// What a property is left to when its declaration says `by` this.
    Provided {
        by: ExpressionId,
        scope: u32,
    },
    /// Whichever of these the code ends up with.
    Either(Vec<ExpressionId>),
    /// What a loop over this gives.
    Element(ExpressionId),
    /// Part number `index` of what is taken apart.
    Component {
        of: ExpressionId,
        index: u32,
        scope: u32,
    },
    /// What a property that leaves its value to this has.
    Delegated {
        to: ExpressionId,
        scope: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Argument {
    pub name: Option<String>,
    pub value: ExpressionId,
    /// Whether it is a lambda written behind the parentheses.
    pub is_trailing: bool,
    /// Whether it stands for any number of arguments.
    pub is_spread: bool,
}

/// How many expressions deep a type is followed. Real code stays far below it; it keeps a
/// generated file from exhausting the stack.
const MAX_DEPTH: usize = 150;

/// One declaration of the project: its file's and its own index.
type DeclarationId = (u32, u32);

type ClassId = u32;

/// What the type parameters in front of a signature stand for in one use of it.
type Substitution = HashMap<(DeclarationId, u32), Type>;

/// A type as a use of it means it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Type {
    Class(ClassId, Vec<Type>),
    /// One from outside the project. `_` when all that is known is that it is.
    Outside(String, Vec<Type>),
    Function {
        receiver: Option<Box<Type>>,
        parameters: Vec<Type>,
        result: Box<Type>,
    },
    Parameter(DeclarationId, u32),
    Unknown,
}

impl Type {
    pub(crate) fn outside(name: &str, arguments: Vec<Type>) -> Self {
        Type::Outside(name.to_string(), arguments)
    }

    fn some_outside() -> Self {
        Type::outside("_", Vec::new())
    }

    /// Whether something made from this could turn out to be one of the project's types.
    pub(crate) fn may_hold_project_type(&self) -> bool {
        match self {
            Type::Class(..) | Type::Unknown | Type::Parameter(..) => true,
            Type::Outside(_, arguments) => arguments.iter().any(Type::may_hold_project_type),
            Type::Function { result, .. } => result.may_hold_project_type(),
        }
    }
}

#[derive(Debug)]
struct Class {
    /// More than one when a type is declared again for each platform.
    declarations: Vec<DeclarationId>,
    members: HashMap<String, Vec<DeclarationId>>,
    companions: Vec<ClassId>,
}

/// Decides whether a call can go to a declaration: how well it fits, what the type
/// parameters then are, and which parameter each argument is for.
type Take<'t> = dyn Fn(DeclarationId) -> Option<(Fit, Substitution, Vec<usize>)> + 't;

/// What an expression stands for.
#[derive(Debug, Clone)]
enum Held {
    Value(Type),
    /// The name of a type, in front of what belongs to it.
    Static(ClassId),
}

/// How sure it is that a type is accepted where another is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    No,
    Maybe,
    Yes,
}

#[derive(Debug, Clone)]
struct Candidate {
    id: DeclarationId,
    substitution: Substitution,
    /// Whether it is the constructor of the type declared there.
    constructs: bool,
    fit: Fit,
    /// Which parameter each argument is for.
    given_to: Vec<usize>,
}

/// What a call leads to.
#[derive(Debug, Clone, Default)]
struct Chosen {
    candidates: Vec<Candidate>,
    confidence: Option<Confidence>,
    /// The type a member was called on, from which its overrides are looked for.
    receiver: Option<Type>,
    /// Whether the name is all there was to go by.
    is_guess: bool,
    /// What the call gives back, if no declaration of the project says so.
    result: Option<Type>,
    /// The function from outside the project it goes to, for what the language's own
    /// library says about the lambdas it is given.
    library: Option<(String, Option<Type>)>,
}

/// A call's own part in choosing between functions of one name.
struct Shape<'a> {
    file: u32,
    scope: u32,
    types: &'a [TypeName],
    arguments: &'a [Argument],
}

/// The declarations and expressions of every file, put together.
pub struct Typed<'g> {
    files: Vec<&'g FileDeclarations>,
    by_path: HashMap<&'g str, u32>,
    /// A property can have the path of a function, so the last says whether it is one.
    nodes: HashMap<(&'g str, &'g str, bool), NodeId>,
    classes: Vec<Class>,
    /// Types by their full name.
    class_names: HashMap<String, ClassId>,
    class_of: HashMap<DeclarationId, ClassId>,
    aliases: HashMap<String, DeclarationId>,
    /// Functions and values that are in no type and extend none, by package and name.
    top_level: HashMap<(&'g str, &'g str), Vec<DeclarationId>>,
    extensions: HashMap<&'g str, Vec<DeclarationId>>,
    /// The members of every type by name, for when it isn't known what they are called on.
    members: HashMap<&'g str, Vec<DeclarationId>>,
    subclasses: HashMap<ClassId, Vec<ClassId>>,
    supertypes: RefCell<HashMap<ClassId, Rc<Vec<Type>>>>,
    held: RefCell<HashMap<(u32, ExpressionId), Held>>,
    chosen: RefCell<HashMap<(u32, ExpressionId), Rc<Chosen>>>,
    results: RefCell<HashMap<DeclarationId, Type>>,
    depth: std::cell::Cell<usize>,
}

impl<'g> Typed<'g> {
    pub fn new(graph: &'g SymbolGraph, refs: &'g [RefDecl]) -> Self {
        let mut files: Vec<&FileDeclarations> = refs
            .iter()
            .filter_map(|r| match &r.to_target {
                RefTarget::Declarations(file) => Some(file.as_ref()),
                _ => None,
            })
            .collect();
        files.sort_unstable_by(|a, b| a.file.cmp(&b.file));
        let mut typed = Self {
            by_path: files
                .iter()
                .enumerate()
                .map(|(i, f)| (f.file.as_str(), i as u32))
                .collect(),
            files,
            nodes: HashMap::new(),
            classes: Vec::new(),
            class_names: HashMap::new(),
            class_of: HashMap::new(),
            aliases: HashMap::new(),
            top_level: HashMap::new(),
            extensions: HashMap::new(),
            members: HashMap::new(),
            subclasses: HashMap::new(),
            supertypes: RefCell::default(),
            held: RefCell::default(),
            chosen: RefCell::default(),
            results: RefCell::default(),
            depth: std::cell::Cell::new(0),
        };
        if typed.files.is_empty() {
            return typed;
        }
        typed.nodes = graph
            .nodes()
            .map(|n| {
                let is_function = n.kind == NodeKind::Function;
                let key = (n.file.as_str(), n.qualified_path.as_str(), is_function);
                (key, n.id.clone())
            })
            .collect();
        typed.collect_declarations();
        for class in 0..typed.classes.len() as ClassId {
            for supertype in typed.supertypes(class).iter() {
                if let Type::Class(base, _) = supertype {
                    typed.subclasses.entry(*base).or_default().push(class);
                }
            }
        }
        typed
    }

    fn collect_declarations(&mut self) {
        for (file_index, file) in self.files.clone().into_iter().enumerate() {
            let mut names: Vec<String> = Vec::new();
            for (index, declaration) in file.declarations.iter().enumerate() {
                let id = (file_index as u32, index as u32);
                // An owner always comes before what it owns.
                let around = match declaration.owner {
                    Some(owner) => names[owner as usize].as_str(),
                    None => file.package.as_str(),
                };
                let full = joined(around, &declaration.name);
                let owner = declaration
                    .owner
                    .and_then(|o| self.class_of.get(&(id.0, o)));
                let owner = owner.copied();
                match declaration.kind {
                    DeclarationKind::Alias => {
                        self.aliases.insert(full.clone(), id);
                    }
                    DeclarationKind::Type
                    | DeclarationKind::Object
                    | DeclarationKind::Companion => {
                        let class = *self.class_names.entry(full.clone()).or_insert_with(|| {
                            self.classes.push(Class {
                                declarations: Vec::new(),
                                members: HashMap::new(),
                                companions: Vec::new(),
                            });
                            self.classes.len() as ClassId - 1
                        });
                        self.classes[class as usize].declarations.push(id);
                        self.class_of.insert(id, class);
                        if let (Some(owner), DeclarationKind::Companion) = (owner, declaration.kind)
                        {
                            let companions = &mut self.classes[owner as usize].companions;
                            if !companions.contains(&class) {
                                companions.push(class);
                            }
                        }
                    }
                    DeclarationKind::Function | DeclarationKind::Value => {
                        let name = declaration.name.as_str();
                        if declaration.receiver.is_some() {
                            self.extensions.entry(name).or_default().push(id);
                        } else if let Some(owner) = owner {
                            let members = &mut self.classes[owner as usize].members;
                            members.entry(name.to_string()).or_default().push(id);
                            self.members.entry(name).or_default().push(id);
                        } else if declaration.owner.is_none() {
                            let key = (file.package.as_str(), name);
                            self.top_level.entry(key).or_default().push(id);
                        }
                    }
                }
                names.push(full);
            }
        }
    }

    /// Whether `r` is written the way this resolves.
    pub fn handles(r: &RefDecl) -> bool {
        matches!(r.to_target, RefTarget::Expression(_))
    }

    /// What the reference `r`, made in `file`, leads to.
    pub fn resolve(&self, r: &RefDecl, file: &str) -> Vec<(NodeId, Confidence)> {
        let (RefTarget::Expression(id), Some(&file)) = (&r.to_target, self.by_path.get(file))
        else {
            return Vec::new();
        };
        let chosen = match self.expression(file, *id) {
            Expression::Call { .. } => self.call(file, *id),
            Expression::Callable { of, name, scope } => {
                Rc::new(self.handed_on(*of, name, file, *scope))
            }
            _ => Rc::new(self.mentioned(file, *id)),
        };
        let Some(confidence) = chosen.confidence else {
            return Vec::new();
        };
        // An operator on something unknown is most likely the language's own.
        if chosen.is_guess && r.kind != EdgeKind::Calls {
            return Vec::new();
        }
        let mut found: Vec<(NodeId, Confidence)> = Vec::new();
        for candidate in &chosen.candidates {
            if let Some(node) = self.node(candidate.id) {
                found.push((node, confidence));
            }
        }
        for id in self.set_by(&chosen, self.expression(file, *id)) {
            found.extend(self.node(id).map(|node| (node, Confidence::Exact)));
        }
        // A guess by name already has every type's.
        if !chosen.is_guess {
            for id in self.overriding(&chosen) {
                if let Some(node) = self.node(id) {
                    if found.iter().all(|(n, _)| *n != node) {
                        found.push((node, Confidence::Probable));
                    }
                }
            }
        }
        found
    }

    /// The properties that making something of a type sets by name: `User(email = "a")`.
    fn set_by(&self, chosen: &Chosen, made: &Expression) -> Vec<DeclarationId> {
        let Expression::Call { arguments, .. } = made else {
            return Vec::new();
        };
        let constructors = chosen.candidates.iter().filter(|c| c.constructs);
        let types = constructors.filter_map(|c| {
            let owner = self.declaration(c.id).owner.map(|owner| (c.id.0, owner));
            let own = self.class_of.get(&c.id).copied();
            own.or_else(|| self.class_of.get(&owner?).copied())
        });
        let types: HashSet<ClassId> = types.collect();
        let mut found = Vec::new();
        for class in types {
            let members = &self.classes[class as usize].members;
            for name in arguments.iter().filter_map(|a| a.name.as_deref()) {
                let named = members.get(name).into_iter().flatten().copied();
                found.extend(
                    named.filter(|id| self.declaration(*id).kind == DeclarationKind::Value),
                );
            }
        }
        found
    }

    fn node(&self, id: DeclarationId) -> Option<NodeId> {
        let declaration = self.declaration(id);
        let key = (
            self.files[id.0 as usize].file.as_str(),
            declaration.path.as_str(),
            declaration.kind == DeclarationKind::Function,
        );
        self.nodes.get(&key).cloned()
    }

    fn declaration(&self, id: DeclarationId) -> &'g Declaration {
        &self.files[id.0 as usize].declarations[id.1 as usize]
    }

    fn expression(&self, file: u32, id: ExpressionId) -> &'g Expression {
        self.files[file as usize]
            .expressions
            .get(id as usize)
            .unwrap_or(&Expression::Unknown)
    }

    /// The members that run instead of the chosen one in a type extending the one it was
    /// called on.
    fn overriding(&self, chosen: &Chosen) -> Vec<DeclarationId> {
        let Some(Type::Class(class, _)) = chosen.receiver else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for candidate in &chosen.candidates {
            let called = self.declaration(candidate.id);
            if called.owner.is_none() || called.receiver.is_some() || candidate.constructs {
                continue;
            }
            let mut seen = HashSet::from([class]);
            let mut stack = vec![class];
            while let Some(class) = stack.pop() {
                for &subclass in self.subclasses.get(&class).into_iter().flatten() {
                    if !seen.insert(subclass) {
                        continue;
                    }
                    stack.push(subclass);
                    let members = self.classes[subclass as usize].members.get(&called.name);
                    found.extend(members.into_iter().flatten().copied().filter(|id| {
                        let member = self.declaration(*id);
                        member.kind == called.kind
                            && member.parameters.len() == called.parameters.len()
                    }));
                }
            }
        }
        found
    }

    // ---- types ----

    /// The type `name` means to code inside `within`.
    fn type_named(&self, name: &TypeName, file: u32, within: Option<u32>) -> Type {
        match name {
            TypeName::Unknown => Type::Unknown,
            TypeName::Function {
                receiver,
                parameters,
                result,
            } => Type::Function {
                receiver: receiver
                    .as_ref()
                    .map(|r| Box::new(self.type_named(r, file, within))),
                parameters: parameters
                    .iter()
                    .map(|p| self.type_named(p, file, within))
                    .collect(),
                result: Box::new(self.type_named(result, file, within)),
            },
            TypeName::Named { path, arguments } => {
                if let ([only], true) = (&path[..], arguments.is_empty()) {
                    if let Some(parameter) = self.type_parameter(only, file, within) {
                        return parameter;
                    }
                }
                let arguments: Vec<Type> = arguments
                    .iter()
                    .map(|a| self.type_named(a, file, within))
                    .collect();
                let Some(full) = self.full_name(path, file, within) else {
                    let last = path.last().map_or("_", String::as_str);
                    return Type::outside(last, arguments);
                };
                match (self.class_names.get(&full), self.aliases.get(&full)) {
                    (Some(class), _) => Type::Class(*class, arguments),
                    (None, Some(alias)) => self.expanded(*alias, arguments),
                    _ => Type::Unknown,
                }
            }
        }
    }

    fn expanded(&self, alias: DeclarationId, arguments: Vec<Type>) -> Type {
        let declaration = self.declaration(alias);
        let Some(result) = &declaration.result else {
            return Type::Unknown;
        };
        self.deeper(Type::Unknown, || {
            let substitution = arguments
                .into_iter()
                .enumerate()
                .map(|(i, a)| ((alias, i as u32), a))
                .collect();
            substituted(
                &self.type_named(result, alias.0, Some(alias.1)),
                &substitution,
            )
        })
    }

    fn type_parameter(&self, name: &str, file: u32, within: Option<u32>) -> Option<Type> {
        let mut around = within;
        while let Some(index) = around {
            let declaration = self.declaration((file, index));
            let parameters = &declaration.type_parameters;
            if let Some(at) = parameters.iter().position(|p| p.name == name) {
                return Some(Type::Parameter((file, index), at as u32));
            }
            around = declaration.owner;
        }
        None
    }

    fn is_type(&self, full: &str) -> bool {
        self.class_names.contains_key(full) || self.aliases.contains_key(full)
    }

    /// The full name of the type `path` starts with, as code inside `within` sees it, with
    /// the rest of `path` behind it. `None` if it isn't one of the project's.
    fn full_name(&self, path: &[String], file: u32, within: Option<u32>) -> Option<String> {
        let (first, rest) = path.split_first()?;
        let whole = |mut full: String| {
            for name in rest {
                full = joined(&full, name);
            }
            self.is_type(&full).then_some(full)
        };
        let mut around = within;
        while let Some(index) = around {
            if let Some(class) = self.class_of.get(&(file, index)) {
                if let Some(nested) = self.nested(*class, first, 0) {
                    return whole(nested);
                }
            }
            around = self.declaration((file, index)).owner;
        }
        let (named, is_import) = self.visible_type(first, file);
        match named {
            Some(full) => whole(full),
            None if is_import => None,
            // Written out in full.
            None => Some(path.join(".")).filter(|full| self.is_type(full)),
        }
    }

    /// The type `name` that `file` imports or shares a package with, and whether an import
    /// of its own settles what the name means.
    fn visible_type(&self, name: &str, file: u32) -> (Option<String>, bool) {
        let file = self.files[file as usize];
        if let Some(import) = file.imports.iter().find(|i| i.name == name) {
            return (Some(import.path.clone()).filter(|p| self.is_type(p)), true);
        }
        let packages = std::iter::once(&file.package).chain(
            file.imports
                .iter()
                .filter(|i| i.name == "*")
                .map(|i| &i.path),
        );
        let found = packages
            .map(|package| joined(package, name))
            .find(|full| self.is_type(full));
        (found, false)
    }

    /// The full name of the type `name` declared inside `class` or a type it extends.
    fn nested(&self, class: ClassId, name: &str, steps: usize) -> Option<String> {
        let id = self.classes[class as usize].declarations[0];
        let full = joined(&self.full_name_of(id), name);
        if self.is_type(&full) {
            return Some(full);
        }
        // What a type extends may itself be named by something nested in it, so this only
        // uses what is already known.
        let supertypes = self.supertypes.borrow().get(&class).cloned()?;
        supertypes.iter().find_map(|t| match t {
            Type::Class(base, _) if steps < 16 => self.nested(*base, name, steps + 1),
            _ => None,
        })
    }

    fn full_name_of(&self, id: DeclarationId) -> String {
        let declaration = self.declaration(id);
        let around = match declaration.owner {
            Some(owner) => self.full_name_of((id.0, owner)),
            None => self.files[id.0 as usize].package.clone(),
        };
        joined(&around, &declaration.name)
    }

    /// What a type directly extends, in terms of its own type parameters.
    fn supertypes(&self, class: ClassId) -> Rc<Vec<Type>> {
        if let Some(known) = self.supertypes.borrow().get(&class) {
            return known.clone();
        }
        self.supertypes
            .borrow_mut()
            .insert(class, Rc::new(Vec::new()));
        let mut found = Vec::new();
        for id in &self.classes[class as usize].declarations {
            for name in &self.declaration(*id).supertypes {
                let supertype = self.type_named(name, id.0, Some(id.1));
                if let Type::Class(base, _) = &supertype {
                    self.supertypes(*base);
                }
                if !found.contains(&supertype) {
                    found.push(supertype);
                }
            }
        }
        let found = Rc::new(found);
        self.supertypes.borrow_mut().insert(class, found.clone());
        found
    }

    /// The type of `class`'s own `this`.
    fn own_type(&self, class: ClassId) -> Type {
        let id = self.classes[class as usize].declarations[0];
        let parameters = self.declaration(id).type_parameters.len() as u32;
        Type::Class(
            class,
            (0..parameters).map(|i| Type::Parameter(id, i)).collect(),
        )
    }

    /// What the type parameters of `class` stand for in a type with these arguments.
    fn arguments_of(&self, class: ClassId, arguments: &[Type]) -> Substitution {
        let mut substitution = Substitution::new();
        for id in &self.classes[class as usize].declarations {
            for (index, argument) in arguments.iter().enumerate() {
                substitution.insert((*id, index as u32), argument.clone());
            }
        }
        substitution
    }

    /// A type and everything it extends, nearest first.
    fn ancestry(&self, of: &Type) -> Vec<Type> {
        let mut found = vec![self.bounded(of.clone())];
        let mut at = 0;
        while at < found.len() && found.len() < 200 {
            if let Type::Class(class, arguments) = found[at].clone() {
                let substitution = self.arguments_of(class, &arguments);
                for supertype in self.supertypes(class).iter() {
                    let supertype = substituted(supertype, &substitution);
                    if !found.contains(&supertype) {
                        found.push(supertype);
                    }
                }
            }
            at += 1;
        }
        found
    }

    /// A type parameter's bound, which is all that is known about it.
    fn bounded(&self, of: Type) -> Type {
        let mut of = of;
        for _ in 0..8 {
            let Type::Parameter(id, index) = of else {
                return of;
            };
            of = match &self.declaration(id).type_parameters[index as usize].bound {
                Some(bound) => self.type_named(bound, id.0, Some(id.1)),
                None => return Type::outside("Any", Vec::new()),
            };
        }
        Type::Unknown
    }

    /// Whether something of type `actual` can be given where `expected` is asked for. Adds
    /// what `expected`'s type parameters have to be to `substitution`.
    fn fits(&self, actual: &Type, expected: &Type, substitution: &mut Substitution) -> Fit {
        match (actual, expected) {
            (_, Type::Parameter(id, index)) => {
                let known = substitution.get(&(*id, *index)).cloned();
                match known {
                    None | Some(Type::Unknown) => {
                        substitution.insert((*id, *index), actual.clone());
                    }
                    Some(known) if known == *actual => return Fit::Yes,
                    Some(_) => return Fit::Maybe,
                }
                let bound = &self.declaration(*id).type_parameters[*index as usize].bound;
                match bound {
                    Some(bound) if !matches!(actual, Type::Unknown) => {
                        let bound = self.type_named(bound, id.0, Some(id.1));
                        self.fits(actual, &bound, &mut substitution.clone())
                    }
                    _ => Fit::Yes,
                }
            }
            (Type::Unknown, _) | (_, Type::Unknown) => Fit::Maybe,
            (_, Type::Outside(name, _)) if name == "Any" => Fit::Yes,
            (Type::Outside(name, _), _) if name == "Nothing" || name == "_" => Fit::Maybe,
            (Type::Parameter(..), _) => {
                let bound = self.bounded(actual.clone());
                match self.fits(&bound, expected, substitution) {
                    Fit::No if matches!(&bound, Type::Outside(n, _) if n == "Any") => Fit::Maybe,
                    fit => fit,
                }
            }
            (Type::Class(..), Type::Class(wanted, wanted_arguments)) => {
                for ancestor in self.ancestry(actual) {
                    if let Type::Class(class, arguments) = ancestor {
                        if class == *wanted {
                            self.unify(&arguments, wanted_arguments, substitution);
                            return Fit::Yes;
                        }
                    }
                }
                Fit::No
            }
            (Type::Class(..), Type::Outside(wanted, wanted_arguments)) => {
                let mut is_open = false;
                for ancestor in self.ancestry(actual) {
                    if let Type::Outside(name, arguments) = ancestor {
                        if name == *wanted {
                            self.unify(&arguments, wanted_arguments, substitution);
                            return Fit::Yes;
                        }
                        is_open = true;
                    }
                }
                match is_open && !library::is_final(wanted) {
                    true => Fit::Maybe,
                    false => Fit::No,
                }
            }
            (Type::Class(..), Type::Function { .. }) => Fit::No,
            // Nothing outside the project extends one of its types, but a lambda can stand
            // for an interface.
            (Type::Outside(..), Type::Class(..)) => Fit::No,
            (Type::Function { .. }, Type::Class(..)) => Fit::Maybe,
            (Type::Outside(name, arguments), Type::Outside(wanted, wanted_arguments)) => {
                let fit = library::fits(name, wanted);
                if fit != Some(false) {
                    self.unify(arguments, wanted_arguments, substitution);
                }
                match fit {
                    Some(true) => Fit::Yes,
                    Some(false) => Fit::No,
                    None => Fit::Maybe,
                }
            }
            (Type::Outside(name, _), Type::Function { .. }) => match library::is_final(name) {
                true => Fit::No,
                false => Fit::Maybe,
            },
            (Type::Function { .. }, Type::Outside(wanted, _)) => match library::is_final(wanted) {
                true => Fit::No,
                false => Fit::Maybe,
            },
            (
                Type::Function {
                    parameters, result, ..
                },
                Type::Function {
                    parameters: wanted,
                    result: wanted_result,
                    ..
                },
            ) => {
                self.unify(parameters, wanted, substitution);
                self.fits(result, wanted_result, substitution);
                match parameters.len() == wanted.len() {
                    true => Fit::Yes,
                    false => Fit::Maybe,
                }
            }
        }
    }

    fn unify(&self, actual: &[Type], expected: &[Type], substitution: &mut Substitution) {
        for (actual, expected) in actual.iter().zip(expected) {
            self.fits(actual, expected, substitution);
        }
    }

    // ---- scopes ----

    fn scope(&self, file: u32, scope: u32) -> Option<&'g Scope> {
        self.files[file as usize].scopes.get(scope as usize)
    }

    /// The declaration code in `scope` is in, for what its type names mean.
    fn declared_in(&self, file: u32, scope: u32) -> Option<u32> {
        let mut at = Some(scope);
        while let Some(scope) = at.and_then(|s| self.scope(file, s)) {
            if let Within::Declaration(index) = scope.within {
                return Some(index);
            }
            at = scope.parent;
        }
        None
    }

    fn type_in(&self, name: &TypeName, file: u32, scope: u32) -> Type {
        self.type_named(name, file, self.declared_in(file, scope))
    }

    /// Whose members code in `scope` can use without naming them, nearest first, each with
    /// what the code there can call it by.
    fn receivers(&self, file: u32, scope: u32) -> Vec<(Held, Option<&'g str>)> {
        let mut found = Vec::new();
        let mut at = Some(scope);
        while let Some(scope) = at.and_then(|s| self.scope(file, s)) {
            at = scope.parent;
            match &scope.within {
                Within::File => {}
                Within::Declaration(index) => {
                    let declaration = self.declaration((file, *index));
                    let name = Some(declaration.name.as_str());
                    if let Some(&class) = self.class_of.get(&(file, *index)) {
                        found.push((Held::Value(self.own_type(class)), name));
                        found.push((Held::Static(class), None));
                    } else if let Some(receiver) = &declaration.receiver {
                        let receiver = self.type_named(receiver, file, Some(*index));
                        found.push((Held::Value(receiver), name));
                    }
                }
                Within::Lambda { call, argument } => {
                    let name = match self.expression(file, *call) {
                        Expression::Call { callee, .. } => self.last_name(file, *callee),
                        _ => None,
                    };
                    if let Some(receiver) = self.lambda(file, *call, *argument).0 {
                        found.push((Held::Value(receiver), name));
                    }
                }
                Within::Stated(name) => {
                    let named = self.type_in(name, file, scope.parent.unwrap_or(0));
                    if let Type::Function {
                        receiver: Some(receiver),
                        ..
                    } = named
                    {
                        found.push((Held::Value(*receiver), None));
                    }
                }
                Within::Anonymous(types) => {
                    for name in types {
                        found.push((
                            Held::Value(self.type_in(name, file, scope.parent.unwrap_or(0))),
                            None,
                        ));
                    }
                }
            }
        }
        found
    }

    fn last_name(&self, file: u32, id: ExpressionId) -> Option<&'g str> {
        match self.expression(file, id) {
            Expression::Name { name, .. } | Expression::Member { name, .. } => Some(name),
            _ => None,
        }
    }

    /// The receiver, parameters and result asked of the lambda that is argument number
    /// `argument` of a call.
    fn lambda(&self, file: u32, call: ExpressionId, argument: u32) -> (Option<Type>, Vec<Type>) {
        let chosen = self.call(file, call);
        for candidate in &chosen.candidates {
            let declaration = self.declaration(candidate.id);
            let parameter = candidate
                .given_to
                .get(argument as usize)
                .and_then(|p| declaration.parameters.get(*p));
            let Some(parameter) = parameter else {
                continue;
            };
            let wanted =
                self.type_named(&parameter.type_name, candidate.id.0, Some(candidate.id.1));
            let mut wanted = substituted(&wanted, &candidate.substitution);
            // An interface with one function can be given as a lambda.
            if let Type::Class(class, arguments) = &wanted {
                let members = &self.classes[*class as usize].members;
                let mut functions = members
                    .values()
                    .flatten()
                    .filter(|id| self.declaration(**id).kind == DeclarationKind::Function);
                if let (Some(only), None) = (functions.next(), functions.next()) {
                    let function = self.declaration(*only);
                    let substitution = self.arguments_of(*class, arguments);
                    wanted = Type::Function {
                        receiver: None,
                        parameters: function
                            .parameters
                            .iter()
                            .map(|p| self.type_named(&p.type_name, only.0, Some(only.1)))
                            .map(|t| substituted(&t, &substitution))
                            .collect(),
                        result: Box::new(Type::Unknown),
                    };
                }
            }
            return match wanted {
                Type::Function {
                    receiver,
                    parameters,
                    ..
                } => (receiver.map(|r| *r), parameters),
                Type::Outside(..) => (Some(Type::some_outside()), Vec::new()),
                _ => (Some(Type::Unknown), Vec::new()),
            };
        }
        let Some((name, receiver)) = &chosen.library else {
            return match &chosen.result {
                Some(result) if !result.may_hold_project_type() => {
                    (Some(Type::some_outside()), vec![Type::some_outside(); 3])
                }
                _ => (Some(Type::Unknown), Vec::new()),
            };
        };
        let Expression::Call {
            arguments, types, ..
        } = self.expression(file, call)
        else {
            return (None, Vec::new());
        };
        let given = arguments
            .first()
            .filter(|_| argument > 0)
            .map(|a| self.type_of(file, a.value));
        let receiver = receiver.as_ref().map(|r| self.as_library_type(r));
        if let Some(lambda) = library::lambda(name, receiver.as_ref(), given.as_ref()) {
            return lambda;
        }
        let is_open = receiver.iter().any(Type::may_hold_project_type)
            || given.iter().any(Type::may_hold_project_type)
            || !types.is_empty();
        match is_open {
            true => (Some(Type::Unknown), Vec::new()),
            false => (Some(Type::some_outside()), vec![Type::some_outside(); 3]),
        }
    }

    /// The type itself, or the one of the language's collections it extends.
    fn as_library_type(&self, of: &Type) -> Type {
        let ancestry = self.ancestry(of);
        let collection = ancestry
            .iter()
            .find(|t| matches!(t, Type::Outside(_, arguments) if !arguments.is_empty()));
        match (&ancestry[0], collection) {
            (Type::Class(..), Some(collection)) => {
                let element = library::element(collection);
                // Kept as itself for `let` and the like.
                Type::Outside("_of".to_string(), vec![ancestry[0].clone(), element])
            }
            (own, _) => own.clone(),
        }
    }

    // ---- expressions ----

    /// Runs `find` unless this is already too deep.
    fn deeper<T>(&self, otherwise: T, find: impl FnOnce() -> T) -> T {
        let depth = self.depth.get();
        if depth >= MAX_DEPTH {
            return otherwise;
        }
        self.depth.set(depth + 1);
        let found = find();
        self.depth.set(depth);
        found
    }

    fn type_of(&self, file: u32, id: ExpressionId) -> Type {
        match self.held(file, id) {
            Held::Value(held) => held,
            Held::Static(class) => match self.classes[class as usize].companions.first() {
                Some(companion) => self.own_type(*companion),
                None => Type::Unknown,
            },
        }
    }

    fn held(&self, file: u32, id: ExpressionId) -> Held {
        if let Some(known) = self.held.borrow().get(&(file, id)) {
            return known.clone();
        }
        let unknown = Held::Value(Type::Unknown);
        self.held.borrow_mut().insert((file, id), unknown.clone());
        let found = self.deeper(unknown, || self.find_held(file, id));
        self.held.borrow_mut().insert((file, id), found.clone());
        found
    }

    fn find_held(&self, file: u32, id: ExpressionId) -> Held {
        Held::Value(match self.expression(file, id) {
            Expression::Unknown | Expression::Callable { .. } => Type::Unknown,
            Expression::Literal(name) => Type::outside(name, Vec::new()),
            Expression::Typed { type_name, scope } => self.type_in(type_name, file, *scope),
            Expression::Name { name, scope, local } => match local {
                Some(local) => return self.held(file, *local),
                None => return self.value_named(name, file, *scope).0,
            },
            Expression::Member { of, name } => {
                let of = self.held(file, *of);
                return self.member_value(&of, name, file).0;
            }
            Expression::Call { .. } => self.result_of(file, id),
            Expression::This { label, scope } => self
                .receivers(file, *scope)
                .into_iter()
                .find_map(|(held, name)| match held {
                    Held::Value(held) if label.is_none() || label.as_deref() == name => Some(held),
                    _ => None,
                })
                .unwrap_or(Type::Unknown),
            Expression::Super { scope } => self
                .receivers(file, *scope)
                .into_iter()
                .find_map(|(held, _)| match held {
                    Held::Value(Type::Class(class, _)) => Some(self.supertypes(class)),
                    _ => None,
                })
                .and_then(|supertypes| supertypes.first().cloned())
                .unwrap_or(Type::Unknown),
            Expression::Lambda { parameters, result } => Type::Function {
                receiver: None,
                parameters: vec![Type::Unknown; parameters.unwrap_or(0) as usize],
                result: Box::new(match result {
                    Some(result) => self.type_of(file, *result),
                    None => Type::some_outside(),
                }),
            },
            Expression::LambdaParameter {
                call,
                argument,
                index,
            } => {
                let (_, parameters) = self.lambda(file, *call, *argument);
                parameters
                    .get(*index as usize)
                    .cloned()
                    .unwrap_or(Type::Unknown)
            }
            Expression::StatedParameter { of, index, scope } => {
                match self.type_in(of, file, *scope) {
                    Type::Function { parameters, .. } => parameters
                        .get(*index as usize)
                        .cloned()
                        .unwrap_or(Type::Unknown),
                    _ => Type::Unknown,
                }
            }
            Expression::Provided { by, scope } => {
                let by = self.type_of(file, *by);
                let given = [Type::Unknown, Type::Unknown];
                match self.operator(&by, "provideDelegate", &given, file, *scope) {
                    Type::Unknown => by,
                    provided => provided,
                }
            }
            Expression::Either(options) => {
                let types: Vec<Type> = options.iter().map(|o| self.type_of(file, *o)).collect();
                self.common(&types)
            }
            Expression::Element(of) => {
                let of = self.type_of(file, *of);
                match self.as_library_type(&of) {
                    Type::Class(..) => Type::Unknown,
                    of => library::element(&of),
                }
            }
            Expression::Component { of, index, scope } => {
                let of = self.type_of(file, *of);
                self.component(&of, *index, file, *scope)
            }
            Expression::Delegated { to, scope } => {
                let to = self.type_of(file, *to);
                self.delegated(to, file, *scope)
            }
        })
    }

    fn component(&self, of: &Type, index: u32, file: u32, scope: u32) -> Type {
        if let Type::Class(class, arguments) = of {
            // A data class is taken apart in the order of its constructor's parameters.
            let id = self.classes[*class as usize].declarations[0];
            if let Some(parameter) = self.declaration(id).parameters.get(index as usize) {
                let held = self.type_named(&parameter.type_name, id.0, Some(id.1));
                return substituted(&held, &self.arguments_of(*class, arguments));
            }
        }
        match library::component(of, index) {
            Type::Unknown => {
                let name = format!("component{}", index + 1);
                self.operator(of, &name, &[], file, scope)
            }
            held => held,
        }
    }

    /// The nearest type all of these are, not counting the unknown ones.
    fn common(&self, types: &[Type]) -> Type {
        let is_known = |t: &&Type| match t {
            Type::Unknown => false,
            Type::Outside(name, _) => name != "Nothing",
            _ => true,
        };
        let mut known = types.iter().filter(is_known);
        let Some(first) = known.next() else {
            return Type::Unknown;
        };
        let others: Vec<&Type> = known.filter(|t| *t != first).collect();
        if others.is_empty() {
            return first.clone();
        }
        let is_shared = |shared: &Type| {
            others
                .iter()
                .all(|t| self.fits(t, shared, &mut Substitution::new()) == Fit::Yes)
        };
        self.ancestry(first)
            .into_iter()
            .find(is_shared)
            .unwrap_or(Type::Unknown)
    }

    /// The type of a property left to a value of type `to`.
    fn delegated(&self, to: Type, file: u32, scope: u32) -> Type {
        let given = [Type::Unknown, Type::Unknown];
        match self.operator(&to, "getValue", &given, file, scope) {
            Type::Unknown => match &to {
                Type::Outside(name, arguments) if name == "Lazy" && arguments.len() == 1 => {
                    arguments[0].clone()
                }
                Type::Outside(name, arguments)
                    if matches!(name.as_str(), "ReadOnlyProperty" | "ReadWriteProperty")
                        && arguments.len() == 2 =>
                {
                    arguments[1].clone()
                }
                Type::Outside(..) if !to.may_hold_project_type() => Type::some_outside(),
                _ => Type::Unknown,
            },
            held => held,
        }
    }

    /// What the operator function `name` of `on` gives back, if the project declares it.
    fn operator(&self, on: &Type, name: &str, given: &[Type], file: u32, scope: u32) -> Type {
        let candidates = self.called_on(&Held::Value(on.clone()), name, file, scope, &|id| {
            let parameters = &self.declaration(id).parameters;
            (parameters.len() == given.len()).then(|| (Fit::Yes, Substitution::new(), Vec::new()))
        });
        match &candidates[..] {
            [candidate, ..] => substituted(&self.returned(candidate.id), &candidate.substitution),
            [] => Type::Unknown,
        }
    }

    /// The stated or inferred type of a value, or of what a function gives back.
    fn returned(&self, id: DeclarationId) -> Type {
        if let Some(known) = self.results.borrow().get(&id) {
            return known.clone();
        }
        self.results.borrow_mut().insert(id, Type::Unknown);
        let declaration = self.declaration(id);
        let found = match (&declaration.result, declaration.value) {
            (Some(result), _) => self.type_named(result, id.0, Some(id.1)),
            (None, Some(value)) => self.deeper(Type::Unknown, || self.type_of(id.0, value)),
            (None, None) => match declaration.kind {
                DeclarationKind::Function => Type::some_outside(),
                _ => Type::Unknown,
            },
        };
        self.results.borrow_mut().insert(id, found.clone());
        found
    }

    /// The value or type `name` means to code in `scope`, and the declaration behind it.
    fn value_named(&self, name: &str, file: u32, scope: u32) -> (Held, Option<Candidate>) {
        for (receiver, _) in self.receivers(file, scope) {
            let found = self.member_value(&receiver, name, file);
            if found.1.is_some() || matches!(found.0, Held::Static(_)) {
                return found;
            }
            if let (Held::Static(_), Held::Value(Type::Class(..))) = (&receiver, &found.0) {
                return found;
            }
        }
        let of_file = self.files[file as usize];
        let imported = of_file.imports.iter().find(|i| i.name == name);
        let paths: Vec<String> = match imported {
            Some(import) => vec![import.path.clone()],
            None => std::iter::once(&of_file.package)
                .chain(
                    of_file
                        .imports
                        .iter()
                        .filter(|i| i.name == "*")
                        .map(|i| &i.path),
                )
                .map(|package| joined(package, name))
                .collect(),
        };
        for path in paths {
            let (package, name) = path.rsplit_once('.').unwrap_or(("", &path));
            let values = self.top_level.get(&(package, name));
            let value = values.into_iter().flatten().copied().find(|id| {
                self.declaration(*id).kind == DeclarationKind::Value && self.can_see(*id, file)
            });
            if let Some(id) = value {
                return (Held::Value(self.returned(id)), Some(plain(id)));
            }
            if let Some(&class) = self.class_names.get(&path) {
                return (self.named_class(class), None);
            }
            // `import Color.RED`, and `import Settings.current`.
            if let Some(&class) = self.class_names.get(package) {
                let found = self.member_value(&self.named_class(class), name, file);
                if found.1.is_some() {
                    return found;
                }
            }
        }
        let is_outside = imported.is_some();
        match is_outside {
            true => (Held::Value(Type::some_outside()), None),
            false => (Held::Value(Type::Unknown), None),
        }
    }

    /// What a type's name stands for as a value.
    fn named_class(&self, class: ClassId) -> Held {
        let id = self.classes[class as usize].declarations[0];
        match self.declaration(id).kind {
            DeclarationKind::Object | DeclarationKind::Companion => {
                Held::Value(self.own_type(class))
            }
            _ => Held::Static(class),
        }
    }

    fn can_see(&self, id: DeclarationId, file: u32) -> bool {
        id.0 == file || !self.declaration(id).is_private || self.declaration(id).owner.is_some()
    }

    /// The property, object or type `name` of `of`.
    fn member_value(&self, of: &Held, name: &str, file: u32) -> (Held, Option<Candidate>) {
        let unknown = || (Held::Value(Type::Unknown), None);
        let on = match of {
            Held::Static(class) => {
                if let Some(nested) = self.nested(*class, name, 0) {
                    if let Some(&nested) = self.class_names.get(&nested) {
                        return (self.named_class(nested), None);
                    }
                }
                for ancestor in self.ancestry(&self.own_type(*class)) {
                    let Type::Class(ancestor, _) = ancestor else {
                        continue;
                    };
                    for companion in self.classes[ancestor as usize].companions.clone() {
                        let companion = Held::Value(self.own_type(companion));
                        let found = self.member_value(&companion, name, file);
                        if found.1.is_some() {
                            return found;
                        }
                    }
                }
                return unknown();
            }
            Held::Value(on) => on,
        };
        for ancestor in self.ancestry(on) {
            let Type::Class(class, arguments) = &ancestor else {
                continue;
            };
            let members = self.classes[*class as usize].members.get(name);
            let value = members
                .into_iter()
                .flatten()
                .find(|id| self.declaration(**id).kind == DeclarationKind::Value);
            if let Some(&id) = value {
                let held = substituted(&self.returned(id), &self.arguments_of(*class, arguments));
                let mut found = plain(id);
                found.fit = Fit::Yes;
                return (Held::Value(held), Some(found));
            }
        }
        let extensions = self.extensions.get(name).into_iter().flatten().copied();
        for id in extensions.filter(|id| self.declaration(*id).kind == DeclarationKind::Value) {
            let mut substitution = Substitution::new();
            if self.imports(file, id, name).is_none() {
                continue;
            }
            let Some(receiver) = &self.declaration(id).receiver else {
                continue;
            };
            let receiver = self.type_named(receiver, id.0, Some(id.1));
            let fit = self.fits(on, &receiver, &mut substitution);
            if fit == Fit::Yes || (fit == Fit::Maybe && matches!(on, Type::Outside(..))) {
                let held = substituted(&self.returned(id), &substitution);
                let mut found = plain(id);
                found.fit = fit;
                return (Held::Value(held), Some(found));
            }
        }
        match on {
            Type::Outside(..) => (Held::Value(library::property(on, name)), None),
            _ => unknown(),
        }
    }

    /// How `file` comes to know the function or value `id` of no type by `name`: by an
    /// import of its own (`true`), or from a package it sees all of.
    fn imports(&self, file: u32, id: DeclarationId, name: &str) -> Option<bool> {
        let declaration = self.declaration(id);
        if !self.can_see(id, file) {
            return None;
        }
        let of_file = self.files[file as usize];
        let around = match declaration.owner {
            Some(owner) => self.full_name_of((id.0, owner)),
            None => self.files[id.0 as usize].package.clone(),
        };
        let is_named = of_file.imports.iter().any(|i| {
            i.name == name
                && i.path
                    .rsplit_once('.')
                    .is_some_and(|(p, n)| p == around && n == declaration.name)
        });
        if is_named {
            return Some(true);
        }
        let is_seen = name == declaration.name
            && ((declaration.owner.is_none() && around == of_file.package)
                || of_file
                    .imports
                    .iter()
                    .any(|i| i.name == "*" && i.path == around));
        is_seen.then_some(false)
    }

    // ---- calls ----

    /// A function or value used by its name alone.
    fn mentioned(&self, file: u32, id: ExpressionId) -> Chosen {
        let (held, found) = match self.expression(file, id) {
            Expression::Name { name, scope, .. } => self.value_named(name, file, *scope),
            Expression::Member { of, name } => {
                let of = self.held(file, *of);
                let (held, found) = self.member_value(&of, name, file);
                let on = match of {
                    Held::Value(on) => on,
                    Held::Static(_) => Type::Unknown,
                };
                if let Some(found) = found {
                    return Chosen {
                        candidates: vec![found],
                        confidence: Some(Confidence::Exact),
                        receiver: Some(on),
                        ..Chosen::default()
                    };
                }
                (held, found)
            }
            _ => return Chosen::default(),
        };
        let candidate = found.or_else(|| match held {
            Held::Static(class) | Held::Value(Type::Class(class, _)) => {
                Some(plain(self.classes[class as usize].declarations[0]))
            }
            _ => None,
        });
        Chosen {
            confidence: candidate.is_some().then_some(Confidence::Exact),
            candidates: candidate.into_iter().collect(),
            ..Chosen::default()
        }
    }

    /// The function `::name` or `of::name` means, whatever it takes.
    fn handed_on(&self, of: Option<ExpressionId>, name: &str, file: u32, scope: u32) -> Chosen {
        let take = |_| Some((Fit::Yes, Substitution::new(), Vec::new()));
        let mut found = Vec::new();
        if let Some(of) = of {
            let on = self.held(file, of);
            found = self.called_on(&on, name, file, scope, &take);
            if found.is_empty() {
                found.extend(self.member_value(&on, name, file).1);
            }
            // `Cart::of` can also mean the companion object's.
            if let (true, Held::Value(Type::Class(class, _))) = (found.is_empty(), &on) {
                let on = self.named_class(*class);
                found = self.called_on(&on, name, file, scope, &take);
            }
        } else {
            let of_file = self.files[file as usize];
            for (receiver, _) in self.receivers(file, scope) {
                if found.is_empty() {
                    found = self.called_on(&receiver, name, file, scope, &take);
                }
            }
            let named = of_file.imports.iter().filter(|i| i.name == name);
            let mut paths: Vec<String> = named.map(|i| i.path.clone()).collect();
            if paths.is_empty() {
                paths.push(joined(&of_file.package, name));
                let all = of_file.imports.iter().filter(|i| i.name == "*");
                paths.extend(all.map(|i| joined(&i.path, name)));
            }
            for path in paths {
                if !found.is_empty() {
                    break;
                }
                let key = path.rsplit_once('.').unwrap_or(("", &path));
                let functions = self.top_level.get(&key).into_iter().flatten();
                found.extend(
                    functions
                        .filter(|id| self.can_see(**id, file))
                        .map(|id| plain(*id)),
                );
                if let Some(class) = self.class_names.get(&path) {
                    found.push(plain(self.classes[*class as usize].declarations[0]));
                }
            }
        }
        let mut chosen = Chosen {
            confidence: (!found.is_empty()).then_some(Confidence::Exact),
            candidates: found,
            ..Chosen::default()
        };
        self.settle(&mut chosen, file);
        chosen
    }

    fn call(&self, file: u32, id: ExpressionId) -> Rc<Chosen> {
        if let Some(known) = self.chosen.borrow().get(&(file, id)) {
            return known.clone();
        }
        self.chosen
            .borrow_mut()
            .insert((file, id), Rc::new(Chosen::default()));
        let mut found = self.deeper(Chosen::default(), || self.find_called(file, id));
        self.settle(&mut found, file);
        let found = Rc::new(found);
        self.chosen.borrow_mut().insert((file, id), found.clone());
        found
    }

    /// Keeps the declarations a call most likely means, and says how sure that is.
    fn settle(&self, chosen: &mut Chosen, file: u32) {
        if chosen.candidates.len() > 1 {
            let best = chosen.candidates.iter().map(|c| c.fit).max();
            chosen.candidates.retain(|c| Some(c.fit) == best);
        }
        if chosen.candidates.len() > 1 {
            // The one for the narrowest type wins.
            let narrower = |a: &Candidate, b: &Candidate| {
                let (a, b) = (self.signature(a.id), self.signature(b.id));
                a.len() == b.len()
                    && a != b
                    && a.iter()
                        .zip(&b)
                        .all(|(a, b)| self.fits(a, b, &mut Substitution::new()) == Fit::Yes)
                    && !b
                        .iter()
                        .zip(&a)
                        .all(|(b, a)| self.fits(b, a, &mut Substitution::new()) == Fit::Yes)
            };
            let narrowest = chosen.candidates.iter().position(|a| {
                let others = chosen.candidates.iter().filter(|b| b.id != a.id);
                others.into_iter().all(|b| narrower(a, b))
            });
            if let (Some(at), Some(Fit::Yes)) =
                (narrowest, chosen.candidates.first().map(|c| c.fit))
            {
                chosen.candidates = vec![chosen.candidates.swap_remove(at)];
            }
        }
        if chosen.candidates.len() > 1 {
            // Several parts of a project can each have a helper of the same name.
            let module = module_of(&self.files[file as usize].file);
            let is_own = |c: &Candidate| module_of(&self.files[c.id.0 as usize].file) == module;
            if chosen.candidates.iter().any(is_own) {
                chosen.candidates.retain(is_own);
            }
        }
        if chosen.confidence == Some(Confidence::Exact) && chosen.candidates.len() > 1 {
            chosen.confidence = Some(Confidence::Probable);
        }
    }

    /// The types a function is given: its receiver's and its parameters'.
    fn signature(&self, id: DeclarationId) -> Vec<Type> {
        let declaration = self.declaration(id);
        declaration
            .receiver
            .iter()
            .chain(declaration.parameters.iter().map(|p| &p.type_name))
            .map(|name| self.type_named(name, id.0, Some(id.1)))
            .collect()
    }

    fn find_called(&self, file: u32, id: ExpressionId) -> Chosen {
        let Expression::Call {
            callee,
            types,
            arguments,
            scope,
        } = self.expression(file, id)
        else {
            return Chosen::default();
        };
        let shape = Shape {
            file,
            scope: *scope,
            types,
            arguments,
        };
        let sure = |candidates: Vec<Candidate>, receiver: Option<Type>| Chosen {
            confidence: Some(Confidence::Exact),
            candidates,
            receiver,
            ..Chosen::default()
        };
        match self.expression(file, *callee) {
            Expression::Name { name, scope, local } => {
                let mut confidence = Confidence::Exact;
                if let Some(local) = local {
                    match self.type_of(file, *local) {
                        Type::Function { result, .. } => {
                            return Chosen {
                                result: Some(*result),
                                ..Chosen::default()
                            }
                        }
                        on @ Type::Class(..) => {
                            let invoked = self.invoked(&on, &shape);
                            if !invoked.is_empty() {
                                return sure(invoked, Some(on));
                            }
                        }
                        Type::Unknown => confidence = Confidence::Probable,
                        _ => {}
                    }
                }
                let mut found = self.called_by_name(name, *scope, &shape);
                if found.confidence == Some(Confidence::Exact) {
                    found.confidence = Some(confidence);
                }
                found
            }
            Expression::Member { of, name } => {
                let is_super = matches!(self.expression(file, *of), Expression::Super { .. });
                let on = self.held(file, *of);
                let candidates =
                    self.called_on(&on, name, file, *scope, &|id| self.takes(id, &shape));
                let receiver = match &on {
                    Held::Value(on) if !is_super => Some(on.clone()),
                    _ => None,
                };
                if !candidates.is_empty() {
                    return self.on_receiver(candidates, name, receiver, &on, &shape);
                }
                // A function held in a property.
                let (held, value) = self.member_value(&on, name, file);
                if value.is_some() {
                    match held {
                        Held::Value(Type::Function { result, .. }) => {
                            return Chosen {
                                result: Some(*result),
                                ..Chosen::default()
                            }
                        }
                        Held::Value(on @ Type::Class(..)) => {
                            let invoked = self.invoked(&on, &shape);
                            if !invoked.is_empty() {
                                return sure(invoked, Some(on));
                            }
                        }
                        _ => {}
                    }
                }
                match (&on, value) {
                    (Held::Value(on), None) => self.unfollowed(name, on, &shape),
                    _ => Chosen::default(),
                }
            }
            _ => match self.type_of(file, *callee) {
                Type::Function { result, .. } => Chosen {
                    result: Some(*result),
                    ..Chosen::default()
                },
                on @ Type::Class(..) => sure(self.invoked(&on, &shape), Some(on)),
                _ => Chosen::default(),
            },
        }
    }

    /// How sure a call on something is, given what was found for it.
    fn on_receiver(
        &self,
        candidates: Vec<Candidate>,
        name: &str,
        receiver: Option<Type>,
        on: &Held,
        shape: &Shape,
    ) -> Chosen {
        let is_known = !matches!(on, Held::Value(Type::Unknown));
        let mut candidates = candidates;
        let is_extension = |c: &Candidate| self.declaration(c.id).receiver.is_some();
        let confidence = if candidates.iter().all(|c| c.fit == Fit::Yes) && is_known {
            Confidence::Exact
        } else if candidates.iter().any(is_extension) {
            // Imported by its own name for a reason, unless the call could be to a member.
            let is_named = candidates
                .iter()
                .all(|c| self.imports(shape.file, c.id, name) == Some(true));
            let members = match is_known {
                true => Vec::new(),
                false => self.guessed(name, shape),
            };
            let is_only = members.is_empty();
            candidates.extend(members);
            match is_named && is_only {
                true => Confidence::Exact,
                false => Confidence::Probable,
            }
        } else {
            Confidence::Exact
        };
        Chosen {
            candidates,
            confidence: Some(confidence),
            receiver,
            ..Chosen::default()
        }
    }

    /// A call to something the project doesn't declare, or that can't be told.
    fn unfollowed(&self, name: &str, on: &Type, shape: &Shape) -> Chosen {
        let is_outside = match self.bounded(on.clone()) {
            Type::Unknown => false,
            Type::Class(..) => self
                .ancestry(on)
                .iter()
                .all(|t| !matches!(t, Type::Unknown)),
            _ => true,
        };
        if is_outside {
            return Chosen {
                library: Some((name.to_string(), Some(on.clone()))),
                ..Chosen::default()
            };
        }
        let candidates = self.guessed(name, shape);
        let confidence = match candidates.len() {
            1 if !library::declares(name) => Confidence::Probable,
            _ => Confidence::Heuristic,
        };
        Chosen {
            confidence: (!candidates.is_empty()).then_some(confidence),
            candidates,
            library: Some((name.to_string(), Some(Type::Unknown))),
            is_guess: true,
            ..Chosen::default()
        }
    }

    /// Every type's member `name` that could take the call.
    fn guessed(&self, name: &str, shape: &Shape) -> Vec<Candidate> {
        self.members
            .get(name)
            .into_iter()
            .flatten()
            .filter(|id| self.declaration(**id).kind == DeclarationKind::Function)
            .filter_map(|id| self.takes(*id, shape).map(|taken| (id, taken)))
            .map(|(id, (_, substitution, given_to))| Candidate {
                id: *id,
                substitution,
                constructs: false,
                fit: Fit::Maybe,
                given_to,
            })
            .collect()
    }

    fn invoked(&self, on: &Type, shape: &Shape) -> Vec<Candidate> {
        let on = Held::Value(on.clone());
        self.called_on(&on, "invoke", shape.file, shape.scope, &|id| {
            self.takes(id, shape)
        })
    }

    /// The members of `on` and the extensions for it that `take` accepts.
    fn called_on(
        &self,
        on: &Held,
        name: &str,
        file: u32,
        scope: u32,
        take: &Take,
    ) -> Vec<Candidate> {
        let on = match on {
            Held::Value(on) => on.clone(),
            Held::Static(class) => {
                if let Some(nested) = self.nested(*class, name, 0) {
                    if let Some(&nested) = self.class_names.get(&nested) {
                        return self.constructed(nested, take);
                    }
                }
                for ancestor in self.ancestry(&self.own_type(*class)) {
                    let Type::Class(ancestor, _) = ancestor else {
                        continue;
                    };
                    for companion in &self.classes[ancestor as usize].companions {
                        let companion = Held::Value(self.own_type(*companion));
                        let found = self.called_on(&companion, name, file, scope, take);
                        if !found.is_empty() {
                            return found;
                        }
                    }
                }
                return Vec::new();
            }
        };
        for ancestor in self.ancestry(&on) {
            let Type::Class(class, arguments) = &ancestor else {
                continue;
            };
            let members = self.classes[*class as usize].members.get(name);
            let mut found = Vec::new();
            for id in members.into_iter().flatten().copied() {
                if self.declaration(id).kind != DeclarationKind::Function {
                    continue;
                }
                if let Some((fit, mut substitution, given_to)) = take(id) {
                    substitution.extend(self.arguments_of(*class, arguments));
                    found.push(Candidate {
                        id,
                        substitution,
                        constructs: false,
                        fit,
                        given_to,
                    });
                }
            }
            // The nearest one that takes the arguments hides the ones it overrides.
            if !found.is_empty() {
                return found;
            }
        }
        self.extensions_of(&on, name, file, scope, take)
    }

    fn extensions_of(
        &self,
        on: &Type,
        name: &str,
        file: u32,
        scope: u32,
        take: &Take,
    ) -> Vec<Candidate> {
        let renamed = self.files[file as usize]
            .imports
            .iter()
            .find(|i| i.name == name)
            .and_then(|i| i.path.rsplit_once('.'))
            .map_or(name, |(_, original)| original);
        let Some(extensions) = self.extensions.get(renamed) else {
            return Vec::new();
        };
        let mut around: Option<Vec<ClassId>> = None;
        let mut found = Vec::new();
        for &id in extensions {
            let declaration = self.declaration(id);
            if declaration.kind != DeclarationKind::Function {
                continue;
            }
            let is_visible = self.imports(file, id, name).is_some()
                || declaration.owner.is_some_and(|owner| {
                    let around = around.get_or_insert_with(|| self.classes_around(file, scope));
                    self.class_of
                        .get(&(id.0, owner))
                        .is_some_and(|class| around.contains(class))
                });
            let (true, Some(receiver)) = (is_visible, &declaration.receiver) else {
                continue;
            };
            let Some((fit, mut substitution, given_to)) = take(id) else {
                continue;
            };
            let receiver = self.type_named(receiver, id.0, Some(id.1));
            let mut of_receiver = Substitution::new();
            let on_fit = self.fits(on, &receiver, &mut of_receiver);
            if on_fit == Fit::No {
                continue;
            }
            for (parameter, held) in of_receiver {
                if held != Type::Unknown {
                    substitution.insert(parameter, held);
                }
            }
            found.push(Candidate {
                id,
                substitution,
                constructs: false,
                fit: on_fit.min(fit),
                given_to,
            });
        }
        found
    }

    /// The types whose members code in `scope` has, for the extensions declared in them.
    fn classes_around(&self, file: u32, scope: u32) -> Vec<ClassId> {
        let mut found = Vec::new();
        for (receiver, _) in self.receivers(file, scope) {
            let types = match receiver {
                Held::Value(on) => self.ancestry(&on),
                Held::Static(class) => self.ancestry(&self.own_type(class)),
            };
            for class in types {
                if let Type::Class(class, _) = class {
                    found.push(class);
                    found.extend(&self.classes[class as usize].companions);
                }
            }
        }
        found
    }

    /// `Cart(...)`: the type's constructor, or the function its companion lets its name be
    /// called as.
    fn constructed(&self, class: ClassId, take: &Take) -> Vec<Candidate> {
        let declarations = &self.classes[class as usize].declarations;
        let first = self.declaration(declarations[0]);
        let own = match first.kind {
            DeclarationKind::Type => self.classes[class as usize].companions.clone(),
            _ => vec![class],
        };
        let taken = declarations.iter().find_map(|id| Some((*id, take(*id)?)));
        if first.kind != DeclarationKind::Type || first.is_abstract || taken.is_none() {
            for object in own {
                let mut found = Vec::new();
                let members = self.classes[object as usize].members.get("invoke");
                for id in members.into_iter().flatten().copied() {
                    if let Some((fit, substitution, given_to)) = take(id) {
                        found.push(Candidate {
                            id,
                            substitution,
                            constructs: false,
                            fit,
                            given_to,
                        });
                    }
                }
                if !found.is_empty() {
                    return found;
                }
            }
        }
        if first.kind != DeclarationKind::Type {
            return Vec::new();
        }
        // It may have more constructors than the one in its header.
        let (id, (fit, substitution, given_to)) = taken.unwrap_or((
            declarations[0],
            (Fit::Maybe, Substitution::new(), Vec::new()),
        ));
        vec![Candidate {
            id,
            substitution,
            constructs: true,
            fit,
            given_to,
        }]
    }

    fn called_by_name(&self, name: &str, scope: u32, shape: &Shape) -> Chosen {
        let file = shape.file;
        let take = |id| self.takes(id, shape);
        let mut unknown = false;
        // Extensions for something that may be what one of the receivers is.
        let mut possible: Option<(Vec<Candidate>, Held)> = None;
        for (receiver, _) in self.receivers(file, scope) {
            let mut found = Vec::new();
            match &receiver {
                Held::Value(Type::Unknown) => unknown = true,
                _ => found = self.called_on(&receiver, name, file, scope, &take),
            }
            let is_possible =
                |c: &Candidate| c.fit != Fit::Yes && self.declaration(c.id).receiver.is_some();
            if found.iter().any(is_possible) {
                if found.iter().all(is_possible) && possible.is_none() {
                    possible = Some((found.clone(), receiver.clone()));
                }
                found.retain(|c| !is_possible(c));
            }
            if !found.is_empty() {
                let receiver = match receiver {
                    Held::Value(on) => Some(on),
                    Held::Static(_) => None,
                };
                return Chosen {
                    candidates: found,
                    confidence: Some(Confidence::Exact),
                    receiver,
                    ..Chosen::default()
                };
            }
            let (held, value) = self.member_value(&receiver, name, file);
            if value.is_some() {
                match held {
                    // What a value is called with has no names, and none can be left out.
                    Held::Value(Type::Function {
                        receiver,
                        parameters,
                        result,
                    }) if shape.arguments.iter().all(|a| a.name.is_none())
                        && (shape.arguments.len() == parameters.len()
                            || receiver.is_some()
                                && shape.arguments.len() == parameters.len() + 1) =>
                    {
                        return Chosen {
                            result: Some(*result),
                            ..Chosen::default()
                        }
                    }
                    Held::Value(on @ Type::Class(..)) => {
                        let candidates = self.invoked(&on, shape);
                        if !candidates.is_empty() {
                            return Chosen {
                                candidates,
                                confidence: Some(Confidence::Exact),
                                receiver: Some(on),
                                ..Chosen::default()
                            };
                        }
                    }
                    _ => {}
                }
            }
        }
        let of_file = self.files[file as usize];
        let imports = of_file.imports.iter();
        let mut levels: Vec<Vec<String>> = vec![imports
            .clone()
            .filter(|i| i.name == name)
            .map(|i| i.path.clone())
            .collect()];
        levels.push(vec![joined(&of_file.package, name)]);
        levels.push(
            imports
                .filter(|i| i.name == "*")
                .map(|i| joined(&i.path, name))
                .collect(),
        );
        for paths in levels {
            let mut found = Vec::new();
            for path in paths {
                let (package, name) = path.rsplit_once('.').unwrap_or(("", &path));
                let functions = self.top_level.get(&(package, name)).into_iter().flatten();
                for &id in functions {
                    if self.declaration(id).kind != DeclarationKind::Function
                        || !self.can_see(id, file)
                    {
                        continue;
                    }
                    if let Some((fit, substitution, given_to)) = take(id) {
                        found.push(Candidate {
                            id,
                            substitution,
                            constructs: false,
                            fit,
                            given_to,
                        });
                    }
                }
                let class = self.class_names.get(&path).copied().or_else(|| {
                    let alias = self.aliases.get(&path)?;
                    match self.expanded(*alias, Vec::new()) {
                        Type::Class(class, _) => Some(class),
                        _ => None,
                    }
                });
                if let Some(class) = class {
                    let is_abstract = {
                        let id = self.classes[class as usize].declarations[0];
                        self.declaration(id).is_abstract
                    };
                    if found.is_empty() || !is_abstract {
                        found.extend(self.constructed(class, &take));
                    }
                }
                if let Some(&class) = self.class_names.get(package) {
                    let on = self.named_class(class);
                    found.extend(self.called_on(&on, name, file, scope, &take));
                }
            }
            if !found.is_empty() {
                return Chosen {
                    candidates: found,
                    confidence: Some(Confidence::Exact),
                    ..Chosen::default()
                };
            }
        }
        if let Some((candidates, on)) = possible {
            let receiver = match &on {
                Held::Value(on) => Some(on.clone()),
                Held::Static(_) => None,
            };
            return self.on_receiver(candidates, name, receiver, &on, shape);
        }
        if unknown && !library::declares(name) {
            let candidates = self.guessed(name, shape);
            return Chosen {
                confidence: (!candidates.is_empty()).then_some(Confidence::Heuristic),
                candidates,
                is_guess: true,
                ..Chosen::default()
            };
        }
        Chosen {
            library: Some((name.to_string(), None)),
            ..Chosen::default()
        }
    }

    /// Whether `id` can be called like this, which parameter each argument is for, and what
    /// its type parameters then are.
    fn takes(&self, id: DeclarationId, shape: &Shape) -> Option<(Fit, Substitution, Vec<usize>)> {
        let declaration = self.declaration(id);
        let parameters = &declaration.parameters;
        let mut given_to = Vec::new();
        let mut is_given = vec![false; parameters.len()];
        let mut next = 0;
        for argument in shape.arguments {
            let at = if let Some(name) = &argument.name {
                parameters.iter().position(|p| p.name == *name)?
            } else if argument.is_trailing {
                parameters.len().checked_sub(1)?
            } else {
                next
            };
            let parameter = parameters.get(at)?;
            if is_given[at] && !parameter.is_variadic {
                return None;
            }
            is_given[at] = true;
            if !parameter.is_variadic {
                next = at + 1;
            }
            given_to.push(at);
        }
        let missing = parameters
            .iter()
            .zip(&is_given)
            .any(|(p, given)| !given && !p.is_optional && !p.is_variadic);
        if missing {
            return None;
        }
        let mut substitution = Substitution::new();
        if !shape.types.is_empty() {
            if shape.types.len() != declaration.type_parameters.len() {
                return None;
            }
            for (index, name) in shape.types.iter().enumerate() {
                let given = self.type_in(name, shape.file, shape.scope);
                substitution.insert((id, index as u32), given);
            }
        }
        let mut fit = Fit::Yes;
        for (argument, at) in shape.arguments.iter().zip(&given_to) {
            let wanted = self.type_named(&parameters[*at].type_name, id.0, Some(id.1));
            if argument.is_spread {
                continue;
            }
            let one = match self.expression(shape.file, argument.value) {
                Expression::Lambda { parameters, .. } => match &wanted {
                    Type::Function {
                        parameters: wanted, ..
                    } => match parameters {
                        Some(count) if *count as usize != wanted.len() => Fit::No,
                        None if wanted.len() > 1 => Fit::No,
                        _ => Fit::Yes,
                    },
                    Type::Outside(name, _) if library::is_final(name) => Fit::No,
                    Type::Class(..) if argument.is_trailing => Fit::Maybe,
                    _ => Fit::Maybe,
                },
                _ => {
                    let given = self.type_of(shape.file, argument.value);
                    self.fits(&given, &wanted, &mut substitution)
                }
            };
            if one == Fit::No {
                return None;
            }
            fit = fit.min(one);
        }
        Some((fit, substitution, given_to))
    }

    /// The type of what a call gives back.
    fn result_of(&self, file: u32, id: ExpressionId) -> Type {
        let chosen = self.call(file, id);
        if let Some(result) = &chosen.result {
            return result.clone();
        }
        let Expression::Call {
            arguments,
            types,
            scope,
            ..
        } = self.expression(file, id)
        else {
            return Type::Unknown;
        };
        let lambda_result = |argument: &Argument| match self.expression(file, argument.value) {
            Expression::Lambda {
                result: Some(result),
                ..
            } => Some(self.type_of(file, *result)),
            _ => None,
        };
        if let [candidate, rest @ ..] = &chosen.candidates[..] {
            if chosen.is_guess {
                return Type::Unknown;
            }
            let of = |candidate: &Candidate| {
                if candidate.constructs {
                    let Some(&class) = self.class_of.get(&candidate.id) else {
                        return Type::Unknown;
                    };
                    return substituted(&self.own_type(class), &candidate.substitution);
                }
                let declaration = self.declaration(candidate.id);
                let mut substitution = candidate.substitution.clone();
                for (argument, at) in arguments.iter().zip(&candidate.given_to) {
                    let Some(given) = lambda_result(argument) else {
                        continue;
                    };
                    let name = &declaration.parameters[*at].type_name;
                    let wanted = self.type_named(name, candidate.id.0, Some(candidate.id.1));
                    if let Type::Function { result, .. } = wanted {
                        self.fits(&given, &result, &mut substitution);
                    }
                }
                substituted(&self.returned(candidate.id), &substitution)
            };
            let result = of(candidate);
            return match rest.iter().all(|other| of(other) == result) {
                true => result,
                false => Type::Unknown,
            };
        }
        let Some((name, receiver)) = &chosen.library else {
            return Type::Unknown;
        };
        let receiver = receiver.as_ref().map(|r| self.as_library_type(r));
        let mut given: Vec<Type> = arguments
            .iter()
            .map(|a| match self.expression(file, a.value) {
                Expression::Lambda { .. } => Type::Unknown,
                _ => self.type_of(file, a.value),
            })
            .collect();
        if library::collects(name) && given.len() > 1 {
            given = vec![self.common(&given)];
        }
        let lambda = arguments.iter().rev().find_map(lambda_result);
        let types: Vec<Type> = types
            .iter()
            .map(|name| self.type_in(name, file, *scope))
            .collect();
        library::result(name, receiver.as_ref(), &types, &given, lambda.as_ref())
    }
}

fn plain(id: DeclarationId) -> Candidate {
    Candidate {
        id,
        substitution: Substitution::new(),
        constructs: false,
        fit: Fit::Yes,
        given_to: Vec::new(),
    }
}

fn substituted(of: &Type, substitution: &Substitution) -> Type {
    if substitution.is_empty() {
        return of.clone();
    }
    let all = |types: &[Type]| types.iter().map(|t| substituted(t, substitution)).collect();
    match of {
        Type::Parameter(id, index) => substitution
            .get(&(*id, *index))
            .cloned()
            .unwrap_or_else(|| of.clone()),
        Type::Class(class, arguments) => Type::Class(*class, all(arguments)),
        Type::Outside(name, arguments) => Type::Outside(name.clone(), all(arguments)),
        Type::Function {
            receiver,
            parameters,
            result,
        } => Type::Function {
            receiver: receiver
                .as_ref()
                .map(|r| Box::new(substituted(r, substitution))),
            parameters: all(parameters),
            result: Box::new(substituted(result, substitution)),
        },
        Type::Unknown => Type::Unknown,
    }
}

fn joined(around: &str, name: &str) -> String {
    match around.is_empty() {
        true => name.to_string(),
        false => format!("{around}.{name}"),
    }
}

/// The part of the project a file is in: what is in front of its `src` folder.
fn module_of(file: &str) -> &str {
    file.split_once("/src/").map_or("", |(module, _)| module)
}
