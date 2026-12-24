//! Finds what a name means in a language without imports of single names: Swift and C++.
//! Everything declared at the top level of any file is in sight, the members of a type can
//! be declared in any file, and several functions share a name as long as they take
//! different things.
//!
//! An adapter says where a name is used and what a call gives it (`Use`), and what each
//! function takes and which type it belongs to (`MethodShape`). In C++, where a function's
//! default values stand in the header and not where it is defined, whatever has such a
//! declaration in it has an `EdgeKind::HasType` reference to the function, saying which
//! parameters can be left out.
//!
//! What a member is used on is followed to its type (see `receivers`).

use std::cell::OnceCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::adapter::{RefDecl, RefTarget};
use crate::graph::{
    Confidence, EdgeKind, Manner, Node, NodeId, NodeKind, ParameterShape, SymbolGraph,
};
use crate::receivers::{self, Fact, Handed, Known, Receivers, Says, Suit, Type, Value, Written};

/// How a file uses a name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Use {
    /// The module path of the file, whose own functions come before those of other files.
    pub module: String,
    pub place: Place,
    /// What a call gives the function, in order. `None` when it isn't called.
    pub given: Option<Vec<Given>>,
    /// The things it gives, if any of them says something about the function.
    pub handed: Option<Box<Handed>>,
    pub manner: Manner,
}

/// What stands in front of a name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Place {
    /// Nothing. It is a member of the types around the code, the nearest first, or of what
    /// they extend, or something outside every type.
    Bare(Vec<String>),
    /// `self`: a member of the first of these types that has it.
    Own(Vec<String>),
    /// The name of a type or a namespace: `Cart`, `shop::Cart`.
    Named(String),
    /// Where only a field can be meant, of the first of these types that has it: C++'s
    /// `Cart() : total(0)`.
    Field(Vec<String>),
    /// Something of which the type can be found out.
    On {
        of: Box<Value>,
        /// The types around the code, the nearest first.
        types: Vec<String>,
        /// Whether the language's own library also has members of the name.
        is_builtin: bool,
    },
    /// Something whose type isn't known.
    Unknown,
    /// The same, for a name the language's own library also has.
    Builtin,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Given {
    /// An argument with this label, `_` for none.
    Argument(String),
    /// A closure behind the parentheses, whose label is left out.
    Closure,
    /// Any number of arguments.
    Spread,
    /// Not in a call: a parameter that a declaration has a default value for.
    Omissible,
}

/// How many fields can share the name of what is read on something unknown for it to still
/// lead to them.
const MAX_GUESSED: usize = 3;

/// What constructs a type: `Cart::init` in Swift, `Cart::Cart` in C++.
fn constructs(owner: &str, name: &str) -> bool {
    name == "init" || name == last_segment(owner)
}

fn last_segment(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// A function, property or type.
struct Named<'g> {
    node: &'g Node,
    /// Its path without what tells it from overloads.
    path: &'g str,
}

impl Named<'_> {
    fn owner(&self) -> Option<&str> {
        self.node.method.as_ref()?.owner.as_deref()
    }

    fn is_partial(&self) -> bool {
        self.node.method.as_ref().is_some_and(|m| m.is_partial)
    }

    fn is_local(&self) -> bool {
        self.node.method.as_ref().is_some_and(|m| m.is_local)
    }

    /// Its path inside its file.
    fn inside(&self) -> impl Iterator<Item = &str> {
        let depth = self.node.file.matches('/').count();
        self.path.split("::").skip(depth + 1)
    }

    /// Whether its type can be the one at `path`, which can leave out what is around that.
    fn can_be_in(&self, path: &str) -> bool {
        let inside: Vec<&str> = self.inside().collect();
        let owner = inside.split_last().map(|(_, owner)| owner.join("::"));
        let is_other = self.owner() == Some(last_segment(path));
        !is_other || owner.is_none_or(|owner| receivers::is_same(&owner, path))
    }

    fn is_type(&self) -> bool {
        matches!(self.node.kind, NodeKind::Type | NodeKind::Trait)
    }
}

/// A call of a function.
struct Call<'c> {
    given: &'c [Given],
    handed: Option<&'c Handed>,
    manner: Manner,
    /// The module path of the file it is in.
    module: &'c str,
    /// What `handed` has, followed once it is needed.
    known: OnceCell<Vec<Known>>,
}

impl<'c> Call<'c> {
    fn of(used: &'c Use) -> Option<Self> {
        Some(Self {
            given: used.given.as_deref()?,
            handed: used.handed.as_deref(),
            manner: used.manner,
            module: &used.module,
            known: OnceCell::new(),
        })
    }
}

/// How well a function takes what a call gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fit {
    /// Only if what is spread out has the right length, or if what is given a closure stands
    /// for a function.
    Maybe,
    Yes,
}

/// A function that can take what a call gives it, and which of its parameters each of those is
/// for.
type Fitting<'a, 'g> = (&'a Named<'g>, Fit, Vec<usize>);

/// The names one language declares.
#[derive(Default)]
struct Names<'g> {
    by_name: HashMap<&'g str, Vec<Named<'g>>>,
    /// What the types of a name extend.
    bases: HashMap<&'g str, Vec<&'g str>>,
    /// The types extending those of a name.
    subtypes: HashMap<&'g str, Vec<&'g str>>,
    /// Members that only hold a value: `cart.rows` is no use of a function `rows`.
    held: HashMap<&'g str, Vec<Named<'g>>>,
    /// The parameters of functions of a name, in declarations with default values.
    declared: HashMap<&'g str, Vec<&'g [Given]>>,
    receivers: Receivers<'g>,
    /// What is said about each function, by its path.
    functions: HashMap<&'g str, &'g Fact>,
}

pub struct Visible<'g> {
    graph: &'g SymbolGraph,
    refs: &'g [RefDecl],
    names: OnceCell<HashMap<&'g str, Names<'g>>>,
}

impl<'g> Visible<'g> {
    pub fn new(graph: &'g SymbolGraph, refs: &'g [RefDecl]) -> Self {
        Self {
            graph,
            refs,
            names: OnceCell::new(),
        }
    }

    /// What `r` leads to, or `None` if it isn't written the way this resolves.
    pub fn resolve(&self, r: &RefDecl, language: &str) -> Option<Vec<(NodeId, Confidence)>> {
        let RefTarget::Visible(used) = &r.to_target else {
            return None;
        };
        let names = self.names.get_or_init(|| self.collect());
        Some(match names.get(language) {
            Some(names) => names.resolve(&r.to_name, r.kind, used),
            None => Vec::new(),
        })
    }

    fn collect(&self) -> HashMap<&'g str, Names<'g>> {
        let mut found: HashMap<&str, Names> = HashMap::new();
        let mut paths = HashMap::new();
        let mut nodes: Vec<&Node> = self
            .graph
            .nodes()
            .filter(|n| !matches!(n.kind, NodeKind::Contract(_)))
            .collect();
        nodes.sort_unstable_by(|a, b| (&a.file, a.line, &a.id).cmp(&(&b.file, b.line, &b.id)));
        for node in nodes {
            let path = match &node.method {
                Some(_) => crate::linker::without_variant(&node.qualified_path),
                None => &node.qualified_path,
            };
            let name = last_segment(path);
            paths.insert(node.qualified_path.as_str(), (node.language.as_str(), name));
            if node.is_test || node.kind == NodeKind::Module {
                continue;
            }
            let names = found.entry(node.language.as_str()).or_default();
            let named = Named { node, path };
            if node.kind == NodeKind::Value {
                names.held.entry(name).or_default().push(named);
                continue;
            }
            if named.is_type() {
                let inside: Vec<&str> = named.inside().collect();
                let inside = inside.join("::");
                let module = path.strip_suffix(&inside).unwrap_or_default();
                let module = module.trim_end_matches(':');
                let is_partial = named.is_partial();
                names.receivers.add_type(inside, name, module, is_partial);
            }
            names.by_name.entry(name).or_default().push(named);
        }
        let facts = [EdgeKind::Extends, EdgeKind::HasType];
        for r in self.refs.iter().filter(|r| facts.contains(&r.kind)) {
            if let (RefTarget::Fact(fact), Some((language, _))) =
                (&r.to_target, paths.get(r.from_qualified_path.as_str()))
            {
                let names = found.entry(language).or_default();
                names.receivers.add_fact(&r.to_name, fact);
                if matches!(fact.says, Says::Gives(..)) {
                    names.functions.insert(&r.from_qualified_path, fact);
                }
            }
            let (RefTarget::Visible(used), Some((language, name))) =
                (&r.to_target, paths.get(r.from_qualified_path.as_str()))
            else {
                continue;
            };
            let names = found.entry(language).or_default();
            if r.kind == EdgeKind::HasType {
                if let Some(takes) = &used.given {
                    names.declared.entry(&r.to_name).or_default().push(takes);
                }
                continue;
            }
            names.bases.entry(name).or_default().push(&r.to_name);
            names.subtypes.entry(&r.to_name).or_default().push(name);
        }
        found
    }
}

impl<'g> Names<'g> {
    fn resolve<'a>(&'a self, name: &str, kind: EdgeKind, used: &Use) -> Vec<(NodeId, Confidence)> {
        let mut found: Vec<(&'a Named<'g>, Confidence)> = Vec::new();
        let mut add = |named: Vec<&'a Named<'g>>, confidence: Confidence| {
            for named in named {
                if found.iter().all(|(n, _)| n.node.id != named.node.id) {
                    found.push((named, confidence));
                }
            }
        };
        let call = Call::of(used);
        let call = call.as_ref();
        self.find(name, kind, used, call, &mut add);
        // Calling a type calls its constructor.
        if kind == EdgeKind::Calls && call.is_some() {
            let made: Vec<&Named> = found
                .iter()
                .map(|(named, _)| *named)
                .filter(|named| named.is_type())
                .collect();
            for named in made {
                let constructors = self.constructors(named.path, call);
                // One that Swift makes up takes a value for each property.
                if let (true, Some(call)) = (constructors.is_empty(), call) {
                    let labels = call.given.iter().filter_map(|given| match given {
                        Given::Argument(label) => Some(label),
                        _ => None,
                    });
                    for set in labels.flat_map(|label| self.holding(named.path, label)) {
                        found.push((set, Confidence::Exact));
                    }
                }
                let confidence = sure_if_one(&constructors);
                for constructor in constructors {
                    if found.iter().all(|(n, _)| n.node.id != constructor.node.id) {
                        found.push((constructor, confidence));
                    }
                }
            }
        }
        let whole = |(named, _): &&(&Named, Confidence)| !named.is_partial();
        let has_whole = |name: &str| {
            let mut types = found.iter().filter(whole).filter(|(n, _)| n.is_type());
            types.any(|(n, _)| last_segment(n.path) == name)
        };
        found
            .iter()
            .filter(|(named, _)| !named.is_partial() || !has_whole(last_segment(named.path)))
            .map(|(named, confidence)| {
                let confidence = match self.is_special(named, &used.module) {
                    true => confidence.weaker(Confidence::Probable),
                    false => *confidence,
                };
                (named.node.id.clone(), confidence)
            })
            .collect()
    }

    /// Whether only a special case of a C++ template has this member: which one is used, the
    /// name of the template doesn't say.
    fn is_special(&self, member: &Named, module: &str) -> bool {
        let Some((of, _)) = member.path.rsplit_once("::") else {
            return false;
        };
        let types = self.by_name.get(last_segment(of)).into_iter().flatten();
        let mut types = types.filter(|t| t.path == of && t.is_type());
        member.node.language == "cpp" && types.any(Named::is_partial) && !is_in(member, module)
    }

    /// The constructors of the type at `path` that take `given`.
    fn constructors(&self, path: &str, call: Option<&Call>) -> Vec<&Named<'g>> {
        let own = last_segment(path);
        let named = |name| self.by_name.get(name).into_iter().flatten();
        let all: Vec<&Named> = named("init")
            .chain(named(own))
            .filter(|n| !n.is_type())
            .collect();
        self.member(&all, own, call, &mut HashSet::new())
    }

    fn find<'a>(
        &'a self,
        name: &str,
        kind: EdgeKind,
        used: &Use,
        call: Option<&Call>,
        add: &mut dyn FnMut(Vec<&'a Named<'g>>, Confidence),
    ) {
        let wanted = |named: &Named| match kind {
            EdgeKind::Extends => named.is_type(),
            EdgeKind::References => !named.is_type(),
            _ => true,
        };
        let in_reach = |named: &Named| !named.is_local() || is_in(named, &used.module);
        let all: Vec<&Named> = self
            .by_name
            .get(name)
            .into_iter()
            .flatten()
            .filter(|n| wanted(n) && in_reach(n))
            .collect();
        match &used.place {
            Place::Bare(types) | Place::Own(types) => {
                for owner in types {
                    let held = self.holding(owner, name);
                    if call.is_none() && !held.is_empty() {
                        add(beside_held(&all, owner), Confidence::Probable);
                        add_held(held, add);
                        return;
                    }
                    let own = self.member(&all, owner, call, &mut HashSet::new());
                    let instead = self.overriding(&all, owner, call);
                    if !own.is_empty() || !instead.is_empty() {
                        let confidence = sure_if_one(&own);
                        add(own, confidence);
                        add(instead, Confidence::Probable);
                        return;
                    }
                    if !held.is_empty() {
                        return add_held(held, add);
                    }
                }
                if matches!(used.place, Place::Bare(_)) {
                    let free = all.iter().filter(|n| !self.is_member(n)).copied().collect();
                    let free = without_partial(self.fitting(free, call));
                    let free = nearest(free, &used.module);
                    let confidence = by_name_alone(&free);
                    add(free, confidence);
                }
            }
            Place::Named(owner) => {
                let is_type = self.is_type(last_segment(owner));
                let held = self.holding(owner, name);
                if call.is_none() && !held.is_empty() {
                    return add_held(held, add);
                }
                let own = match is_type {
                    true => self.member(&all, owner, call, &mut HashSet::new()),
                    false => {
                        let inside = |n: &&Named| ends_with(n.path, owner, name);
                        self.fitting(all.iter().copied().filter(inside).collect(), call)
                    }
                };
                if !own.is_empty() {
                    let confidence = match is_type {
                        true => sure_if_one(&own),
                        false => by_name_alone(&own),
                    };
                    add(own, confidence);
                } else if !held.is_empty() {
                    add_held(held, add);
                } else if !is_type && kind == EdgeKind::Calls && !constructs(owner, name) {
                    // A namespace a macro opens, or another name for a type.
                    let free = all.iter().filter(|n| !self.is_member(n)).copied().collect();
                    let free = self.fitting(free, call);
                    if free.is_empty() {
                        return add(self.fitting(all, call), Confidence::Heuristic);
                    }
                    let confidence = match owner == LIBRARY {
                        true => Confidence::Heuristic,
                        false => by_name_alone(&free).weaker(Confidence::Probable),
                    };
                    add(free, confidence);
                }
            }
            Place::Field(types) => {
                let mut held = types.iter().map(|owner| self.holding(owner, name));
                if let Some(held) = held.find(|held| !held.is_empty()) {
                    add_held(held, add);
                }
            }
            Place::On {
                of,
                types,
                is_builtin,
            } => {
                let of = self.receivers.follow(of, &used.module, types);
                if !self.on(&of, name, &all, call, add) {
                    self.on_anything(name, all, call, *is_builtin, add);
                }
            }
            Place::Unknown => self.on_anything(name, all, call, false, add),
            Place::Builtin => self.on_anything(name, all, call, true, add),
        }
    }

    /// Adds the members `name` of the type `of`. `false` if it isn't known whether it has any.
    fn on<'a>(
        &'a self,
        of: &Type,
        name: &str,
        all: &[&'a Named<'g>],
        call: Option<&Call>,
        add: &mut dyn FnMut(Vec<&'a Named<'g>>, Confidence),
    ) -> bool {
        let (path, is_declared) = match of {
            Type::Unknown | Type::Parameter(_) => return false,
            Type::Itself(of) | Type::Pointer(of) => return self.on(of, name, all, call, add),
            Type::All(of) => {
                let known = of.iter().map(|of| self.on(of, name, all, call, add));
                return known.fold(false, |any, known| any | known);
            }
            Type::OneOf(of) => {
                let mut is_known = false;
                let mut found = Vec::new();
                for of in of {
                    let mut own = Vec::new();
                    is_known |= self.on(of, name, all, call, &mut |named, confidence| {
                        if !named.is_empty() {
                            own.push((named, confidence));
                        }
                    });
                    found.extend((!own.is_empty()).then_some(own));
                }
                // If only one of them has such a member, it is that one.
                let is_one = found.len() == 1;
                for (named, confidence) in found.into_iter().flatten() {
                    let confidence = match is_one {
                        true => confidence,
                        false => confidence.weaker(Confidence::Probable),
                    };
                    add(named, confidence);
                }
                return is_known;
            }
            // They have no members of their own.
            Type::Tuple(_) | Type::Function(..) => return true,
            Type::Named {
                path, is_declared, ..
            } => (path, *is_declared),
        };
        let near: Vec<&Named> = all.iter().copied().filter(|n| n.can_be_in(path)).collect();
        let held = self.holding(path, name);
        if call.is_none() && !held.is_empty() {
            add(beside_held(&near, path), Confidence::Probable);
            add_held(held, add);
            return true;
        }
        let own = self.member(&near, path, call, &mut HashSet::new());
        let instead = self.overriding(&near, path, call);
        if !own.is_empty() || !instead.is_empty() {
            // The library's own type can have such a member that isn't what the project adds.
            let is_its_own = |n: &&Named| n.owner() == Some(last_segment(path));
            let confidence = match is_declared || own.iter().all(is_its_own) {
                true => sure_if_one(&own),
                false => Confidence::Probable,
            };
            add(own, confidence);
            add(instead, Confidence::Probable);
            return true;
        }
        if !held.is_empty() {
            add_held(held, add);
            return true;
        }
        if self.receivers.has_member(path, name) {
            return true;
        }
        // What the project adds to a type from outside can be there for this one as well.
        let is_added = |n: &&Named| {
            n.owner().is_some_and(|owner| {
                let types = self.by_name.get(owner).into_iter().flatten();
                let mut types = types.filter(|t| t.is_type()).peekable();
                types.peek().is_some() && types.all(Named::is_partial)
            })
        };
        let added = self.fitting(all.iter().copied().filter(is_added).collect(), call);
        let is_known = !is_declared || self.receivers.extends_outside(path);
        let is_found = !added.is_empty();
        let confidence = by_name_alone(&added).weaker(Confidence::Probable);
        add(added, confidence);
        is_found || is_known
    }

    /// Adds the members `name` of every type.
    fn on_anything<'a>(
        &'a self,
        name: &str,
        all: Vec<&'a Named<'g>>,
        call: Option<&Call>,
        is_builtin: bool,
        add: &mut dyn FnMut(Vec<&'a Named<'g>>, Confidence),
    ) {
        // Reading `cart.total` hardly ever hands on a function.
        let is_likely = |n: &&Named| call.is_some() || n.node.kind == NodeKind::Field;
        let members = all
            .into_iter()
            .filter(|n| self.is_member(n) && is_likely(n))
            .collect();
        let members = self.fitting(members, call);
        // Nearly every type has an `init()` or `init(_:)`.
        let is_labelled = |given: &Given| matches!(given, Given::Argument(label) if label != "_");
        let is_telling = call.is_some_and(|call| call.given.iter().any(is_labelled));
        if name == "init" && !is_telling {
            return;
        }
        let held = self.held.get(name).filter(|_| call.is_none());
        let is_held = held.is_some();
        if let Some(held) = held.filter(|held| !is_builtin && held.len() <= MAX_GUESSED) {
            add(held.iter().collect(), Confidence::Heuristic);
        }
        let confidence = match is_builtin || is_held {
            true => Confidence::Heuristic,
            false => by_name_alone(&members).weaker(Confidence::Probable),
        };
        add(members, confidence);
    }

    /// Those that take what a call gives, the ones known to before the ones that may.
    fn fitting<'a>(&self, found: Vec<&'a Named<'g>>, call: Option<&Call>) -> Vec<&'a Named<'g>> {
        let Some(call) = call else {
            // What is read is the property, if a function has the same name.
            let is_property = |n: &&Named| n.node.kind == NodeKind::Field;
            let properties: Vec<&Named> = found.iter().copied().filter(is_property).collect();
            let is_hidden = |n: &&Named| {
                !is_property(n) && properties.iter().any(|p| p.inside().eq(n.inside()))
            };
            return found.into_iter().filter(|n| !is_hidden(n)).collect();
        };
        let fits: Vec<(&Named, Fit, Vec<usize>)> = found
            .into_iter()
            .filter_map(|named| {
                let takes = named.node.method.as_ref().and_then(|m| m.takes.as_deref());
                let Some(takes) = takes else {
                    return Some((named, Fit::Yes, Vec::new()));
                };
                let can_skip: Vec<bool> = takes
                    .iter()
                    .enumerate()
                    .map(|(at, p)| {
                        let elsewhere = || self.is_omissible(named, at, takes.len());
                        p.is_variadic || p.is_optional.unwrap_or_else(elsewhere)
                    })
                    .collect();
                let (fit, places) = fit(takes, &can_skip, call.given)?;
                Some((named, fit, places))
            })
            .collect();
        let fits = match call.handed {
            Some(handed) if fits.len() > 1 => self.suiting(fits, call, handed),
            _ => fits,
        };
        let best = fits.iter().map(|(_, fit, _)| *fit).max();
        let fits = fits.into_iter().filter(|(_, fit, _)| Some(*fit) == best);
        self.called_so(fits.map(|(named, ..)| named).collect(), call.manner)
    }

    /// Of functions that take the same, the one meant for a call made like this.
    fn called_so<'a>(&self, found: Vec<&'a Named<'g>>, manner: Manner) -> Vec<&'a Named<'g>> {
        let wanted = manner.wanted();
        if found.len() < 2 || wanted.is_empty() {
            return found;
        }
        let rank = |n: &Named| {
            let mode = n.node.method.as_ref().map(|m| m.mode).unwrap_or_default();
            wanted
                .iter()
                .position(|w| *w == mode)
                .unwrap_or(wanted.len())
        };
        let takes = |n: &Named| match self.functions.get(n.node.qualified_path.as_str()) {
            Some(Fact {
                says: Says::Gives(takes, _),
                ..
            }) => Some(takes),
            _ => None,
        };
        let is_beaten = |one: &Named| {
            found.iter().any(|other| {
                rank(other) < rank(one)
                    && other.inside().eq(one.inside())
                    && takes(other) == takes(one)
            })
        };
        let left = found.iter().copied().filter(|n| !is_beaten(n));
        left.collect()
    }

    /// Those whose parameters can be what a call hands them, without the overloads that
    /// another one suits better. All of them if none can: then something was misunderstood.
    fn suiting<'a>(
        &self,
        fits: Vec<Fitting<'a, 'g>>,
        call: &Call,
        handed: &Handed,
    ) -> Vec<Fitting<'a, 'g>> {
        let known = call.known.get_or_init(|| {
            let all = handed.arguments.iter();
            all.map(|a| self.receivers.known(a, call.module, &handed.types))
                .collect()
        });
        let rated: Vec<Vec<Rated>> = fits
            .iter()
            .map(|(named, _, places)| {
                let fact = self.functions.get(named.node.qualified_path.as_str());
                let suits = known.iter().enumerate().map(|(at, given)| {
                    let parameter = fact.and_then(|fact| match &fact.says {
                        Says::Gives(takes, _) => Some((fact, takes.get(*places.get(at)?)?)),
                        _ => None,
                    });
                    match parameter {
                        Some((fact, taken)) => Rated {
                            suit: self
                                .receivers
                                .suit(given, fact, taken, handed.is_converting),
                            taken: Some(&taken.1),
                        },
                        None => Rated {
                            suit: Suit::Unknown,
                            taken: None,
                        },
                    }
                });
                suits.collect()
            })
            .collect();
        let can = |rated: &Vec<Rated>| rated.iter().all(|r| r.suit != Suit::No);
        if !rated.iter().any(can) {
            return fits;
        }
        let is_beaten = |at: usize| {
            let others = fits.iter().zip(&rated).filter(|(_, suits)| can(suits));
            let mut better = others.filter(|(_, suits)| is_better(suits, &rated[at]));
            better.any(|((other, ..), _)| other.inside().eq(fits[at].0.inside()))
        };
        let is_left: Vec<bool> = (0..fits.len())
            .map(|at| can(&rated[at]) && !is_beaten(at))
            .collect();
        let left = fits.into_iter().zip(is_left);
        left.filter_map(|(fit, is_left)| is_left.then_some(fit))
            .collect()
    }

    /// Whether a declaration of a function with `count` parameters lets a call leave out the
    /// one at `at`.
    fn is_omissible(&self, named: &Named, at: usize, count: usize) -> bool {
        let declared = self.declared.get(last_segment(named.path));
        declared
            .into_iter()
            .flatten()
            .any(|takes| takes.len() == count && takes.get(at) == Some(&Given::Omissible))
    }

    /// The members `name` of the type `owner`, or of one it extends, that only hold a value.
    fn holding(&self, owner: &str, name: &str) -> Vec<&Named<'g>> {
        let Some(all) = self.held.get(name) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut stack = vec![last_segment(owner)];
        while let Some(short) = stack.pop() {
            let own = all.iter().filter(|n| n.owner() == Some(short));
            let own: Vec<&Named> = own.collect();
            if !own.is_empty() {
                let exactly = own.iter().copied().filter(|n| n.can_be_in(owner));
                let exactly: Vec<&Named> = exactly.collect();
                return match exactly.is_empty() {
                    true => own,
                    false => exactly,
                };
            }
            if seen.insert(short) {
                stack.extend(self.bases.get(short).into_iter().flatten());
            }
        }
        Vec::new()
    }

    fn is_type(&self, name: &str) -> bool {
        let named = self.by_name.get(name);
        named.is_some_and(|named| named.iter().any(Named::is_type))
    }

    /// Whether it belongs to a type. What stands in front of a name can be a namespace.
    fn is_member(&self, named: &Named) -> bool {
        named.owner().is_some_and(|owner| self.is_type(owner))
    }

    /// Those of `all` that are members of the type `owner`, or else of the nearest type it
    /// extends that has any.
    fn member<'a>(
        &self,
        all: &[&'a Named<'g>],
        owner: &str,
        call: Option<&Call>,
        seen: &mut HashSet<String>,
    ) -> Vec<&'a Named<'g>> {
        let short = last_segment(owner);
        if !seen.insert(short.to_string()) {
            return Vec::new();
        }
        let own: Vec<&Named> = all
            .iter()
            .copied()
            .filter(|n| n.owner() == Some(short))
            .collect();
        let exactly: Vec<&Named> = own
            .iter()
            .copied()
            .filter(|n| ends_with(n.path, owner, last_segment(n.path)))
            .collect();
        let own = match exactly.is_empty() {
            true => own,
            false => exactly,
        };
        let own = self.fitting(own, call);
        if !own.is_empty() {
            return own;
        }
        // A constructor of the type it extends has that type's name in C++.
        let mut found: Vec<&Named> = Vec::new();
        for base in self.bases.get(short).into_iter().flatten() {
            for named in self.member(all, base, call, seen) {
                if found.iter().all(|n| n.node.id != named.node.id) {
                    found.push(named);
                }
            }
        }
        found
    }

    /// Those of `all` that belong to a type extending `owner`: what a call may run instead.
    fn overriding<'a>(
        &self,
        all: &[&'a Named<'g>],
        owner: &str,
        call: Option<&Call>,
    ) -> Vec<&'a Named<'g>> {
        let short = last_segment(owner);
        if all.iter().any(|n| constructs(short, last_segment(n.path))) {
            return Vec::new();
        }
        let mut seen = HashSet::from([short]);
        let mut stack = vec![short];
        while let Some(owner) = stack.pop() {
            for subtype in self.subtypes.get(owner).into_iter().flatten() {
                if seen.insert(subtype) {
                    stack.push(subtype);
                }
            }
        }
        seen.remove(short);
        let below = |n: &&Named| n.owner().is_some_and(|owner| seen.contains(owner));
        self.fitting(all.iter().copied().filter(below).collect(), call)
    }
}

/// How an argument suits the parameter it is for, which is written like this.
struct Rated<'g> {
    suit: Suit,
    taken: Option<&'g Written>,
}

/// Whether one of two overloads suits every argument at least as well as the other, and one
/// better.
fn is_better(one: &[Rated], other: &[Rated]) -> bool {
    let mut is_better = false;
    for (one, other) in one.iter().zip(other) {
        let is_known = one.suit != Suit::Unknown && other.suit != Suit::Unknown;
        match one.suit.cmp(&other.suit) {
            // Nothing is better than what fits exactly.
            Ordering::Greater if is_known || one.suit == Suit::Exactly => is_better = true,
            Ordering::Equal if is_known => {}
            _ if one.taken.is_some() && one.taken == other.taken => {}
            _ => return false,
        }
    }
    is_better
}

/// Whether `path` is `name` right inside `owner`.
fn ends_with(path: &str, owner: &str, name: &str) -> bool {
    path.strip_suffix(name)
        .and_then(|rest| rest.strip_suffix("::"))
        .and_then(|rest| rest.strip_suffix(owner))
        .is_some_and(|rest| rest.is_empty() || rest.ends_with("::"))
}

/// The namespace of a language's own library. A function of the project can still be meant
/// where only the name says that something is from there.
const LIBRARY: &str = "std";

fn sure_if_one(found: &[&Named]) -> Confidence {
    match found.len() {
        1 => Confidence::Exact,
        _ => Confidence::Probable,
    }
}

/// How sure a match is with nothing but the name to go by: overloads of one function are
/// likelier than functions that have nothing to do with each other.
fn by_name_alone(found: &[&Named]) -> Confidence {
    match found {
        [_] => Confidence::Exact,
        [first, rest @ ..] if rest.iter().all(|n| n.inside().eq(first.inside())) => {
            Confidence::Probable
        }
        _ => Confidence::Heuristic,
    }
}

/// Without the additions to types whose declaration is there too.
fn without_partial<'a, 'g>(found: Vec<&'a Named<'g>>) -> Vec<&'a Named<'g>> {
    match found.iter().any(|n| n.is_type() && !n.is_partial()) {
        true => found.into_iter().filter(|n| !n.is_partial()).collect(),
        false => found,
    }
}

/// Those in the file itself, or all of them if it has none. What another file adds to a
/// namespace are overloads of what this one has there.
fn nearest<'a, 'g>(found: Vec<&'a Named<'g>>, module: &str) -> Vec<&'a Named<'g>> {
    let near: Vec<&Named> = found.iter().copied().filter(|n| is_in(n, module)).collect();
    if near.is_empty() {
        return found;
    }
    let is_overload = |named: &Named| {
        named.inside().count() > 1 && near.iter().any(|n| n.inside().eq(named.inside()))
    };
    found
        .into_iter()
        .filter(|n| is_in(n, module) || is_overload(n))
        .collect()
}

fn is_in(named: &Named, module: &str) -> bool {
    let rest = named.path.strip_prefix(module);
    rest.is_some_and(|rest| rest.starts_with("::"))
}

fn add_held<'a, 'g>(held: Vec<&'a Named<'g>>, add: &mut dyn FnMut(Vec<&'a Named<'g>>, Confidence)) {
    let confidence = sure_if_one(&held);
    add(held, confidence);
}

/// The properties right in the type `owner`, where one of the same name only holds a value.
/// That can be a case of the same type, or belong to another type called the same.
fn beside_held<'a, 'g>(all: &[&'a Named<'g>], owner: &str) -> Vec<&'a Named<'g>> {
    let owner = Some(last_segment(owner));
    all.iter()
        .copied()
        .filter(|n| n.owner() == owner && n.node.kind == NodeKind::Field)
        .collect()
}

/// Whether a function taking `takes`, of which a call can leave out those that `can_skip`,
/// can be called with `given`, and which parameter each of those is for.
pub(crate) fn fit(
    takes: &[ParameterShape],
    can_skip: &[bool],
    given: &[Given],
) -> Option<(Fit, Vec<usize>)> {
    let is_needed = |range: std::ops::Range<usize>| can_skip[range].contains(&false);
    let mut next = 0;
    let mut is_open = false;
    let mut is_likely = true;
    let mut places = Vec::new();
    for given in given {
        let at = match given {
            Given::Spread | Given::Omissible => return Some((Fit::Maybe, places)),
            Given::Argument(label) => {
                if is_open && label == "_" {
                    places.push(next - 1);
                    continue;
                }
                next + takes[next..].iter().position(|p| p.label == *label)?
            }
            Given::Closure => (next..takes.len())
                .find(|at| !can_skip[*at])
                .or(takes.len().checked_sub(1).filter(|last| *last >= next))?,
        };
        if is_needed(next..at) {
            return None;
        }
        is_likely &= *given != Given::Closure || takes[at].is_function;
        is_open = takes[at].is_variadic;
        places.push(at);
        next = at + 1;
    }
    if is_needed(next..takes.len()) {
        return None;
    }
    let fit = match is_likely {
        true => Fit::Yes,
        false => Fit::Maybe,
    };
    Some((fit, places))
}
