use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::adapter::{PackageDecl, RefDecl, RefTarget, EXTERNAL, IMPORTED};
use crate::graph::{Confidence, Edge, EdgeKind, NodeId, NodeKind, SymbolGraph};

/// How many declarations one expression's type is followed through before giving up: a
/// variable holding a function's result, of a type declared as another.
const MAX_STEPS: usize = 32;

/// A name of one package, for a language whose package is one directory: the directory's
/// module path, and the name with its type in front (`Store::Load`).
type Key = (String, String);

/// Resolves the references of a language that scopes by directory (Go), which its adapter
/// writes as `RefTarget::Module("store::*")`: a name some file right in `store` declares.
///
/// The adapter sees one file at a time, so it can't say what `store.Open("x").Load()` calls
/// when `Open` is declared in another. It writes the whole expression down instead, as
/// `Open().Load` in `store::*`, and every declaration's type as an `EdgeKind::HasType`
/// reference. This puts the two together. In such an expression:
///
/// - `Store{}` is a value of the type `Store`; `Store` alone names the type (or a function,
///   or a variable),
/// - `()` is the result of calling what is in front, `[]` an element of it, `.name` a member,
/// - `Open#1` stands for `Open` when the second of its results is meant,
/// - a `?` after a name says the project's own types were given to it, so that it may hand
///   one back even if it is itself from outside the project (`sync.OnceValue(open)`),
/// - `()` and `[]` at the start say it the other way round: `[]Store{}` holds `Store`s and
///   `()Store{}` returns one.
pub struct Directories<'g> {
    packages: Vec<(&'g str, &'g PackageDecl)>,
    /// Every directory holding a file of each language.
    directories: HashSet<(&'g str, String)>,
    /// The symbols of each language by name. A call only ever goes to its own language.
    nodes: HashMap<&'g str, HashMap<Key, Vec<NodeId>>>,
    /// The types and interfaces, and the language of each.
    types: HashMap<Key, &'g str>,
    /// What each name holds: a function its results, a variable or field its value, and a
    /// type what it takes members or elements from (the types it embeds, `[]Item{}`).
    holds: HashMap<Key, Vec<(String, String)>>,
    /// The methods satisfying each interface method in the interface's own directory.
    satisfying: HashMap<NodeId, Vec<NodeId>>,
    implementations: Vec<Edge>,
}

#[derive(Clone)]
struct Method {
    id: NodeId,
    signature: Option<String>,
    is_abstract: bool,
}

/// A type's methods by name.
type Methods = BTreeMap<String, Method>;

/// What an expression turned out to be.
#[derive(Debug, Clone)]
enum Held {
    Type {
        /// The `[]` and `()` still around the type.
        around: String,
        key: Key,
        /// Whether it is a value of the type rather than the type's own name, where `()`
        /// converts to it instead of calling it.
        is_value: bool,
    },
    /// Something from outside the project.
    External,
    /// The same, made to work with the project's own types, so what it hands back may be
    /// one: an `atomic.Pointer[Store]`.
    Container,
    Unknown,
}

/// What a reference leads to.
pub enum Resolved {
    /// These symbols, or none when it certainly leads out of the project.
    To(Vec<(NodeId, Confidence)>),
    /// The expression in front couldn't be followed: only the last name is left.
    ByName(RefDecl),
}

impl<'g> Directories<'g> {
    pub fn new(
        graph: &'g SymbolGraph,
        packages: &'g [(String, PackageDecl)],
        refs: &[RefDecl],
    ) -> Self {
        let mut found = Self {
            packages: packages.iter().map(|(l, p)| (l.as_str(), p)).collect(),
            directories: HashSet::new(),
            nodes: HashMap::new(),
            types: HashMap::new(),
            holds: HashMap::new(),
            satisfying: HashMap::new(),
            implementations: Vec::new(),
        };
        let facts: Vec<&RefDecl> = refs
            .iter()
            .filter(|r| {
                r.kind == EdgeKind::HasType
                    && !matches!(
                        r.to_target,
                        RefTarget::Declarations(_) | RefTarget::Visible(_) | RefTarget::Fact(_)
                    )
            })
            .collect();
        let any_interface = graph.nodes().any(|n| n.is_abstract);
        if facts.is_empty() && !any_interface && !refs.iter().any(Self::handles) {
            return found;
        }

        let mut nodes: Vec<_> = graph
            .nodes()
            .filter(|n| !matches!(n.kind, NodeKind::Contract(_)))
            .collect();
        nodes.sort_unstable_by(|a, b| (&a.file, a.line, &a.id.0).cmp(&(&b.file, b.line, &b.id.0)));
        for node in nodes {
            let segments: Vec<&str> = node.qualified_path.split("::").collect();
            let depth = node.file.matches('/').count();
            if segments.len() < depth + 2 {
                continue;
            }
            let directory = segments[..depth].join("::");
            let key = (directory.clone(), segments[depth + 1..].join("::"));
            if matches!(node.kind, NodeKind::Type | NodeKind::Trait) {
                found.types.insert(key.clone(), &node.language);
            }
            let nodes = found.nodes.entry(node.language.as_str()).or_default();
            nodes.entry(key).or_default().push(node.id.clone());
            found
                .directories
                .insert((node.language.as_str(), directory));
        }
        for fact in facts {
            let (Some(key), RefTarget::Module(module)) =
                (split_directory(&fact.from_qualified_path), &fact.to_target)
            else {
                continue;
            };
            let module = found.locate(&key.0, module);
            found
                .holds
                .entry(key)
                .or_default()
                .push((module, fact.to_name.clone()));
        }
        found.implementations = found.find_implementations(graph);
        let directory_of = |id: &NodeId| {
            let file = graph.node(id).map_or("", |n| n.file.as_str());
            file.rsplit_once('/').map_or("", |(directory, _)| directory)
        };
        for edge in &found.implementations {
            let generated = graph.node(&edge.from).is_some_and(|n| n.is_generated);
            if !generated && directory_of(&edge.from) == directory_of(&edge.to) {
                let methods = found.satisfying.entry(edge.to.clone()).or_default();
                methods.push(edge.from.clone());
            }
        }
        found
    }

    /// An `Implements` edge from every method of a type satisfying an interface to the
    /// spec it satisfies.
    pub fn implementations(&self) -> &[Edge] {
        &self.implementations
    }

    /// Structural satisfaction, the way Go decides it with no `implements` clause to read: a
    /// type implements an interface when it has every method the interface declares, each
    /// with the same signature. Nothing in the implementing type's source names the
    /// interface (an adapter package implementing a port usually doesn't), so this is the
    /// only evidence linking the two, and it's the same evidence the compiler uses, hence
    /// `Exact`.
    ///
    /// An interface whose method set isn't fully known (one with a signature that couldn't
    /// be read, or embedding an interface from outside the project) is skipped.
    fn find_implementations(&self, graph: &SymbolGraph) -> Vec<Edge> {
        let mut own: HashMap<Key, Methods> = HashMap::new();
        for (language, nodes) in &self.nodes {
            for ((directory, name), ids) in nodes {
                let Some((owner, member)) = name.rsplit_once("::") else {
                    continue;
                };
                let key = (directory.clone(), owner.to_string());
                if self.types.get(&key) != Some(language) {
                    continue;
                }
                for id in ids {
                    let method = graph.node(id).and_then(|n| Some((n, n.method.as_ref()?)));
                    if let Some((node, method)) = method {
                        own.entry(key.clone()).or_default().insert(
                            member.to_string(),
                            Method {
                                id: id.clone(),
                                signature: method.signature.clone(),
                                is_abstract: node.is_abstract,
                            },
                        );
                    }
                }
            }
        }

        let mut interfaces = Vec::new();
        // Types by each method name they have, so an interface is only compared with the
        // types sharing one of its method names rather than every type in the project.
        let mut by_method: HashMap<(&str, String), Vec<std::rc::Rc<Methods>>> = HashMap::new();
        for (key, language) in &self.types {
            let (methods, is_complete) = self.method_set(key, &own);
            // A struct embedding an interface has its methods without being one.
            let is_interface = own
                .get(key)
                .unwrap_or(&methods)
                .values()
                .all(|m| m.is_abstract);
            if is_interface {
                if is_complete && methods.values().all(|m| m.signature.is_some()) {
                    interfaces.push((*language, methods));
                }
                continue;
            }
            let methods = std::rc::Rc::new(methods);
            for name in methods.keys() {
                let sharing = by_method.entry((*language, name.clone())).or_default();
                sharing.push(methods.clone());
            }
        }

        let mut seen = HashSet::new();
        let mut edges = Vec::new();
        for (language, specs) in &interfaces {
            let Some(first) = specs.keys().min() else {
                continue;
            };
            let candidates = by_method.get(&(*language, first.clone()));
            for methods in candidates.into_iter().flatten() {
                let satisfies = specs.iter().all(|(name, spec)| {
                    methods
                        .get(name)
                        .is_some_and(|m| m.signature.is_some() && m.signature == spec.signature)
                });
                if !satisfies {
                    continue;
                }
                for (name, spec) in specs {
                    let method = &methods[name];
                    if method.is_abstract {
                        continue;
                    }
                    let method = &method.id;
                    if seen.insert((method.clone(), spec.id.clone())) {
                        edges.push(Edge {
                            from: method.clone(),
                            to: spec.id.clone(),
                            kind: EdgeKind::Implements,
                            confidence: Confidence::Exact,
                        });
                    }
                }
            }
        }
        edges.sort_unstable_by(|a, b| (&a.from.0, &a.to.0).cmp(&(&b.from.0, &b.to.0)));
        edges
    }

    /// Every method of a type, its own and those of the types it embeds, and whether that
    /// is certainly all of them.
    fn method_set(&self, key: &Key, own: &HashMap<Key, Methods>) -> (Methods, bool) {
        let mut methods = Methods::new();
        let mut is_complete = true;
        let mut seen = HashSet::from([key.clone()]);
        let mut queue = VecDeque::from([key.clone()]);
        while let Some(key) = queue.pop_front() {
            for (name, method) in own.get(&key).into_iter().flatten() {
                methods
                    .entry(name.clone())
                    .or_insert_with(|| method.clone());
            }
            for (module, text) in self.holds.get(&key).into_iter().flatten() {
                match self.follow(module, text, 0) {
                    Held::Type { around, key, .. } if around.is_empty() => {
                        if seen.insert(key.clone()) {
                            queue.push_back(key);
                        }
                    }
                    _ => is_complete = false,
                }
            }
        }
        (methods, is_complete)
    }

    fn nodes_at(&self, language: &str, key: &Key) -> Option<&Vec<NodeId>> {
        self.nodes.get(language)?.get(key)
    }

    /// Whether `r` is written the way this resolves.
    pub fn handles(r: &RefDecl) -> bool {
        matches!(&r.to_target, RefTarget::Module(m)
            if m.ends_with('*') || m.starts_with(IMPORTED))
    }

    /// Where a module really is for code in `directory`: an import by its full path becomes
    /// the directory it names, or `EXTERNAL`.
    fn locate(&self, directory: &str, module: &str) -> String {
        let Some(import) = module
            .strip_prefix(IMPORTED)
            .and_then(|m| m.strip_prefix("::"))
        else {
            return module.to_string();
        };
        let below = |path: &str, root: &str| -> Option<String> {
            let rest = path.strip_prefix(root)?;
            (rest.is_empty() || root.is_empty() || rest.starts_with("::"))
                .then(|| rest.trim_start_matches("::").to_string())
        };
        let named = self
            .packages
            .iter()
            .filter_map(|(_, p)| Some((p, below(import, &p.import_name)?)))
            .max_by_key(|(p, _)| p.import_name.len());
        if let Some((package, rest)) = named {
            return every_file_of(&join(&package.module_root, &rest));
        }
        if self
            .packages
            .iter()
            .any(|(_, p)| below(directory, &p.module_root).is_some())
        {
            return EXTERNAL.to_string();
        }
        // No manifest to say which imports are the project's: the directory sharing the most
        // of the path's end is the best there is.
        let wanted: Vec<&str> = import.split("::").collect();
        let shared = |candidate: &str| {
            candidate
                .rsplit("::")
                .zip(wanted.iter().rev())
                .take_while(|(a, b)| a == *b)
                .count()
        };
        let best = self.directories.iter().map(|(_, d)| shared(d)).max();
        let mut closest = self
            .directories
            .iter()
            .map(|(_, d)| d)
            .filter(|d| best.is_some_and(|best| best > 0 && shared(d) == best));
        match (closest.next(), closest.next()) {
            (None, _) => EXTERNAL.to_string(),
            (Some(only), None) => every_file_of(only),
            _ => wanted.last().copied().unwrap_or(import).to_string(),
        }
    }

    /// What `r`, made by code of `language` in the file `file`, leads to.
    pub fn resolve(&self, r: &RefDecl, language: &str, file: &str) -> Resolved {
        let RefTarget::Module(module) = &r.to_target else {
            return Resolved::ByName(r.clone());
        };
        let own = file.rsplit_once('/').map_or("", |(d, _)| d);
        let module = self.locate(&own.replace('/', "::"), module);
        if module == EXTERNAL && !r.to_name.contains('?') {
            return Resolved::To(Vec::new());
        }
        let member = r.to_name.rsplit_once('.');
        let Some(directory) = directory(&module) else {
            if module == EXTERNAL {
                return unfollowed(r);
            }
            // Several directories fit the import.
            return Resolved::ByName(match member {
                Some(_) => by_name(r),
                None => RefDecl {
                    to_target: RefTarget::Module(module),
                    ..r.clone()
                },
            });
        };
        let Some((receiver, member)) = member else {
            let key = (directory.to_string(), r.to_name.clone());
            let ids = self.nodes_at(language, &key).cloned().unwrap_or_default();
            return Resolved::To(graded(ids));
        };
        let key = match self.follow(&module, receiver, 0) {
            Held::Type { around, key, .. } if around.is_empty() => key,
            Held::External | Held::Container => return Resolved::To(Vec::new()),
            _ => return unfollowed(r),
        };
        let found = self.search(key, 0, |key| {
            let named = (key.0.clone(), format!("{}::{member}", key.1));
            match self.nodes_at(language, &named) {
                Some(ids) => Some(ids.clone()),
                // A function held in a field: what it is was decided elsewhere.
                None => self.holds.contains_key(&named).then(Vec::new),
            }
        });
        match found {
            Ok(ids) => Resolved::To(self.with_satisfying(ids)),
            Err(Held::External) => Resolved::To(Vec::new()),
            Err(_) => unfollowed(r),
        }
    }

    /// `ids`, and for an interface's method also the ones that run in its place, as far as
    /// the interface's own directory holds them.
    fn with_satisfying(&self, ids: Vec<NodeId>) -> Vec<(NodeId, Confidence)> {
        let satisfying: Vec<NodeId> = ids
            .iter()
            .filter_map(|id| self.satisfying.get(id))
            .flatten()
            .cloned()
            .collect();
        let mut found = graded(ids);
        found.extend(graded(satisfying));
        found
    }

    /// The first of `key`'s type and the types it embeds, nearest first, that `find` finds
    /// something for. An error says whether the rest of them is outside the project.
    fn search<T>(
        &self,
        key: Key,
        steps: usize,
        find: impl Fn(&Key) -> Option<T>,
    ) -> Result<T, Held> {
        let mut seen: HashSet<Key> = HashSet::from([key.clone()]);
        let mut queue = VecDeque::from([key]);
        let mut missing = Held::Unknown;
        while let Some(key) = queue.pop_front() {
            if let Some(found) = find(&key) {
                return Ok(found);
            }
            for (module, text) in self.holds.get(&key).into_iter().flatten() {
                match self.follow(module, text, steps + 1) {
                    Held::Type { around, key, .. } if around.is_empty() => {
                        if seen.insert(key.clone()) {
                            queue.push_back(key);
                        }
                    }
                    Held::External | Held::Container => missing = Held::External,
                    _ => {}
                }
            }
        }
        Err(missing)
    }

    /// The type of the expression `text` in `module`.
    fn follow(&self, module: &str, text: &str, steps: usize) -> Held {
        if module == EXTERNAL {
            return match text.contains('?') {
                true if text.ends_with("{}") => Held::Container,
                true => Held::Unknown,
                false => Held::External,
            };
        }
        let Some(directory) = directory(module).filter(|_| steps < MAX_STEPS) else {
            return Held::Unknown;
        };
        let inner = text.trim_start_matches(['[', ']', '(', ')']);
        let (outside, inner) = text.split_at(text.len() - inner.len());
        let end = inner.find(['.', '[', '(', '{']).unwrap_or(inner.len());
        let (head, mut rest) = inner.split_at(end);
        let head = head.trim_end_matches('?');

        let key = (directory.to_string(), head.to_string());
        let mut held = if self.types.contains_key(&key) {
            Held::Type {
                around: String::new(),
                key,
                is_value: false,
            }
        } else {
            self.held_by(&key, steps)
        };
        while !rest.is_empty() {
            let (around, key, is_value) = match held {
                Held::Type {
                    around,
                    key,
                    is_value,
                } => (around, key, is_value),
                Held::Container => return Held::Unknown,
                other => return other,
            };
            let step = match rest.strip_prefix('.') {
                Some(name) => 1 + name.find(['.', '[', '(', '{']).unwrap_or(name.len()),
                None => 2,
            };
            let (operation, after) = rest.split_at(step.min(rest.len()));
            rest = after;
            held = if let Some(name) = operation.strip_prefix('.') {
                if !around.is_empty() {
                    return Held::Unknown;
                }
                let member = |key: &Key| {
                    let named = (key.0.clone(), format!("{}::{name}", key.1));
                    self.holds
                        .contains_key(&named)
                        .then(|| self.held_by(&named, steps))
                };
                self.search(key, steps, member).unwrap_or_else(|held| held)
            } else if operation == "{}" || (around.is_empty() && !is_value) {
                Held::Type {
                    around,
                    key,
                    is_value: true,
                }
            } else if let Some(around) = around.strip_prefix(operation) {
                Held::Type {
                    around: around.to_string(),
                    key,
                    is_value: true,
                }
            } else if around.is_empty() {
                self.inside(&key, operation, steps)
            } else {
                Held::Unknown
            };
        }
        match held {
            Held::Type {
                around,
                key,
                is_value,
            } => Held::Type {
                around: format!("{outside}{around}"),
                key,
                is_value,
            },
            other => other,
        }
    }

    fn held_by(&self, key: &Key, steps: usize) -> Held {
        match self.holds.get(key).and_then(|held| held.first()) {
            Some((module, text)) => self.follow(module, text, steps + 1),
            None => Held::Unknown,
        }
    }

    /// An element (`[]`) or the result (`()`) of a value whose type is declared as a
    /// collection or a function: `type Routes []Route`.
    fn inside(&self, key: &Key, operation: &str, steps: usize) -> Held {
        for (module, text) in self.holds.get(key).into_iter().flatten() {
            match self.follow(module, text, steps + 1) {
                Held::Type { around, key, .. } if around.starts_with(operation) => {
                    return Held::Type {
                        around: around[operation.len()..].to_string(),
                        key,
                        is_value: true,
                    }
                }
                Held::External => return Held::External,
                _ => {}
            }
        }
        Held::Unknown
    }
}

/// One symbol is certain. Several under one name are the same function for different
/// builds.
fn graded(ids: Vec<NodeId>) -> Vec<(NodeId, Confidence)> {
    let confidence = if ids.len() == 1 {
        Confidence::Exact
    } else {
        Confidence::Probable
    };
    ids.into_iter().map(|id| (id, confidence)).collect()
}

/// A call whose receiver can't be followed may still go to a method of that name. A member
/// that is only mentioned is far more likely some field.
fn unfollowed(r: &RefDecl) -> Resolved {
    if r.kind == EdgeKind::Calls {
        Resolved::ByName(by_name(r))
    } else {
        Resolved::To(Vec::new())
    }
}

fn by_name(r: &RefDecl) -> RefDecl {
    let name = r.to_name.rsplit('.').next().unwrap_or(&r.to_name);
    RefDecl {
        to_name: name.to_string(),
        to_target: RefTarget::Opaque,
        ..r.clone()
    }
}

/// The directory of a module written `store::*`.
fn directory(module: &str) -> Option<&str> {
    let directory = module.strip_suffix('*')?;
    Some(directory.strip_suffix("::").unwrap_or(directory))
}

/// Splits `store::*::Store::Log` into the directory and the name.
fn split_directory(path: &str) -> Option<Key> {
    let (directory, name) = match path.strip_prefix("*::") {
        Some(name) => ("", name),
        None => path.split_once("::*::")?,
    };
    Some((directory.to_string(), name.to_string()))
}

fn every_file_of(directory: &str) -> String {
    join(directory, "*")
}

fn join(path: &str, rest: &str) -> String {
    match (path.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (_, true) => path.to_string(),
        _ => format!("{path}::{rest}"),
    }
}
