//! Follows what a method is called on to its type: `cart.rows[0].scan()`
//! is the `scan` of whatever the `rows` of a `Cart` hold.
//!
//! The adapter sees one file at a time. It writes down what stands in front of the method as
//! a `Value`, with the variables of the function already replaced by what they are set to,
//! and what every declaration gives as a `Fact`. This puts the two together.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use crate::graph::ParameterShape;
use crate::visible::{fit, Given};

pub(crate) mod library;
mod suits;

pub(crate) use library::Library;
pub use suits::{Argument, Handed, CONVERSION};
pub(crate) use suits::{Known, Suit};

/// How many steps one expression is followed for before giving up on it.
const MAX_STEPS: usize = 2000;

/// How deep declarations are followed into each other: a property set to what a function
/// gives, which is what another one holds.
const MAX_DEPTH: usize = 40;

/// How many types something can be of before nothing is known about it.
const MAX_CHOICES: usize = 4;

/// The name in `Value::In` that stands for the whole module.
pub const WHOLE: &str = "*";

/// A type as it is written.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Written {
    /// One that says nothing here, like a type parameter of the function around.
    Unknown,
    /// A type parameter that takes whatever is given.
    Any,
    /// `shop::Box<Cart>`. Swift's `[Row]` is an `Array<Row>`. An optional is what it wraps,
    /// and a reference what it refers to.
    Named(String, Vec<Written>),
    /// The type a module has under a name, for a language with imports (see `followed`): the
    /// module, the name and what the type is made with. `a|b` is whichever of these modules has
    /// the name, where both are imported whole.
    In(String, String, Vec<Written>),
    /// `(row: Row, Int)`.
    Tuple(Vec<(String, Written)>),
    /// What a function takes and gives.
    Function(Vec<Written>, Box<Written>),
    /// A pointer or an array.
    Pointer(Box<Written>),
    /// `Priced & Labeled`.
    All(Vec<Written>),
    /// `Cart | Order`.
    OneOf(Vec<Written>),
    /// Whatever type a call asks for that is one of these.
    AnyOf(Box<Written>),
    /// Type parameter number so and so of the function itself, for a language whose calls can
    /// say what it stands for (see `Value::With`), or of another name for a type.
    Parameter(usize),
}

/// An expression, as far as its type can depend on it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Value {
    Unknown,
    /// Something of this type.
    Of(Written),
    /// The type itself.
    Type(Written),
    /// A name that isn't a variable of the function: a member of a type around, a function, a
    /// variable outside every type, or a type.
    Name(String),
    /// What a module has under a name: a type, a function or a variable. `WHOLE` is the module
    /// itself.
    In(String, String),
    /// `self`, `this`.
    Own,
    /// What `self` is as one of the type it extends: `super`.
    Base,
    Member(Box<Value>, String),
    Call(Box<Value>, Vec<Given>),
    /// `make<Cart>`: what is made or called with what its type parameters stand for.
    With(Box<Value>, Vec<Written>),
    /// Something made of these: `{ cart: makeCart() }`.
    Parts(Vec<(String, Value)>),
    /// `rows[0]`
    Index(Box<Value>, Vec<Given>),
    /// `*row`
    Target(Box<Value>),
    /// `row` in front of `->`.
    Pointed(Box<Value>),
    /// `&row`
    Pointer(Box<Value>),
    /// What a loop over it goes through.
    Element(Box<Value>),
    /// One of the things it is made of, or that a function is given.
    Part(Box<Value>, usize),
    /// This by the convention of a tool, and not because the language says so.
    Supposed(Box<Value>),
    /// What the case of an enum of this type carries.
    Payload(Box<Value>, String, usize),
    /// Some of them: `[row, other]`.
    List(Box<Value>),
    /// Something of the language's own library, by the name of its type, and what that is made
    /// of: Rust's `Some(row)`.
    Made(String, Vec<Value>),
    /// A call, with what the closure or the other things it is given lead to: in
    /// `rows.map(|row| row.cart())` a cart. It counts where the called function's own type
    /// says too little.
    Handing {
        call: Box<Value>,
        gives: Box<Value>,
    },
    /// The first of the two whose type is known.
    Either(Box<Value>, Box<Value>),
    /// One of these. Which one can't be told.
    OneOf(Vec<Value>),
    /// What a closure is given that a call hands on.
    Given {
        /// What is called.
        to: Box<Value>,
        given: Vec<Given>,
        /// Which of the arguments the closure is.
        argument: usize,
        /// Which of the closure's parameters is meant, and how many it names.
        parameter: usize,
        count: usize,
    },
    /// What a call wants as its argument number so and so.
    Wanted {
        to: Box<Value>,
        given: Vec<Given>,
        argument: usize,
    },
}

impl Value {
    /// Whether following it goes by something that is only supposed.
    pub(crate) fn is_supposed(&self) -> bool {
        match self {
            Value::Supposed(_) => true,
            Value::Member(of, _)
            | Value::Call(of, _)
            | Value::With(of, _)
            | Value::Index(of, _)
            | Value::Target(of)
            | Value::Pointed(of)
            | Value::Pointer(of)
            | Value::Element(of)
            | Value::Part(of, _)
            | Value::Payload(of, ..)
            | Value::List(of)
            | Value::Given { to: of, .. }
            | Value::Wanted { to: of, .. } => of.is_supposed(),
            Value::Either(one, other)
            | Value::Handing {
                call: one,
                gives: other,
            } => one.is_supposed() || other.is_supposed(),
            Value::OneOf(all) | Value::Made(_, all) => all.iter().any(Value::is_supposed),
            Value::Parts(parts) => parts.iter().any(|(_, part)| part.is_supposed()),
            Value::Unknown
            | Value::Of(_)
            | Value::Type(_)
            | Value::Name(_)
            | Value::In(..)
            | Value::Own
            | Value::Base => false,
        }
    }
}

/// What a declaration says about types. The reference carrying it has the declared name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fact {
    /// The module path of the file.
    pub module: String,
    /// The path of each type around the declaration, the nearest first. A type is around
    /// itself.
    pub types: Vec<String>,
    pub says: Says,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Says {
    /// A variable or property holds this.
    Holds(Value),
    /// A function takes and gives this.
    Gives(Vec<(ParameterShape, Written)>, Value),
    /// The name is another one for this type.
    Means(Written),
    /// The function, declared at this line, is that member of whatever this is: `{ total() {..} }`
    /// where a `Cart` has to be.
    Implements(Value, usize),
    /// A type with these type parameters, and what they have to be, extends these types.
    Extends(Vec<(String, Written)>, Vec<Written>),
}

/// The place of members that every type gets.
pub(crate) const EVERY: &str = "*";

/// A type that has been found.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Type {
    Unknown,
    Named {
        /// Its path without the file: `shop::Cart::Options`. Where it isn't declared in the
        /// project, its last name.
        path: String,
        is_declared: bool,
        arguments: Vec<Type>,
    },
    /// The type itself and not something of it.
    Itself(Box<Type>),
    Tuple(Vec<(String, Type)>),
    Function(Vec<Type>, Box<Type>),
    Pointer(Box<Type>),
    All(Vec<Type>),
    /// One of these. Which one can't be told.
    OneOf(Vec<Type>),
    /// A type parameter of a function that a call can say more about.
    Parameter(usize),
}

impl Type {
    /// What all of these are, or one of them is, leaving out those that aren't known.
    fn one_of(types: impl IntoIterator<Item = Type>) -> Self {
        let mut found: Vec<Type> = Vec::new();
        for one in types {
            let several = match one {
                Type::Unknown => continue,
                Type::OneOf(several) => several,
                one => vec![one],
            };
            for one in several {
                if !found.contains(&one) {
                    found.push(one);
                }
            }
        }
        match found.len() {
            0 => Type::Unknown,
            1 => found.remove(0),
            count if count <= MAX_CHOICES => Type::OneOf(found),
            _ => Type::one_named(&found),
        }
    }

    /// The type that all of these are, whatever each is made with.
    fn one_named(types: &[Type]) -> Self {
        let Some(Type::Named {
            path, is_declared, ..
        }) = types.first()
        else {
            return Type::Unknown;
        };
        let is_it = |of: &Type| matches!(of, Type::Named { path: other, .. } if other == path);
        match types.iter().all(is_it) {
            true => Type::Named {
                path: path.clone(),
                is_declared: *is_declared,
                arguments: Vec::new(),
            },
            false => Type::Unknown,
        }
    }

    /// One of these, where one that isn't known still means that it can be anything.
    fn choice(types: Vec<Type>) -> Self {
        let is_known = !types.contains(&Type::Unknown);
        match Type::one_of(types) {
            Type::Unknown => Type::Unknown,
            known if is_known => known,
            known => Type::All(vec![known, Type::Unknown]),
        }
    }

    /// What `next` makes of this, or of each it can be.
    fn then(&self, next: &dyn Fn(&Type) -> Type) -> Type {
        match self {
            Type::OneOf(types) => Type::one_of(types.iter().map(next)),
            Type::All(all) => all
                .iter()
                .fold(Type::Unknown, |found, of| found.or(|| of.then(&next))),
            one => next(one),
        }
    }

    /// What has the members that every type gets.
    pub(crate) fn every() -> Self {
        Type::Named {
            path: EVERY.to_string(),
            is_declared: true,
            arguments: Vec::new(),
        }
    }

    fn outside(name: &str, arguments: Vec<Type>) -> Self {
        Type::Named {
            path: name.to_string(),
            is_declared: false,
            arguments,
        }
    }

    fn is_outside(&self) -> bool {
        matches!(
            self,
            Type::Named {
                is_declared: false,
                ..
            }
        )
    }

    fn argument(&self, at: usize) -> Type {
        match self {
            Type::Named { arguments, .. } => arguments.get(at).cloned().unwrap_or(Type::Unknown),
            _ => Type::Unknown,
        }
    }

    /// This with what a call says the type parameters of the function stand for.
    fn with(self, stated: &[Type]) -> Type {
        let each = |types: Vec<Type>| types.into_iter().map(|t| t.with(stated)).collect();
        match self {
            Type::Parameter(at) => stated.get(at).cloned().unwrap_or(Type::Unknown),
            Type::Named {
                path,
                is_declared,
                arguments,
            } => Type::Named {
                path,
                is_declared,
                arguments: each(arguments),
            },
            Type::Itself(of) => itself(of.with(stated)),
            Type::Pointer(of) => Type::Pointer(Box::new(of.with(stated))),
            Type::Tuple(parts) => {
                let parts = parts.into_iter();
                Type::Tuple(parts.map(|(label, t)| (label, t.with(stated))).collect())
            }
            Type::Function(takes, gives) => {
                Type::Function(each(takes), Box::new(gives.with(stated)))
            }
            Type::All(all) => Type::All(each(all)),
            Type::OneOf(all) => Type::choice(each(all)),
            Type::Unknown => Type::Unknown,
        }
    }

    fn or(self, other: impl FnOnce() -> Type) -> Type {
        match self {
            Type::Unknown => other(),
            known => known,
        }
    }

    /// What it is without the pointers to it.
    fn target(self) -> Type {
        match self {
            Type::Pointer(inner) => inner.target(),
            other => other,
        }
    }
}

/// Where a type or a value is written.
#[derive(Clone, Copy)]
struct Scope<'s> {
    module: &'s str,
    types: &'s [String],
    /// What a member is used on, which `self` then is.
    own: Option<&'s Type>,
    /// The type having the member, which says what its type parameters stand for.
    holder: Option<&'s Type>,
}

/// A type a file declares.
struct Declared<'g> {
    path: String,
    module: &'g str,
    /// Whether this only adds to it.
    is_partial: bool,
}

/// What one language's declarations say.
#[derive(Default)]
pub(crate) struct Receivers<'g> {
    facts: HashMap<&'g str, Vec<&'g Fact>>,
    types: HashMap<&'g str, Vec<Declared<'g>>>,
    steps: Cell<usize>,
    /// For a language with imports.
    imported: Option<Imported<'g>>,
    /// What was found out about the types each type extends.
    extended: RefCell<HashMap<Type, Rc<Vec<Type>>>>,
}

/// What a language with imports needs besides: there a type's path is its whole one, with
/// `::` in front, which no other path can end with.
#[derive(Clone, Copy)]
struct Imported<'g> {
    modules: &'g dyn Modules,
    library: &'g dyn Library,
}

/// Where the names of modules lead.
pub(crate) trait Modules {
    /// The path, with `::` in front, of what `module` has under `name` for the code of the
    /// module `from`. `None` if it isn't the project's.
    fn locate(&self, from: &str, module: &str, name: &str) -> Option<String>;

    /// Whether `module`, or one it is inside, is the project's.
    fn is_own(&self, from: &str, module: &str) -> bool;

    /// Whether `module` is known to be from outside the project, to the code of `from`.
    fn is_outside(&self, from: &str, module: &str) -> bool;

    /// The module that `name` of `module` stands for, if it is a whole one.
    fn namespace(&self, from: &str, module: &str, name: &str) -> Option<String>;
}

impl<'g> Receivers<'g> {
    pub(crate) fn with_imports(modules: &'g dyn Modules, library: &'g dyn Library) -> Self {
        Self {
            imported: Some(Imported { modules, library }),
            ..Self::default()
        }
    }

    /// The type written like this in what `fact` says.
    pub(crate) fn written_in(&self, written: &Written, fact: &Fact) -> Type {
        self.start();
        let scope = Scope {
            module: &fact.module,
            types: fact.types.get(1..).unwrap_or_default(),
            own: None,
            holder: None,
        };
        self.written(written, scope, 0)
    }

    /// The module that `value` stands for, if it is a whole one.
    pub(crate) fn namespace(&self, value: &Value, from: &str) -> Option<String> {
        let imported = self.imported?;
        let (module, name) = match value {
            Value::In(module, name) if name == WHOLE => return Some(module.clone()),
            Value::In(module, name) => (module.clone(), name),
            Value::Member(of, name) => (self.namespace(of, from)?, name),
            _ => return None,
        };
        imported.modules.namespace(from, &module, name)
    }

    /// The type, function or variable `name` of `module`.
    fn located(
        &self,
        module: &str,
        name: &str,
        given: Option<&[Given]>,
        scope: Scope,
        depth: usize,
    ) -> Type {
        // A type and a value can share a name, and here a value is meant.
        let found = match self.locate(module, name, scope) {
            Some(path) => self.of_facts(self.free_at(&path), given, depth),
            None => Type::Unknown,
        };
        found.or(|| {
            let found = self.located_type(module, name, scope, depth);
            match given {
                Some(_) if found.is_outside() => Type::Unknown,
                Some(_) => found,
                None => itself(found),
            }
        })
    }

    fn locate(&self, module: &str, name: &str, scope: Scope) -> Option<String> {
        let modules = self.imported?.modules;
        modules.locate(scope.module, module, name)
    }

    /// The type `name` of `module`.
    fn located_type(&self, module: &str, name: &str, scope: Scope, depth: usize) -> Type {
        let Some(path) = self.locate(module, name, scope) else {
            let is_known = |imported: Imported| {
                let modules = imported.modules;
                (!imported.library.passes_on() && modules.is_own(scope.module, module))
                    || modules.namespace(scope.module, module, name).is_some()
            };
            return match self.imported.is_some_and(is_known) {
                true => Type::Unknown,
                false => Type::outside(name, Vec::new()),
            };
        };
        if self.is_type(&path) {
            return Type::Named {
                path,
                is_declared: true,
                arguments: Vec::new(),
            };
        }
        let mut meanings = self.facts_at(&path).filter_map(|fact| match &fact.says {
            Says::Means(written) => Some((fact, written)),
            _ => None,
        });
        match meanings.next() {
            Some((fact, written)) => self.written(written, scope_of(fact), depth + 1),
            // A variable can be another name for a type.
            None => something(self.of_facts(self.free_at(&path), None, depth)),
        }
    }

    /// What is said about what a module has at `path`, which isn't inside a type.
    fn facts_at<'s>(&'s self, path: &'s str) -> impl Iterator<Item = &'g Fact> + 's {
        let path = path.trim_start_matches("::");
        let (module, name) = path.rsplit_once("::").unwrap_or(("", path));
        let all = self.facts.get(name).into_iter().flatten().copied();
        all.filter(move |f| f.types.is_empty() && f.module == module)
    }

    /// The functions and variables among those.
    fn free_at(&self, path: &str) -> Vec<(&'g Fact, Scope<'g>)> {
        let own = self.facts_at(path);
        own.filter(|f| matches!(f.says, Says::Holds(_) | Says::Gives(..)))
            .map(|f| (f, scope_of(f)))
            .collect()
    }

    pub(crate) fn add_fact(&mut self, name: &'g str, fact: &'g Fact) {
        self.facts.entry(name).or_default().push(fact);
    }

    /// `path` is that of the type without its file, and `is_partial` whether this only adds to
    /// it.
    pub(crate) fn add_type(
        &mut self,
        path: String,
        name: &'g str,
        module: &'g str,
        is_partial: bool,
    ) {
        self.types.entry(name).or_default().push(Declared {
            path,
            module,
            is_partial,
        });
    }

    /// The type of `value`, written in a file with this module path, inside `types`.
    pub(crate) fn follow(&self, value: &Value, module: &str, types: &[String]) -> Type {
        self.start();
        let scope = Scope {
            module,
            types,
            own: None,
            holder: None,
        };
        self.value(value, scope, 0)
    }

    /// Whether some declaration gives the type at `path`, or one it extends, a member of this
    /// name.
    pub(crate) fn has_member(&self, path: &str, name: &str) -> bool {
        self.start();
        let of = Type::Named {
            path: path.to_string(),
            is_declared: true,
            arguments: Vec::new(),
        };
        !self.members(&of, name).is_empty()
    }

    /// Whether the type at `path` extends one from outside the project, whose members aren't
    /// known.
    pub(crate) fn extends_outside(&self, path: &str) -> bool {
        self.start();
        let of = Type::Named {
            path: path.to_string(),
            is_declared: true,
            arguments: Vec::new(),
        };
        let extended = self.with_extended(&of);
        extended.iter().any(|t| {
            !matches!(
                t,
                Type::Named {
                    is_declared: true,
                    ..
                }
            )
        })
    }

    /// To be called before something new is followed, whose steps are its own.
    pub(crate) fn start(&self) {
        self.steps.set(0);
    }

    fn is_spent(&self, depth: usize) -> bool {
        self.steps.set(self.steps.get() + 1);
        depth > MAX_DEPTH || self.steps.get() > MAX_STEPS
    }

    fn value(&self, value: &Value, scope: Scope, depth: usize) -> Type {
        if self.is_spent(depth) {
            return Type::Unknown;
        }
        let depth = depth + 1;
        match value {
            Value::Unknown => Type::Unknown,
            Value::Of(written) => self.written(written, scope, depth),
            Value::Type(written) => itself(self.written(written, scope, depth)),
            Value::With(of, stated) => {
                let stated = self.each_written(stated, scope, depth);
                self.value(of, scope, depth).with(&stated)
            }
            Value::Parts(parts) => {
                let parts = parts.iter();
                let typed =
                    parts.map(|(label, part)| (label.clone(), self.value(part, scope, depth)));
                Type::Tuple(typed.collect())
            }
            Value::Own => self.own(scope),
            Value::Base => {
                let own = self.own(scope);
                let extended = self.with_extended(&own);
                let mut extended = extended.iter().skip(1).cloned();
                match self.imported {
                    // The next of them that has the member, whichever that is.
                    Some(_) => Type::All(extended.collect()),
                    None => extended.next().unwrap_or(Type::Unknown),
                }
            }
            Value::Name(name) => self.name(name, None, scope, depth),
            Value::In(module, name) => self.located(module, name, None, scope, depth),
            Value::Member(of, name) => match self.namespace(of, scope.module) {
                Some(module) => self.located(&module, name, None, scope, depth),
                None => {
                    let of = self.value(of, scope, depth);
                    self.member(&of, name, None, depth)
                }
            },
            Value::Call(callee, given) => self.call(callee, given, scope, depth),
            Value::Index(of, given) => {
                let of = self.value(of, scope, depth);
                self.index(&of, given, depth)
            }
            Value::Target(of) => {
                let of = self.value(of, scope, depth);
                self.target(of, "operator*", depth)
            }
            Value::Pointed(of) => {
                let mut of = self.value(of, scope, depth);
                // An `->` goes on until it finds a pointer.
                for _ in 0..4 {
                    let next = self.target(of.clone(), "operator->", depth);
                    let is_pointer = matches!(of, Type::Pointer(_));
                    if next == of {
                        break;
                    }
                    of = next;
                    if is_pointer {
                        break;
                    }
                }
                of
            }
            Value::Pointer(of) => match self.value(of, scope, depth) {
                Type::Unknown => Type::Unknown,
                of => Type::Pointer(Box::new(of)),
            },
            Value::Element(of) => {
                let of = self.value(of, scope, depth);
                self.element(&of, depth)
            }
            Value::Part(of, at) => {
                let of = self.value(of, scope, depth);
                match self.imported {
                    Some(_) if !matches!(of, Type::Tuple(_)) => {
                        let ways = self.ways_to_call(&of, depth).into_iter();
                        let takes = ways.map(|(takes, _)| takes.get(*at).cloned());
                        Type::one_of(takes.flatten()).or(|| part(&of, *at))
                    }
                    _ => part(&of, *at),
                }
            }
            Value::Supposed(of) => self.value(of, scope, depth),
            Value::Payload(of, case, at) => {
                let of = self.value(of, scope, depth).target();
                let cases = self.members(&of, case);
                let types = cases.iter().filter_map(|(fact, holder)| {
                    let Says::Gives(takes, _) = &fact.says else {
                        return None;
                    };
                    let scope = Scope {
                        module: &fact.module,
                        types: &fact.types,
                        own: Some(&of),
                        holder: Some(holder),
                    };
                    let (_, written) = takes.get(*at)?;
                    Some(self.written(written, scope, depth))
                });
                Type::one_of(types)
            }
            Value::List(first) => {
                let first = self.value(first, scope, depth);
                Type::outside("Array", vec![first])
            }
            Value::Made(name, of) => {
                let of = of.iter().map(|of| self.value(of, scope, depth));
                Type::outside(name, of.collect())
            }
            Value::Handing { call, gives } => self.value(call, scope, depth).or(|| {
                let (Some(imported), Value::Call(callee, _)) = (self.imported, &**call) else {
                    return Type::Unknown;
                };
                let given = |of: &Type, name: &str| {
                    let gives = self.value(gives, scope, depth);
                    let found = self.ask_library(of, name, depth, &|of| {
                        imported.library.given(of, name, &gives)
                    });
                    // A type here that extends one from outside can have members nobody sees.
                    match of {
                        Type::Named {
                            is_declared: true, ..
                        } if is_nameless(&found) => Type::Unknown,
                        _ => found,
                    }
                };
                match &**callee {
                    Value::Member(of, name) => {
                        let of = self.value(of, scope, depth);
                        match self.is_unclear(&of, name) {
                            true => Type::Unknown,
                            false => given(&of, name),
                        }
                    }
                    Value::In(module, name)
                        if imported.modules.is_outside(scope.module, module) =>
                    {
                        given(&Type::outside("", Vec::new()), name)
                    }
                    _ => Type::Unknown,
                }
            }),
            Value::Either(first, second) => self
                .value(first, scope, depth)
                .or(|| self.value(second, scope, depth)),
            Value::OneOf(all) => {
                Type::choice(all.iter().map(|v| self.value(v, scope, depth)).collect())
            }
            Value::Given {
                to,
                given,
                argument,
                parameter,
                count,
            } => {
                let wanted = self.wanted(to, given, *argument, scope, depth);
                let ways = wanted.iter().flat_map(|w| self.ways_to_call(w, depth));
                let mut ways: Vec<Vec<Type>> = ways.map(|(takes, _)| takes).collect();
                // Of several functions it can only be for one that hands on as many things.
                if ways.len() > 1 {
                    let is_imported = self.imported.is_some();
                    ways.retain(|takes| {
                        takes.len() == *count || is_imported && takes.len() > *count
                    });
                }
                if !ways.is_empty() {
                    return Type::one_of(ways.iter().map(|takes| match &takes[..] {
                        // A closure can name the parts of the one tuple it is given.
                        [one @ Type::Tuple(_)] if *count > 1 => part(one, *parameter),
                        _ => takes.get(*parameter).cloned().unwrap_or(Type::Unknown),
                    }));
                }
                let Value::Member(of, name) = &**to else {
                    return Type::Unknown;
                };
                let of = self.value(of, scope, depth);
                self.handed_on(&of, name, *parameter, *count, depth)
            }
            Value::Wanted {
                to,
                given,
                argument,
            } => Type::one_of(self.wanted(to, given, *argument, scope, depth)),
        }
    }

    /// What `of` takes and gives, for each way to call it.
    fn ways_to_call(&self, of: &Type, depth: usize) -> Vec<(Vec<Type>, Type)> {
        match of {
            Type::Function(takes, gives) => vec![(takes.clone(), (**gives).clone())],
            _ if self.imported.is_none() || self.is_spent(depth) => match of {
                Type::OneOf(all) => {
                    let each = all.iter().filter(|of| matches!(of, Type::Function(..)));
                    each.flat_map(|of| self.ways_to_call(of, depth)).collect()
                }
                _ => Vec::new(),
            },
            Type::OneOf(all) | Type::All(all) => {
                let each = all.iter();
                each.flat_map(|of| self.ways_to_call(of, depth)).collect()
            }
            Type::Named { .. } => {
                let members = self.members(of, "operator()");
                let ways = members.iter().filter_map(|(fact, holder)| {
                    let scope = Scope {
                        own: Some(of),
                        holder: Some(holder),
                        ..scope_of(fact)
                    };
                    self.as_function(fact, scope, depth)
                });
                ways.collect()
            }
            _ => Vec::new(),
        }
    }

    /// What the function that `fact` tells of takes and gives.
    fn as_function(&self, fact: &Fact, scope: Scope, depth: usize) -> Option<(Vec<Type>, Type)> {
        let Says::Gives(takes, gives) = &fact.says else {
            return None;
        };
        let takes = takes.iter().map(|(_, w)| self.written(w, scope, depth + 1));
        Some((takes.collect(), self.value(gives, scope, depth + 1)))
    }

    fn each_written(&self, all: &[Written], scope: Scope, depth: usize) -> Vec<Type> {
        all.iter().map(|w| self.written(w, scope, depth)).collect()
    }

    fn own(&self, scope: Scope) -> Type {
        if let Some(own) = scope.own {
            return own.clone();
        }
        let Some(nearest) = scope.types.first() else {
            return Type::Unknown;
        };
        self.declared_at(nearest, scope.module)
            .unwrap_or_else(|| Type::outside(nearest, Vec::new()))
    }

    /// The type declared at `path`, preferably in the file itself.
    fn declared_at(&self, path: &str, module: &str) -> Option<Type> {
        let all = self.types.get(last_segment(path))?;
        let found: Vec<&Declared> = all.iter().filter(|t| is_at(&t.path, path)).collect();
        self.one_of(found, path, module)
    }

    /// The one that is meant when types share a name. When that can't be told, their common
    /// path stands for all of them.
    fn one_of(&self, found: Vec<&Declared>, path: &str, module: &str) -> Option<Type> {
        let is_declared = found.iter().any(|t| !t.is_partial);
        let near: Vec<&Declared> = found
            .iter()
            .copied()
            .filter(|t| t.module == module)
            .collect();
        let found = if near.is_empty() { found } else { near };
        let first = found.first()?;
        let is_one = found.iter().all(|t| t.path == first.path);
        Some(Type::Named {
            path: if is_one { &first.path } else { path }.to_string(),
            is_declared,
            arguments: Vec::new(),
        })
    }

    fn written(&self, written: &Written, scope: Scope, depth: usize) -> Type {
        if self.is_spent(depth) {
            return Type::Unknown;
        }
        let depth = depth + 1;
        let each = |all: &[Written]| self.each_written(all, scope, depth);
        match written {
            Written::Unknown | Written::Any => Type::Unknown,
            Written::Named(name, arguments) => {
                let arguments = each(arguments);
                match self.type_named(name, scope, depth) {
                    Some(Type::Named {
                        path,
                        is_declared,
                        arguments: own,
                    }) => Type::Named {
                        path,
                        is_declared,
                        arguments: if own.is_empty() { arguments } else { own },
                    },
                    Some(other) => other,
                    None => Type::outside(name.strip_prefix("std::").unwrap_or(name), arguments),
                }
            }
            Written::In(module, name, arguments) => {
                let arguments = each(arguments);
                let path = self.locate(module, name, scope);
                let is_other_name = path.is_some_and(|path| !self.is_type(&path));
                match self.located_type(module, name, scope, depth) {
                    Type::Named {
                        path,
                        is_declared,
                        arguments: own,
                    } if own.is_empty() && !is_other_name => Type::Named {
                        path,
                        is_declared,
                        arguments,
                    },
                    // What an alias makes of its own type parameters.
                    meant => meant.with(&arguments),
                }
            }
            Written::Tuple(parts) => Type::Tuple(
                parts
                    .iter()
                    .map(|(label, w)| (label.clone(), self.written(w, scope, depth)))
                    .collect(),
            ),
            Written::Function(takes, gives) => {
                Type::Function(each(takes), Box::new(self.written(gives, scope, depth)))
            }
            Written::Pointer(of) => match self.written(of, scope, depth) {
                Type::Unknown => Type::Unknown,
                of => Type::Pointer(Box::new(of)),
            },
            Written::All(all) => Type::All(each(all)),
            Written::OneOf(all) => Type::choice(each(all)),
            Written::Parameter(at) => Type::Parameter(*at),
            // The members of the library's own `Decodable` aren't all that a `Row` has.
            Written::AnyOf(of) => match self.written(of, scope, depth) {
                Type::Named {
                    is_declared: false, ..
                } => Type::Unknown,
                known => known,
            },
        }
    }

    /// The type `name` means in `scope`, or `None` when it isn't one of the project's.
    fn type_named(&self, name: &str, scope: Scope, depth: usize) -> Option<Type> {
        if self.is_spent(depth) {
            return None;
        }
        if name == "Self" {
            return Some(self.own(scope));
        }
        if name.starts_with("std::") {
            return None;
        }
        let (first, rest) = match name.split_once("::") {
            Some((first, rest)) => (first, Some(rest)),
            None => (name, None),
        };
        // What the type itself says it is, and not a trait it has the function from.
        if let ("Self", Some(rest), Some(_)) = (first, rest, self.imported) {
            let found = self.inner_path(self.own(scope), rest, depth);
            return Some(found.unwrap_or(Type::Unknown));
        }
        if rest.is_none() {
            if let Some(found) = self.type_parameter(name, scope, depth) {
                return Some(found);
            }
        }
        // A type is in sight in the types around it, and in those extending them.
        for around in scope.types {
            let around = Type::Named {
                path: around.clone(),
                is_declared: true,
                arguments: Vec::new(),
            };
            if let Some(found) = self.inner_type(&around, first, depth) {
                return match rest {
                    Some(rest) => self.inner_path(found, rest, depth),
                    None => Some(found),
                };
            }
        }
        if let (Some(rest), Some(found)) = (rest, self.free_type(first, scope, depth)) {
            if let Some(found) = self.inner_path(found, rest, depth) {
                return Some(found);
            }
        }
        self.free_type(name, scope, depth)
    }

    /// What a type parameter of a type around stands for.
    fn type_parameter(&self, name: &str, scope: Scope, depth: usize) -> Option<Type> {
        let holder = scope.holder.and_then(|holder| match holder {
            Type::Named {
                path, arguments, ..
            } => Some((path.as_str(), arguments.as_slice())),
            _ => None,
        });
        let around = scope.types.iter().map(|path| (path.as_str(), &[][..]));
        for (path, arguments) in holder.into_iter().chain(around) {
            // An extension of the library's own type can name what that is made of.
            let at = match (path, name) {
                ("Array" | "ArraySlice" | "Set", "Element") | ("Dictionary", "Key") => Some(0),
                ("Optional", "Wrapped") => Some(0),
                ("Dictionary", "Value") => Some(1),
                (_, "Element" | "Wrapped") if !self.is_whole(path) => Some(usize::MAX),
                _ => None,
            };
            if let Some(at) = at {
                return Some(arguments.get(at).cloned().unwrap_or(Type::Unknown));
            }
            for fact in self.facts_of(path) {
                let Says::Extends(parameters, _) = &fact.says else {
                    continue;
                };
                let Some(at) = parameters.iter().position(|(own, _)| own == name) else {
                    continue;
                };
                let known = arguments.get(at).filter(|t| **t != Type::Unknown);
                return Some(known.cloned().unwrap_or_else(|| {
                    let scope = Scope {
                        module: &fact.module,
                        types: fact.types.get(1..).unwrap_or_default(),
                        own: None,
                        holder: None,
                    };
                    self.written(&parameters[at].1, scope, depth + 1)
                }));
            }
        }
        None
    }

    fn inner_path(&self, of: Type, path: &str, depth: usize) -> Option<Type> {
        path.split("::")
            .try_fold(of, |of, name| self.inner_type(&of, name, depth))
    }

    /// The type `name` declared inside `of`, or inside one it extends.
    fn inner_type(&self, of: &Type, name: &str, depth: usize) -> Option<Type> {
        if self.is_spent(depth) || !(self.types.contains_key(name) || self.facts.contains_key(name))
        {
            return None;
        }
        for of in self.with_extended(of).iter() {
            let Type::Named { path, .. } = &of else {
                continue;
            };
            let inner = format!("{path}::{name}");
            let found = self.declared_at(&inner, "");
            // What only adds to a type doesn't say that there is one here.
            let is_whole =
                |found: &Type| matches!(found, Type::Named { is_declared, .. } if *is_declared);
            if let Some(found) = found.filter(is_whole) {
                return Some(found);
            }
            for fact in self.facts.get(name).into_iter().flatten() {
                let Says::Means(written) = &fact.says else {
                    continue;
                };
                if self.is_of(fact, path) {
                    let scope = Scope {
                        module: &fact.module,
                        types: &fact.types,
                        own: None,
                        holder: Some(of),
                    };
                    return Some(self.written(written, scope, depth + 1));
                }
            }
        }
        None
    }

    /// A type that isn't found through the types around: `Cart`, `shop::Cart`.
    fn free_type(&self, name: &str, scope: Scope, depth: usize) -> Option<Type> {
        // There a name says which module it is from.
        if self.imported.is_some() {
            return None;
        }
        let short = last_segment(name);
        let all = self.types.get(short).into_iter().flatten();
        let found: Vec<&Declared> = all.filter(|t| is_at(&t.path, name)).collect();
        let is_inner = |t: &Declared| {
            let outer = t.path.rsplit_once("::").map(|(outer, _)| outer);
            outer.is_some_and(|outer| self.is_type(outer))
        };
        let free: Vec<&Declared> = found.iter().copied().filter(|t| !is_inner(t)).collect();
        if !free.is_empty() {
            return self.one_of(free, name, scope.module);
        }
        let meanings = self.facts.get(short).into_iter().flatten().filter_map(|f| {
            let Says::Means(written) = &f.says else {
                return None;
            };
            let is_free = f.types.first().is_none_or(|own| !self.is_type(own));
            is_free.then_some((f, written))
        });
        let mut meanings: Vec<(&&Fact, &Written)> = meanings.collect();
        if meanings.iter().any(|(fact, _)| fact.module == scope.module) {
            meanings.retain(|(fact, _)| fact.module == scope.module);
        }
        if !meanings.is_empty() {
            let types: Vec<Type> = meanings
                .into_iter()
                .map(|(fact, written)| {
                    let scope = Scope {
                        module: &fact.module,
                        types: &fact.types,
                        own: None,
                        holder: None,
                    };
                    self.written(written, scope, depth + 1)
                })
                .collect();
            return Some(match types.contains(&Type::Unknown) {
                true => Type::Unknown,
                false => Type::one_of(types),
            });
        }
        self.one_of(found, name, scope.module)
    }

    /// Whether the project declares the type at `path` and doesn't only add to it.
    fn is_whole(&self, path: &str) -> bool {
        let named = self.types.get(last_segment(path)).into_iter().flatten();
        named
            .filter(|t| self.is_same(&t.path, path))
            .any(|t| !t.is_partial)
    }

    /// Whether a fact is one of the type at `path`.
    fn is_of(&self, fact: &Fact, path: &str) -> bool {
        let own = fact.types.first();
        own.is_some_and(|own| self.is_same(own, path))
    }

    /// Whether both paths are those of one type. With imports they are whole, and `Request`
    /// is the one from outside the project and not `::shop::Request`.
    fn is_same(&self, one: &str, other: &str) -> bool {
        match self.imported {
            Some(_) => one == other,
            None => is_same(one, other),
        }
    }

    fn is_type(&self, path: &str) -> bool {
        let named = self.types.get(last_segment(path));
        named.is_some_and(|all| all.iter().any(|t| self.is_same(&t.path, path)))
    }

    /// What is said about the type at `path` and not about its members.
    fn facts_of(&self, path: &str) -> Vec<&'g Fact> {
        let named = self.facts.get(last_segment(path)).into_iter().flatten();
        let own = named.filter(|f| matches!(f.says, Says::Extends(..)) && self.is_of(f, path));
        own.copied().collect()
    }

    /// A type, and then every type it extends.
    pub(crate) fn with_extended(&self, of: &Type) -> Rc<Vec<Type>> {
        if let Some(known) = self.extended.borrow().get(of) {
            return known.clone();
        }
        let found = Rc::new(self.find_extended(of));
        // Giving up says nothing for the next one that asks.
        if self.steps.get() < MAX_STEPS {
            let mut known = self.extended.borrow_mut();
            known.insert(of.clone(), found.clone());
        }
        found
    }

    fn find_extended(&self, of: &Type) -> Vec<Type> {
        let mut found = vec![of.clone()];
        let mut seen = HashSet::new();
        let mut next = 0;
        while let Some(of) = found.get(next).cloned() {
            next += 1;
            if let Type::All(all) = &of {
                found.extend(all.iter().cloned());
                continue;
            }
            let Type::Named { path, .. } = &of else {
                continue;
            };
            if !seen.insert(path.clone()) || next > MAX_DEPTH {
                continue;
            }
            for fact in self.facts_of(path) {
                let Says::Extends(_, extended) = &fact.says else {
                    continue;
                };
                let scope = Scope {
                    module: &fact.module,
                    types: fact.types.get(1..).unwrap_or_default(),
                    own: None,
                    holder: Some(&of),
                };
                let own_name = last_segment(path);
                for written in extended {
                    // `struct Row : base::Row` isn't its own base.
                    let is_own = matches!(written, Written::Named(n, _) if n == own_name);
                    if !is_own {
                        found.push(self.written(written, scope, MAX_DEPTH / 2));
                    }
                }
            }
        }
        found
    }

    /// What is said about the members `name` of `of`, or of the nearest type it extends that
    /// has any, with that type.
    fn members(&self, of: &Type, name: &str) -> Vec<(&'g Fact, Type)> {
        let Some(all) = self.facts.get(name) else {
            return Vec::new();
        };
        let members: Vec<&Fact> = all
            .iter()
            .copied()
            .filter(|f| matches!(f.says, Says::Holds(_) | Says::Gives(..)))
            .collect();
        if members.is_empty() {
            return Vec::new();
        }
        for of in self.with_extended(of).iter() {
            let Type::Named { path, .. } = &of else {
                continue;
            };
            let found = members.iter().filter(|f| self.is_of(f, path));
            let found: Vec<_> = found.map(|f| (*f, of.clone())).collect();
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }

    /// What `name` is on something of the type `of`, or what calling it with `given` gives.
    fn member(&self, of: &Type, name: &str, given: Option<&[Given]>, depth: usize) -> Type {
        if self.is_spent(depth) {
            return Type::Unknown;
        }
        match of {
            Type::OneOf(_) => of.then(&|of| self.member(of, name, given, depth)),
            Type::Unknown | Type::Function(..) | Type::Parameter(_) => Type::Unknown,
            Type::Pointer(of) => self.member(of, name, given, depth),
            Type::All(all) => all.iter().fold(Type::Unknown, |found, of| {
                found.or(|| self.member(of, name, given, depth))
            }),
            Type::Tuple(parts) => {
                let at = parts.iter().position(|(label, _)| label == name);
                let at = at.or_else(|| match name {
                    "first" => Some(0),
                    "second" => Some(1),
                    _ => name.parse().ok(),
                });
                at.map_or(Type::Unknown, |at| part(of, at))
            }
            Type::Itself(inner) => {
                if name == "init" {
                    return (**inner).clone();
                }
                if name == "self" {
                    return of.clone();
                }
                let found = self.member_of(inner, name, given, depth);
                found.or(|| match self.inner_type(inner, name, depth) {
                    Some(found) if given.is_some() => found,
                    Some(found) => itself(found),
                    None if self.imported.is_some() => self.library(of, name, given, depth),
                    None => Type::Unknown,
                })
            }
            Type::Named { .. } if name == "self" => of.clone(),
            Type::Named { .. } => {
                let own = self.member_of(of, name, given, depth);
                if own != Type::Unknown {
                    return own;
                }
                let next = self.behind(of, name, depth);
                if let Some(next) = next.as_ref().filter(|next| self.declares(next, name)) {
                    return self.member(next, name, given, depth + 1);
                }
                if self.is_unclear(of, name) {
                    return Type::Unknown;
                }
                let every = Type::every();
                if self.imported.is_some() && is_nameless(of) && self.declares(&every, name) {
                    return self.member_of(&every, name, given, depth);
                }
                self.library(of, name, given, depth).or(|| {
                    next.map_or(Type::Unknown, |next| {
                        self.member(&next, name, given, depth + 1)
                    })
                })
            }
        }
    }

    /// Whether the project says what the member `name` of `of` is, or of one it can be.
    fn declares(&self, of: &Type, name: &str) -> bool {
        match of {
            Type::OneOf(all) => all.iter().any(|of| self.declares(of, name)),
            of => !self.members(of, name).is_empty(),
        }
    }

    /// Whether `of` is something from outside the project that isn't known any closer, and the
    /// project adds a member of this name to such types.
    pub(crate) fn is_unclear(&self, of: &Type, name: &str) -> bool {
        let is_added = |fact: &&Fact| {
            let own = fact.types.first();
            matches!(fact.says, Says::Gives(..)) && own.is_some_and(|own| !self.is_type(own))
        };
        self.imported.is_some()
            && is_nameless(of)
            && self
                .facts
                .get(name)
                .is_some_and(|all| all.iter().any(is_added))
    }

    /// What `of` stands for where it has no member `name` itself, as a Rust `Arc` does.
    pub(crate) fn behind(&self, of: &Type, name: &str, depth: usize) -> Option<Type> {
        if self.imported?.library.has_own(of, name) {
            return None;
        }
        let next = self.target(of.clone(), "operator*", depth);
        (next != *of).then_some(next)
    }

    /// What the library says about `of`, or about the types of the library that it extends.
    fn ask_library(
        &self,
        of: &Type,
        name: &str,
        depth: usize,
        says: &dyn Fn(&Type) -> Type,
    ) -> Type {
        if self.is_spent(depth) {
            return Type::Unknown;
        }
        if let Type::OneOf(_) = of {
            return of.then(&|of| self.ask_library(of, name, depth, says));
        }
        let found = self.outside(of, says);
        found.or(|| match self.behind(of, name, depth) {
            Some(next) => self.ask_library(&next, name, depth + 1, says),
            None => Type::Unknown,
        })
    }

    fn member_of(&self, of: &Type, name: &str, given: Option<&[Given]>, depth: usize) -> Type {
        let members = self.members(of, name);
        let found = members.iter().map(|(fact, holder)| {
            let scope = Scope {
                module: &fact.module,
                types: &fact.types,
                own: Some(of),
                holder: Some(holder),
            };
            (*fact, scope)
        });
        self.of_facts(found.collect(), given, depth)
    }

    /// What those that are meant hold, or give for `given`, if they agree.
    fn of_facts(
        &self,
        found: Vec<(&'g Fact, Scope)>,
        given: Option<&[Given]>,
        depth: usize,
    ) -> Type {
        let mut types = Vec::new();
        for (fact, scope) in &found {
            match (&fact.says, given) {
                (Says::Holds(value), None) => types.push(self.value(value, *scope, depth + 1)),
                (Says::Holds(value), Some(given)) if self.imported.is_some() => {
                    let held = self.value(value, *scope, depth + 1);
                    types.push(self.called(&held, given, depth));
                }
                (Says::Gives(..), None) if self.imported.is_some() => {
                    let function = self.as_function(fact, *scope, depth);
                    types.extend(
                        function.map(|(takes, gives)| Type::Function(takes, Box::new(gives))),
                    );
                }
                (Says::Holds(value), Some(_)) => {
                    if let Type::Function(_, gives) = self.value(value, *scope, depth + 1) {
                        types.push(*gives);
                    }
                }
                (Says::Gives(takes, value), Some(given)) if places(takes, given).is_some() => {
                    types.push(self.value(value, *scope, depth + 1));
                }
                _ => {}
            }
        }
        Type::one_of(types)
    }

    /// The free functions and variables called `name`, those of the file itself first.
    fn free(&self, name: &str, module: &str) -> Vec<(&'g Fact, Scope<'g>)> {
        let all = self.facts.get(last_segment(name)).into_iter().flatten();
        let free: Vec<&Fact> = all
            .copied()
            .filter(|f| matches!(f.says, Says::Holds(_) | Says::Gives(..)))
            .filter(|f| f.types.first().is_none_or(|own| !self.is_type(own)))
            .collect();
        let near = free.iter().any(|f| f.module == module);
        free.into_iter()
            .filter(|f| !near || f.module == module)
            .map(|f| {
                let scope = Scope {
                    module: &f.module,
                    types: &f.types,
                    own: None,
                    holder: None,
                };
                (f, scope)
            })
            .collect()
    }

    /// What a name with nothing in front of it, or only types and namespaces, stands for.
    fn name(&self, name: &str, given: Option<&[Given]>, scope: Scope, depth: usize) -> Type {
        if self.is_spent(depth) {
            return Type::Unknown;
        }
        if let Some((outer, last)) = name.rsplit_once("::") {
            if let Some(outer) = self.type_named(outer, scope, depth) {
                return self.member(&itself(outer), last, given, depth);
            }
        } else {
            for (at, around) in scope.types.iter().enumerate() {
                let own = match scope.own.filter(|_| at == 0) {
                    Some(own) => own.clone(),
                    None => Type::Named {
                        path: around.clone(),
                        is_declared: true,
                        arguments: Vec::new(),
                    },
                };
                if !self.members(&own, name).is_empty() {
                    return self.member(&own, name, given, depth);
                }
            }
        }
        // A function can have the name of a type.
        let free = self.of_facts(self.free(name, scope.module), given, depth);
        Type::one_of([
            free,
            match self.type_named(name, scope, depth) {
                Some(found) if given.is_some() => found,
                Some(found) => itself(found),
                None => Type::Unknown,
            },
        ])
    }

    fn call(&self, callee: &Value, given: &[Given], scope: Scope, depth: usize) -> Type {
        // What the function's type parameters stand for isn't said.
        self.called_by(callee, given, scope, depth).with(&[])
    }

    fn called_by(&self, callee: &Value, given: &[Given], scope: Scope, depth: usize) -> Type {
        match callee {
            Value::Name(name) => self.name(name, Some(given), scope, depth),
            Value::In(module, name) => self.located(module, name, Some(given), scope, depth),
            Value::Member(of, name) => match self.namespace(of, scope.module) {
                Some(module) => self.located(&module, name, Some(given), scope, depth),
                None => {
                    let of = self.value(of, scope, depth);
                    self.member(&of, name, Some(given), depth)
                }
            },
            Value::With(callee, stated) => {
                let stated = self.each_written(stated, scope, depth);
                match self.called_by(callee, given, scope, depth) {
                    // `new Box<Cart>()`
                    Type::Named {
                        path,
                        is_declared,
                        arguments,
                    } if arguments.is_empty() => Type::Named {
                        path,
                        is_declared,
                        arguments: stated,
                    },
                    made => made.with(&stated),
                }
            }
            Value::Either(first, second) => self
                .called_by(first, given, scope, depth)
                .or(|| self.called_by(second, given, scope, depth)),
            _ => {
                let of = self.value(callee, scope, depth);
                self.called(&of, given, depth)
            }
        }
    }

    /// What calling `of` gives.
    fn called(&self, of: &Type, given: &[Given], depth: usize) -> Type {
        match of {
            Type::Itself(made) => (**made).clone(),
            Type::Function(_, gives) => (**gives).clone(),
            Type::Named { .. } => self.member_of(of, "operator()", Some(given), depth),
            Type::OneOf(_) if self.imported.is_some() => {
                of.then(&|of| self.called(of, given, depth))
            }
            Type::All(_) if self.imported.is_some() => of.then(&|of| self.called(of, given, depth)),
            _ => Type::Unknown,
        }
    }

    /// The types that the parameter for argument number `argument` has in each function that
    /// the call can be of.
    fn wanted(
        &self,
        to: &Value,
        given: &[Given],
        argument: usize,
        scope: Scope,
        depth: usize,
    ) -> Vec<Type> {
        let wanted = self.wanted_by(to, given, argument, scope, depth);
        wanted.into_iter().map(|t| t.with(&[])).collect()
    }

    fn wanted_by(
        &self,
        to: &Value,
        given: &[Given],
        argument: usize,
        scope: Scope,
        depth: usize,
    ) -> Vec<Type> {
        let mut own = None;
        let members = match to {
            Value::With(to, stated) => {
                let stated = self.each_written(stated, scope, depth);
                let wanted = self.wanted_by(to, given, argument, scope, depth);
                return wanted.into_iter().map(|t| t.with(&stated)).collect();
            }
            Value::Member(of, name) => {
                if let Some(module) = self.namespace(of, scope.module) {
                    return self.wanted_in(&module, name, given, argument, scope, depth);
                }
                let of = match self.value(of, scope, depth) {
                    Type::Itself(of) => *of,
                    of => of.target(),
                };
                if name == "init" {
                    return self.wanted_by_constructor(&of, given, argument, depth);
                }
                let mut of = of;
                let mut members = self.members(&of, name);
                for _ in 0..MAX_CHOICES {
                    let next = match members.is_empty() {
                        true => self.behind(&of, name, depth),
                        false => None,
                    };
                    let Some(next) = next else {
                        break;
                    };
                    members = self.members(&next, name);
                    of = next;
                }
                own = Some(of);
                members
            }
            Value::Name(name) => {
                let around = scope.types.iter().map(|around| Type::Named {
                    path: around.clone(),
                    is_declared: true,
                    arguments: Vec::new(),
                });
                let mut around = around.map(|around| self.members(&around, name));
                match around.find(|members| !members.is_empty()) {
                    Some(members) => members,
                    None => {
                        let free = self.free(name, scope.module);
                        if !free.is_empty() {
                            return self.parameter(&free, given, argument, depth);
                        }
                        let made = self.type_named(name, scope, depth);
                        return made.map_or(Vec::new(), |made| {
                            self.wanted_by_constructor(&made, given, argument, depth)
                        });
                    }
                }
            }
            Value::In(module, name) => {
                return self.wanted_in(module, name, given, argument, scope, depth)
            }
            Value::Type(written) => {
                let made = self.written(written, scope, depth);
                return self.wanted_by_constructor(&made, given, argument, depth);
            }
            _ if self.imported.is_some() => {
                let of = self.value(to, scope, depth);
                let ways = self.ways_to_call(&of, depth).into_iter();
                return ways
                    .filter_map(|(takes, _)| takes.get(argument).cloned())
                    .collect();
            }
            _ => return Vec::new(),
        };
        let found = members.iter().map(|(fact, holder)| {
            let scope = Scope {
                own: own.as_ref(),
                holder: Some(holder),
                ..scope_of(fact)
            };
            (*fact, scope)
        });
        self.parameter(&found.collect::<Vec<_>>(), given, argument, depth)
    }

    /// `wanted` for the function or type `name` of `module`.
    fn wanted_in(
        &self,
        module: &str,
        name: &str,
        given: &[Given],
        argument: usize,
        scope: Scope,
        depth: usize,
    ) -> Vec<Type> {
        let Some(path) = self.locate(module, name, scope) else {
            return Vec::new();
        };
        let free = self.free_at(&path);
        if !free.is_empty() {
            return self.parameter(&free, given, argument, depth);
        }
        let made = self.located_type(module, name, scope, depth);
        self.wanted_by_constructor(&made, given, argument, depth)
    }

    fn wanted_by_constructor(
        &self,
        made: &Type,
        given: &[Given],
        argument: usize,
        depth: usize,
    ) -> Vec<Type> {
        let members = self.members(made, "init");
        let found: Vec<(&Fact, Scope)> = members
            .iter()
            .map(|(fact, holder)| {
                let scope = Scope {
                    own: Some(made),
                    holder: Some(holder),
                    ..scope_of(fact)
                };
                (*fact, scope)
            })
            .collect();
        self.parameter(&found, given, argument, depth)
    }

    /// The type of the parameter that every function fitting the call has for the argument.
    fn parameter(
        &self,
        found: &[(&Fact, Scope)],
        given: &[Given],
        argument: usize,
        depth: usize,
    ) -> Vec<Type> {
        let mut types: Vec<Type> = Vec::new();
        for (fact, scope) in found {
            let takes = match &fact.says {
                Says::Gives(takes, _) => takes,
                // What it holds can be called.
                Says::Holds(value) if self.imported.is_some() => {
                    let held = self.value(value, *scope, depth + 1);
                    types.extend(self.parameters_of(&held, given, argument, depth));
                    continue;
                }
                _ => continue,
            };
            let at = places(takes, given).and_then(|places| places.get(argument).copied());
            let Some((_, written)) = at.and_then(|at| takes.get(at)) else {
                continue;
            };
            types.push(self.written(written, *scope, depth + 1));
        }
        types
    }

    /// The same for what is of the type `of`.
    fn parameters_of(
        &self,
        of: &Type,
        given: &[Given],
        argument: usize,
        depth: usize,
    ) -> Vec<Type> {
        match of {
            Type::Function(takes, _) => takes.get(argument).cloned().into_iter().collect(),
            Type::OneOf(all) | Type::All(all) => {
                let each = all.iter();
                each.flat_map(|of| self.parameters_of(of, given, argument, depth))
                    .collect()
            }
            Type::Named { .. } if !self.is_spent(depth) => {
                let members = self.members(of, "operator()");
                let found = members.iter().map(|(fact, holder)| {
                    let scope = Scope {
                        own: Some(of),
                        holder: Some(holder),
                        ..scope_of(fact)
                    };
                    (*fact, scope)
                });
                self.parameter(&found.collect::<Vec<_>>(), given, argument, depth + 1)
            }
            _ => Vec::new(),
        }
    }

    fn index(&self, of: &Type, given: &[Given], depth: usize) -> Type {
        match of {
            Type::OneOf(_) | Type::All(_) => of.then(&|of| self.index(of, given, depth)),
            Type::Pointer(of) => (**of).clone(),
            Type::Named {
                path, is_declared, ..
            } => {
                let own = self
                    .member_of(of, "subscript", Some(given), depth)
                    .or(|| self.member_of(of, "operator[]", Some(given), depth));
                if *is_declared && own != Type::Unknown {
                    return own;
                }
                if let Some(imported) = self.imported {
                    let says = |of: &Type| imported.library.index(of);
                    return own.or(|| self.ask_library(of, "[]", depth, &says));
                }
                let element = match is_map(path) {
                    true => of.argument(1),
                    false => self.element(of, depth),
                };
                Type::one_of([own, element])
            }
            _ => Type::Unknown,
        }
    }

    /// What a pointer, or something that acts like one, points to.
    fn target(&self, of: Type, operator: &str, depth: usize) -> Type {
        match &of {
            Type::OneOf(_) => of.then(&|of| self.target(of.clone(), operator, depth)),
            Type::Pointer(inner) => (**inner).clone(),
            Type::Named {
                path, is_declared, ..
            } => {
                let found = self.member_of(&of, operator, Some(&[]), depth);
                if found != Type::Unknown {
                    return found;
                }
                if let Some(imported) = self.imported {
                    let extended = self.with_extended(&of);
                    let mut targets = extended
                        .iter()
                        .map(|one| (imported.library.target(one), one));
                    let target = targets.find(|(target, one)| target != *one);
                    return target.map_or(of, |(target, _)| target);
                }
                match path.as_str() {
                    _ if *is_declared => of,
                    "unique_ptr" | "shared_ptr" | "optional" | "iterator" | "auto_ptr" => {
                        of.argument(0)
                    }
                    _ => of,
                }
            }
            _ => of,
        }
    }

    /// What going through it gives.
    fn element(&self, of: &Type, depth: usize) -> Type {
        if self.is_spent(depth) {
            return Type::Unknown;
        }
        match of {
            Type::OneOf(_) | Type::All(_) => of.then(&|of| self.element(of, depth)),
            Type::Pointer(of) => (**of).clone(),
            Type::Named {
                path,
                is_declared,
                arguments,
            } => {
                if let Some(found) = self.inner_type(of, "Element", depth) {
                    if found != Type::Unknown {
                        return found;
                    }
                }
                if let Some(imported) = self.imported {
                    let says = |of: &Type| imported.library.element(of);
                    return self.ask_library(of, "[]", depth, &says);
                }
                let begin = self.member_of(of, "begin", Some(&[]), depth);
                if begin != Type::Unknown {
                    return self.target(begin, "operator*", depth);
                }
                match &arguments[..] {
                    _ if *is_declared => Type::Unknown,
                    [key, value, ..] if is_map(path) => pair(key.clone(), value.clone()),
                    [element, ..] if path != "pair" => element.clone(),
                    // Written without what it is made of.
                    [] if matches!(path.as_str(), "Array" | "Dictionary" | "Set" | "vector") => {
                        Type::Unknown
                    }
                    [] => Type::outside("", Vec::new()),
                    _ => Type::Unknown,
                }
            }
            _ => Type::Unknown,
        }
    }

    /// What a member of a type of the language's own library is, for the ones that hand on
    /// what the type was made with.
    fn library(&self, of: &Type, name: &str, given: Option<&[Given]>, depth: usize) -> Type {
        if let Some(imported) = self.imported {
            return self.outside(of, &|of| imported.library.member(of, name, given.is_some()));
        }
        let Type::Named {
            path,
            is_declared: false,
            arguments,
        } = of
        else {
            return Type::Unknown;
        };
        let element = || self.element(of, depth);
        let is_smart = matches!(
            path.as_str(),
            "unique_ptr" | "shared_ptr" | "weak_ptr" | "optional" | "atomic" | "reference_wrapper"
        );
        match name {
            "first" | "second" if path == "pair" => of.argument(usize::from(name == "second")),
            "get" | "release" if is_smart => Type::Pointer(Box::new(of.argument(0))),
            "lock" if path == "weak_ptr" => Type::outside("shared_ptr", vec![of.argument(0)]),
            "value" | "load" | "value_or" if is_smart => of.argument(0),
            "keys" if is_map(path) => Type::outside("Array", vec![of.argument(0)]),
            "values" if is_map(path) => Type::outside("Array", vec![of.argument(1)]),
            "removeValue" | "updateValue" if is_map(path) => of.argument(1),
            "at" if is_map(path) => of.argument(1),
            "begin" | "end" | "cbegin" | "cend" | "rbegin" | "rend" | "find" | "lower_bound"
            | "upper_bound" | "erase"
                if path != "Array" && path != "Set" =>
            {
                Type::outside("iterator", vec![element()])
            }
            "first" | "last" | "randomElement" | "popFirst" | "popLast" | "removeFirst"
            | "removeLast" | "remove" | "min" | "max" | "next" | "front" | "back" | "at"
            | "top" => element(),
            "data" => Type::Pointer(Box::new(element())),
            "enumerated" => {
                let numbered = [
                    ("offset", Type::outside("Int", Vec::new())),
                    ("element", element()),
                ];
                let numbered = numbered.map(|(label, t)| (label.to_string(), t));
                Type::outside("Array", vec![Type::Tuple(numbered.to_vec())])
            }
            "sorted" | "filter" | "reversed" | "shuffled" | "dropFirst" | "dropLast" | "prefix"
            | "suffix" | "drop"
                if path == "Dictionary" && name != "filter" =>
            {
                Type::outside("Array", vec![element()])
            }
            "filter" | "sorted" | "reversed" | "shuffled" | "dropFirst" | "dropLast" | "prefix"
            | "suffix" | "drop" | "lazy" | "union" | "intersection" | "subtracting"
            | "indirect" | "makeIterator" => of.clone(),
            // Nothing from the project is in it. A function could still be given a type to make.
            _ if arguments.is_empty() && given.is_none_or(<[Given]>::is_empty) => {
                Type::outside("", Vec::new())
            }
            _ if arguments.is_empty() && has_only_plain_members(path) && !is_mapping(name) => {
                Type::outside("", Vec::new())
            }
            _ => Type::Unknown,
        }
    }

    /// What the library says about a type, or about the first of those it extends.
    fn outside(&self, of: &Type, says: &dyn Fn(&Type) -> Type) -> Type {
        self.with_extended(of)
            .iter()
            .fold(Type::Unknown, |found, of| found.or(|| says(of)))
    }

    /// Whether it has elements, known or not.
    fn is_sequence(&self, of: &Type) -> bool {
        self.with_extended(of).iter().any(|t| match t {
            Type::Named { path, .. } => matches!(
                path.as_str(),
                "Array"
                    | "ArraySlice"
                    | "Set"
                    | "Dictionary"
                    | "Sequence"
                    | "Collection"
                    | "BidirectionalCollection"
                    | "RandomAccessCollection"
                    | "MutableCollection"
                    | "RangeReplaceableCollection"
            ),
            _ => false,
        })
    }

    /// What a function of the language's own library gives the closure it takes.
    fn handed_on(
        &self,
        of: &Type,
        name: &str,
        parameter: usize,
        count: usize,
        depth: usize,
    ) -> Type {
        if let Some(imported) = self.imported {
            let library = imported.library;
            let says = |of: &Type| library.handed_on(of, name, parameter, count);
            return self.ask_library(of, name, depth, &says);
        }
        let is_folding = name == "reduce";
        if is_folding && parameter == 0 {
            return Type::Unknown;
        }
        let element = match of {
            Type::Named { path, .. } if is_map(path) && name.ends_with("Values") => {
                return of.argument(1);
            }
            _ => self.element(of, depth),
        };
        match (name, element) {
            // An optional has these as well, and is what it wraps.
            ("map" | "flatMap", Type::Unknown) if parameter == 0 => match self.is_sequence(of) {
                true => Type::Unknown,
                false => of.clone(),
            },
            (
                "forEach" | "map" | "flatMap" | "compactMap" | "filter" | "contains" | "allSatisfy"
                | "first" | "last" | "firstIndex" | "lastIndex" | "removeAll" | "sorted" | "sort"
                | "min" | "max" | "drop" | "prefix" | "partition" | "split" | "reduce" | "count",
                element,
            ) => match &element {
                // Those that compare are given two elements, the others the parts of one.
                Type::Tuple(_) if count > 1 && !is_folding && !is_comparing(name) => {
                    part(&element, parameter)
                }
                _ => element,
            },
            _ => Type::Unknown,
        }
    }
}

/// Whether a function gives what the closure it takes does.
fn is_mapping(name: &str) -> bool {
    matches!(name, "map" | "flatMap" | "compactMap" | "reduce")
}

/// Whether nothing that is done with a value of this type gives one of the project's.
fn has_only_plain_members(path: &str) -> bool {
    matches!(
        path,
        "String" | "Substring" | "Character" | "Int" | "Double" | "Bool" | "string" | "literal"
    )
}

fn is_comparing(name: &str) -> bool {
    matches!(name, "sorted" | "sort" | "min" | "max")
}

fn is_map(path: &str) -> bool {
    matches!(
        path,
        "Dictionary" | "map" | "unordered_map" | "multimap" | "unordered_multimap"
    )
}

/// What a map goes through, under the names both languages have for its parts.
fn pair(key: Type, value: Type) -> Type {
    Type::Tuple(vec![("key".to_string(), key), ("value".to_string(), value)])
}

fn part(of: &Type, at: usize) -> Type {
    match of {
        Type::OneOf(_) | Type::All(_) => of.then(&|of| part(of, at)),
        Type::Tuple(parts) => parts.get(at).map_or(Type::Unknown, |(_, t)| t.clone()),
        Type::Function(takes, _) => takes.get(at).cloned().unwrap_or(Type::Unknown),
        Type::Named { path, .. } if path == "pair" || path == "tuple" => of.argument(at),
        // A part of what has nothing of the project in it.
        Type::Named { path, .. } if path.is_empty() => of.clone(),
        _ => Type::Unknown,
    }
}

/// Whether it is something from outside the project that isn't known any closer.
fn is_nameless(of: &Type) -> bool {
    matches!(of, Type::Named { path, is_declared: false, .. } if path.is_empty())
}

/// Where what a fact says is written.
fn scope_of(fact: &Fact) -> Scope<'_> {
    Scope {
        module: &fact.module,
        types: &fact.types,
        own: None,
        holder: None,
    }
}

fn itself(of: Type) -> Type {
    match of {
        Type::Unknown => Type::Unknown,
        Type::Itself(_) => of,
        Type::OneOf(types) => Type::one_of(types.into_iter().map(itself)),
        of => Type::Itself(Box::new(of)),
    }
}

/// What something of this type is, for one that is itself a type.
fn something(of: Type) -> Type {
    match of {
        Type::Itself(of) => *of,
        // Another name for one of several.
        Type::OneOf(types) => Type::one_of(types.into_iter().map(something)),
        _ => Type::Unknown,
    }
}

/// Which parameter each argument of a call is for, if the function can be called that way.
fn places(takes: &[(ParameterShape, Written)], given: &[Given]) -> Option<Vec<usize>> {
    let shapes: Vec<ParameterShape> = takes.iter().map(|(shape, _)| shape.clone()).collect();
    let can_skip: Vec<bool> = shapes
        .iter()
        .map(|p| p.is_variadic || p.is_optional.unwrap_or(true))
        .collect();
    fit(&shapes, &can_skip, given).map(|(_, places)| places)
}

/// Whether both paths can be of one type, one of them with less in front.
pub(crate) fn is_same(one: &str, other: &str) -> bool {
    is_at(one, other) || is_at(other, one)
}

/// Whether `path` is, or ends with, `end`.
fn is_at(path: &str, end: &str) -> bool {
    // It is a whole one.
    if path.starts_with("::") {
        return path == end;
    }
    path.strip_suffix(end)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with("::"))
}

fn last_segment(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}
