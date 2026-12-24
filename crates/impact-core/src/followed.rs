//! Members used on something whose type the linker follows, in a language that imports its
//! names: Rust, Python and TypeScript.
//!
//! The adapter writes a use as a `Follow`, with what stands in front of the member as a
//! `Value`, and what every declaration says about types as a `Fact` (see `receivers`). Four
//! things differ from the languages of `visible`:
//!
//! - A name of the project is always written with the module this file has it from, as the
//!   file's imports say: `Written::In` and `Value::In`, with the module exactly as in
//!   `RefTarget::Module`. Those in the file itself have the file's own module. `Named` is for
//!   everything else: type parameters, `Self`, and what the language or its library has.
//! - `Fact::types` and `Follow::types` have the whole path of each type, as its symbol has it,
//!   with `::` in front: `::store::cart::Cart`.
//! - `Fact::module` is the module right around a declaration outside every type, inline ones
//!   included, so that together with its name it is the path of its symbol.
//! - Members can be declared away from their type (`impl Cart` in another file than `struct
//!   Cart`). Their paths then go through a type that isn't there: `::checkout::Cart::pay`. For
//!   each such place there is a `Says::Means` fact under the type's name, with that place as
//!   the first of its `types`, saying what is really meant: `In("store::cart", "Cart")`, a
//!   `Named` one of the library, or `Any` for members that every type gets.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::adapter::{RefDecl, RefTarget};
use crate::graph::{Confidence, EdgeKind, Node, NodeId, NodeKind, SymbolGraph};
use crate::linker::{without_variant, CONSTRUCTORS};
use crate::receivers::library;
use crate::receivers::{Fact, Modules, Receivers, Says, Type, Value, Written, EVERY};

/// A use of a member. The reference's `to_name` is what `otherwise` goes with.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Follow {
    /// The module path of the file.
    pub module: String,
    /// The types around the code, the nearest first.
    pub types: Vec<String>,
    /// What the member is used on.
    pub of: Value,
    pub member: String,
    pub is_called: bool,
    /// What the adapter can say without knowing the type, which counts if it can't be found
    /// out. `None` if that is nothing.
    pub otherwise: Option<Box<RefTarget>>,
}

/// How many types standing for each other are gone through for a member.
const MAX_BEHIND: usize = 8;

/// The facts of the languages this handles, with the name and the language of each, once every
/// member is with its type.
pub(crate) struct Facts<'g> {
    all: Vec<(String, &'g str, Fact)>,
    /// The real type at each place that only has members of it.
    meant: HashMap<String, String>,
}

impl<'g> Facts<'g> {
    pub(crate) fn collect(
        graph: &SymbolGraph,
        refs: &'g [RefDecl],
        language_of: impl Fn(&str) -> &'g str,
        modules: &dyn Modules,
    ) -> Self {
        let mut all = Vec::new();
        for r in refs.iter().filter(|r| r.kind == EdgeKind::HasType) {
            let RefTarget::Fact(fact) = &r.to_target else {
                continue;
            };
            let language = language_of(&r.from_qualified_path);
            if library::of_language(language).is_some() {
                all.push((r.to_name.clone(), language, (**fact).clone()));
            }
        }
        let types: HashSet<&str> = graph
            .nodes()
            .filter(|n| matches!(n.kind, NodeKind::Type | NodeKind::Trait))
            .map(|n| n.qualified_path.as_str())
            .collect();
        // The other names of types, by their paths.
        let mut aliases: HashMap<String, (&Written, &str)> = HashMap::new();
        for (name, _, fact) in &all {
            if let (Says::Means(written), true) = (&fact.says, fact.types.is_empty()) {
                let path = format!("::{}::{name}", fact.module);
                aliases.insert(path, (written, &fact.module));
            }
        }
        let mut meant = HashMap::new();
        for (name, _, fact) in &all {
            let (Says::Means(written), Some(place)) = (&fact.says, fact.types.first()) else {
                continue;
            };
            let is_place = place.rsplit("::").next() == Some(name.as_str());
            if !is_place || types.contains(place.trim_start_matches("::")) {
                continue;
            }
            let (mut written, mut from) = (written, fact.module.as_str());
            for _ in 0..MAX_BEHIND {
                let Written::In(module, name, _) = written else {
                    break;
                };
                let path = modules.locate(from, module, name);
                let Some(alias) = path.and_then(|path| aliases.get(&path)) else {
                    break;
                };
                (written, from) = *alias;
            }
            let real = match written {
                Written::In(module, name, _) => modules
                    .locate(from, module, name)
                    .unwrap_or_else(|| name.clone()),
                Written::Named(name, _) => name.clone(),
                Written::Any => EVERY.to_string(),
                _ => continue,
            };
            meant.insert(place.clone(), real);
        }
        for (name, _, fact) in &mut all {
            if let Some(real) = fact.types.first().and_then(|own| meant.get(own)) {
                // What a type extends goes by the type's name.
                if matches!(fact.says, Says::Extends(..)) {
                    *name = real.rsplit("::").next().unwrap_or(real).to_string();
                }
                fact.types[0] = real.clone();
            }
        }
        Self { all, meant }
    }

    fn real<'a>(&'a self, place: &'a str) -> &'a str {
        self.meant.get(place).map_or(place, String::as_str)
    }
}

/// What a member is used on, the module this is in, and the types around.
type Used = (Value, String, Vec<String>);

/// Resolves the uses of one language.
pub(crate) struct Followed<'g> {
    facts: &'g Facts<'g>,
    receivers: Receivers<'g>,
    /// By the path of the type they belong to and their name.
    members: HashMap<(&'g str, &'g str), Vec<&'g Node>>,
    /// The types directly extending each type.
    subtypes: OnceCell<HashMap<String, Vec<String>>>,
    /// The functions implementing members of each type outside of any type.
    implementing: OnceCell<HashMap<String, Vec<&'g Node>>>,
    language: &'g str,
    modules: &'g dyn Modules,
    by_path: HashMap<&'g str, &'g Node>,
    /// By path and line, for functions that share a path.
    by_line: HashMap<(&'g str, usize), &'g Node>,
    /// What was found out about each thing members are used on.
    known: RefCell<HashMap<Used, Type>>,
}

impl<'g> Followed<'g> {
    pub(crate) fn new(
        graph: &'g SymbolGraph,
        facts: &'g Facts<'g>,
        language: &'g str,
        modules: &'g dyn Modules,
    ) -> Option<Self> {
        let mut receivers = Receivers::with_imports(modules, library::of_language(language)?);
        let mut nodes: Vec<&Node> = graph.nodes().filter(|n| n.language == language).collect();
        nodes.sort_unstable_by(|a, b| (&a.file, a.line, &a.id).cmp(&(&b.file, b.line, &b.id)));
        let mut members: HashMap<(&str, &str), Vec<&Node>> = HashMap::new();
        let is_type = |n: &Node| matches!(n.kind, NodeKind::Type | NodeKind::Trait);
        let types: HashSet<&str> = nodes
            .iter()
            .filter(|n| is_type(n))
            .map(|n| n.qualified_path.as_str())
            .collect();
        let mut by_path = HashMap::new();
        let mut by_line = HashMap::new();
        for node in nodes {
            by_path.insert(node.qualified_path.as_str(), node);
            by_line.insert((node.qualified_path.as_str(), node.line), node);
            let path = match &node.method {
                Some(_) => without_variant(&node.qualified_path),
                None => &node.qualified_path,
            };
            let (owner, name) = path.rsplit_once("::").unwrap_or(("", path));
            if is_type(node) {
                receivers.add_type(format!("::{path}"), name, owner, false);
            }
            let place = format!("::{owner}");
            let owner = match facts.meant.get(&place) {
                Some(real) => real.as_str(),
                None if types.contains(owner) => owner,
                None => continue,
            };
            let owner = owner.trim_start_matches("::");
            members.entry((owner, name)).or_default().push(node);
        }
        for (name, own, fact) in &facts.all {
            if *own == language {
                receivers.add_fact(name, fact);
            }
        }
        Some(Self {
            facts,
            receivers,
            members,
            subtypes: OnceCell::new(),
            implementing: OnceCell::new(),
            language,
            modules,
            by_path,
            by_line,
            known: RefCell::new(HashMap::new()),
        })
    }

    /// What `used` leads to, or `None` if the type of what it is used on can't be found out.
    pub(crate) fn resolve(&self, used: &Follow) -> Option<Vec<(NodeId, Confidence)>> {
        if let Some(module) = self.receivers.namespace(&used.of, &used.module) {
            let path = self.modules.locate(&used.module, &module, &used.member)?;
            let found = self.by_path.get(path.trim_start_matches("::"))?;
            return Some(vec![(found.id.clone(), Confidence::Exact)]);
        }
        let types: Vec<String> = used
            .types
            .iter()
            .map(|place| self.facts.real(place).to_string())
            .collect();
        let key = (used.of.clone(), used.module.clone(), types);
        let known = self.known.borrow().get(&key).cloned();
        let of = match known {
            Some(of) => of,
            None => {
                let of = self.receivers.follow(&key.0, &key.1, &key.2);
                self.known.borrow_mut().insert(key, of.clone());
                of
            }
        };
        self.receivers.start();
        let mut found = match (&used.of, &of) {
            (Value::Base, Type::All(extended)) => self.first_of(extended, used)?,
            _ => self.on(&of, used, 0)?,
        };
        if found.is_empty() {
            let every = self.own(&Type::every(), used).into_iter();
            found.extend(every.map(|n| (n.id.clone(), Confidence::Probable)));
        }
        let mut seen = HashSet::new();
        found.retain(|(id, _)| seen.insert(id.clone()));
        if used.of.is_supposed() {
            for (_, confidence) in &mut found {
                *confidence = confidence.weaker(Confidence::Probable);
            }
        }
        Some(found)
    }

    /// The member as the first of `extended` that has it. Nothing else runs instead of what
    /// `super` asks for.
    fn first_of(&self, extended: &[Type], used: &Follow) -> Option<Vec<(NodeId, Confidence)>> {
        let own = extended.iter().find_map(|of| match of {
            Type::Named { path, .. } => {
                Some(self.at(path, used)).filter(|members| !members.is_empty())
            }
            _ => None,
        });
        let is_known = !extended.is_empty() && !extended.contains(&Type::Unknown);
        let own = own.or(is_known.then(Vec::new))?;
        let confidence = graded(own.len());
        let found = own.into_iter().map(|n| (n.id.clone(), confidence));
        Some(found.collect())
    }

    fn on(&self, of: &Type, used: &Follow, depth: usize) -> Option<Vec<(NodeId, Confidence)>> {
        let (path, is_declared) = match of {
            Type::Unknown | Type::Parameter(_) => return None,
            // `Arc::new` is that of the `Arc`, and not of what is in it.
            Type::Itself(of) => return self.on(of, used, MAX_BEHIND),
            Type::Pointer(of) => return self.on(of, used, depth),
            Type::Tuple(_) | Type::Function(..) => return Some(Vec::new()),
            Type::All(all) => {
                let known: Vec<_> = all.iter().map(|of| self.on(of, used, depth)).collect();
                let is_known = known.iter().all(Option::is_some);
                let found: Vec<_> = known.into_iter().flatten().flatten().collect();
                return (is_known || !found.is_empty()).then_some(found);
            }
            Type::OneOf(all) => {
                let known: Vec<_> = all.iter().map(|of| self.on(of, used, depth)).collect();
                let is_known = known.iter().all(Option::is_some);
                let mut each: Vec<Vec<_>> = known.into_iter().flatten().collect();
                // One that has the member itself counts for more than one that only a subtype
                // of has it.
                let has_own = |found: &Vec<_>| found.iter().any(|(_, c)| *c == Confidence::Exact);
                let is_own = each.iter().any(has_own);
                each.retain(|found| !found.is_empty() && (!is_own || has_own(found)));
                if each.is_empty() && !is_known {
                    return None;
                }
                // If only one of them has such a member, it is that one.
                let is_one = each.len() == 1;
                let weaker = |(id, confidence): (NodeId, Confidence)| match is_one {
                    true => (id, confidence),
                    false => (id, confidence.weaker(Confidence::Probable)),
                };
                return Some(each.into_iter().flatten().map(weaker).collect());
            }
            Type::Named {
                path, is_declared, ..
            } => (path, *is_declared),
        };
        let extended = self.receivers.with_extended(of);
        let mut own = Vec::new();
        let mut implementing = Vec::new();
        for of in extended.iter() {
            if let Type::Named { path, .. } = of {
                implementing.extend(self.implementing(path, used));
                own = self.at(path, used);
            }
            if !own.is_empty() {
                break;
            }
        }
        // Every type of the project that is an `Iterable` says nothing about this one.
        let can_differ = is_declared && !CONSTRUCTORS.contains(&used.member.as_str());
        let instead = match can_differ {
            true => self.instead(path, used),
            false => Vec::new(),
        };
        let confidence = graded(own.len());
        let mut found: Vec<_> = own
            .into_iter()
            .map(|n| (n.id.clone(), confidence))
            .collect();
        found.extend(
            instead
                .into_iter()
                .chain(implementing)
                .map(|n| (n.id.clone(), Confidence::Probable)),
        );
        if found.is_empty() {
            let next = self.receivers.behind(of, &used.member, depth);
            if let Some(next) = next.filter(|_| depth < MAX_BEHIND) {
                let found = self.on(&next, used, depth + 1)?;
                if !path.is_empty() || !found.is_empty() {
                    let most = match path.is_empty() {
                        // It only has something of that type in it.
                        true => Confidence::Probable,
                        false => Confidence::Exact,
                    };
                    let weaker =
                        |(id, confidence): (NodeId, Confidence)| (id, confidence.weaker(most));
                    return Some(found.into_iter().map(weaker).collect());
                }
            }
            if used.is_called && self.receivers.is_unclear(of, &used.member) {
                return None;
            }
        }
        if found.is_empty() && extended.contains(&Type::Unknown) {
            return None;
        }
        Some(found)
    }

    /// The members that `of` has itself or from the nearest type it extends.
    fn own(&self, of: &Type, used: &Follow) -> Vec<&'g Node> {
        let extended = self.receivers.with_extended(of);
        let mut members = extended.iter().filter_map(|t| match t {
            Type::Named { path, .. } => Some(self.at(path, used)),
            _ => None,
        });
        members.find(|own| !own.is_empty()).unwrap_or_default()
    }

    /// The members of the type at `path` itself that can be meant.
    fn at(&self, path: &str, used: &Follow) -> Vec<&'g Node> {
        let path = path.trim_start_matches("::");
        let all = self.members.get(&(path, used.member.as_str()));
        let all: Vec<&Node> = all.into_iter().flatten().copied().collect();
        let is_value = |n: &&Node| matches!(n.kind, NodeKind::Field | NodeKind::Value);
        let (values, functions): (Vec<&Node>, Vec<&Node>) = all.iter().partition(|n| is_value(n));
        match (used.is_called, functions.is_empty(), values.is_empty()) {
            // In Rust `cart.total()` never calls what a field holds, and `cart.total` is never
            // a method.
            (true, true, _) | (false, _, true) if self.language == "rust" => Vec::new(),
            (true, false, _) | (false, _, true) => functions,
            _ => values,
        }
    }

    /// The functions that are this member of the type at `path` without being in it.
    fn implementing(&self, path: &str, used: &Follow) -> impl Iterator<Item = &'g Node> + '_ {
        let implementing = self.implementing.get_or_init(|| {
            let mut found: HashMap<String, Vec<&Node>> = HashMap::new();
            for (name, language, fact) in &self.facts.all {
                let Says::Implements(of, line) = &fact.says else {
                    continue;
                };
                let path = match fact.module.is_empty() {
                    true => name.to_string(),
                    false => format!("{}::{name}", fact.module),
                };
                let node = self.by_line.get(&(path.as_str(), *line));
                let Some(node) = node.filter(|_| *language == self.language) else {
                    continue;
                };
                let mut stack = vec![self.receivers.follow(of, &fact.module, &fact.types)];
                while let Some(of) = stack.pop() {
                    match of {
                        Type::Named { path, .. } => found.entry(path).or_default().push(node),
                        Type::All(all) | Type::OneOf(all) => stack.extend(all),
                        _ => {}
                    }
                }
            }
            found
        });
        let all = implementing.get(path).into_iter().flatten().copied();
        let name = used.member.clone();
        all.filter(move |n| n.qualified_path.rsplit("::").next() == Some(&name))
    }

    /// What may run instead: the members of the types extending the one at `path`.
    fn instead(&self, path: &str, used: &Follow) -> Vec<&'g Node> {
        let subtypes = self.subtypes.get_or_init(|| {
            let mut found: HashMap<String, Vec<String>> = HashMap::new();
            for (_, language, fact) in &self.facts.all {
                let (Says::Extends(_, extended), Some(own)) = (&fact.says, fact.types.first())
                else {
                    continue;
                };
                if *language != self.language {
                    continue;
                }
                for written in extended {
                    if let Type::Named { path, .. } = self.receivers.written_in(written, fact) {
                        found.entry(path).or_default().push(own.clone());
                    }
                }
            }
            found
        });
        let mut seen: HashSet<&str> = HashSet::from([path]);
        let mut stack = vec![path];
        let mut found = Vec::new();
        while let Some(path) = stack.pop() {
            for subtype in subtypes.get(path).into_iter().flatten() {
                if seen.insert(subtype) {
                    found.extend(self.at(subtype, used));
                    found.extend(self.implementing(subtype, used));
                    stack.push(subtype);
                }
            }
        }
        found
    }
}

fn graded(count: usize) -> Confidence {
    match count {
        1 => Confidence::Exact,
        _ => Confidence::Probable,
    }
}
