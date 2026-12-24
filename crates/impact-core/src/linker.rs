use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::adapter::{
    ContractRef, ContractRole, PackageDecl, RefDecl, RefTarget, EXTERNAL, MODULE_SCOPE,
};
use crate::directories::{Directories, Resolved};
use crate::followed::{Facts, Followed};
use crate::graph::{Confidence, Edge, EdgeKind, Node, NodeId, NodeKind, SymbolGraph};
use crate::receivers::{Modules, Says};
use crate::typed::Typed;
use crate::visible::Visible;

/// Resolves a name (however precisely an adapter or a user could state it) against a
/// graph's `Function`, `Field` (used for enum variants — see `impact-lang-rust`), and
/// `Contract` nodes, in three tiers of decreasing precision:
///
/// 1. **Exact qualified path** — always unambiguous, `Confidence::Exact`.
/// 2. **Last two path segments** (`"PaymentStatus::Failed"`) — for references that name
///    an enclosing scope but not the full module path, like a match arm's pattern or a
///    `--change` argument typed by a user who doesn't know (or care about) the module.
///    Unambiguous unless two different types in the project share both a name and a
///    same-named member.
/// 3. **Short name only** (the last segment) — a bare call-site name (`validate()`,
///    `self.charge()`) with no scope information at all. The least precise tier: any
///    number of same-named functions across the project all match, `Confidence::Heuristic`
///    when there's more than one.
///
/// This structural resolution is deliberately not semantic (no type-checking), so it can
/// over-match — see the module doc on `link` for why that's the right tradeoff here.
///
/// These three tiers answer the question a *user* asks (`--change "remove
/// PaymentService::charge"`), where the name typed is the whole of the evidence. A *call
/// site* carries more than its name — which module an import bound it to, whether the
/// receiver's type was knowable — so references resolve through `resolve_ref` instead,
/// which uses that evidence first and only falls back to these tiers.
pub struct Resolver<'g> {
    by_qualified_path: HashMap<&'g str, NodeId>,
    /// The functions sharing one path but for the `[..]` telling them apart (see
    /// `without_variant`), by the path they share.
    variants: HashMap<&'g str, Vec<NodeId>>,
    /// The fields that only hold a value (`NodeKind::Value`), by their own name. None of
    /// the other maps has them.
    held: HashMap<&'g str, Vec<(&'g str, NodeId)>>,
    /// The parameter type of each function that has others beside it which differ only in
    /// that (see `SymbolDecl::method`), for `for_argument`.
    parameters: HashMap<NodeId, &'g str>,
    by_last_two_segments: HashMap<String, Vec<NodeId>>,
    by_short_name: HashMap<&'g str, Vec<Candidate<'g>>>,
    /// Every type and trait, by qualified path — what tells a method from a free function.
    types: HashSet<&'g str>,
    paths: HashMap<NodeId, &'g str>,
    /// Nodes an adapter marked `is_generated` (see `SymbolDecl::is_generated`) — consulted
    /// only by `in_module`, to keep a generated mock sitting beside its real
    /// implementation from diluting the real one's confidence on a package-scoped call.
    /// The plain short-name/last-two-segment tiers above are deliberately left alone:
    /// they're already the weakest evidence this resolver produces, and a `--change`
    /// target or a same-file call precisely naming a generated symbol should still find
    /// it.
    generated: std::collections::HashSet<NodeId>,
    /// Nodes an adapter marked `is_abstract` (see `SymbolDecl::is_abstract`) — consulted
    /// only by `in_module`, for the same reason as `generated`: an interface's method
    /// spec sitting in the same package as the method implementing it.
    abstract_: std::collections::HashSet<NodeId>,
    /// `(qualified_path, id)` for every node an adapter marked `is_default_export` (see
    /// `SymbolDecl::is_default_export`) — consulted only by `in_module_default`. Kept as
    /// a plain list rather than keyed by name: there's normally exactly one per module,
    /// so a name-keyed map would buy nothing a linear segment-containment scan doesn't
    /// already give `in_module` itself.
    default_exports: Vec<(&'g str, NodeId)>,
    /// Every module-scope node (see `MODULE_SCOPE`), keyed by each segment of its path —
    /// consulted only by `module_scope`. There's one per file, all sharing the short name
    /// `<module>`, so resolving an import through `in_module`'s short-name bucket scanned
    /// every file in the project once per import, which doubled a 2,700-file app's index
    /// time. Keying by segment narrows that scan to the files whose path shares the
    /// import's last segment.
    module_scopes_by_segment: HashMap<&'g str, Vec<(Vec<&'g str>, NodeId)>>,
    /// Re-exports (see `Reexports`) and class bases the adapters reported — consulted by
    /// `resolve_ref` when a module or a type holds no symbol of the requested name itself.
    evidence: Evidence,
    /// The types directly extending each type — `Evidence::bases` resolved and turned
    /// around, built on first use because resolving a base needs the finished resolver.
    subtypes: std::cell::OnceCell<HashMap<NodeId, Vec<NodeId>>>,
}

/// One symbol sharing a short name with others.
struct Candidate<'g> {
    path: &'g str,
    segments: Vec<&'g str>,
    id: NodeId,
    kind: NodeKind,
}

/// One `export { name } from './origin'` / `export * from './origin'` in a barrel file.
#[derive(Debug)]
struct Reexport {
    /// The barrel's own module path, without the trailing `<module>`.
    barrel: Vec<String>,
    /// The name the barrel exports, or `*` for every name `module` exports.
    name: String,
    /// What `module` calls it: the same as `name` unless the barrel renames it, `None` for
    /// `*` (whatever was asked for). `default` means the module's default export, and `*`
    /// the module itself (`export * as core from './core'`, `pub use grep_printer as
    /// printer`): `name` is a namespace holding everything `module` does.
    origin: Option<String>,
    /// The module the name is re-exported from.
    module: String,
}

/// What each class extends, by the class's own qualified path: the base's name, and where
/// the class's file says that name comes from (see `EdgeKind::Extends`).
type Bases = HashMap<String, Vec<(String, RefTarget)>>;

fn bases_from_refs(refs: &[RefDecl]) -> Bases {
    let mut bases = Bases::new();
    for r in refs.iter().filter(|r| r.kind == EdgeKind::Extends) {
        bases
            .entry(r.from_qualified_path.clone())
            .or_default()
            .push((r.to_name.clone(), r.to_target.clone()));
    }
    bases
}

/// What the linker learned from the whole project's references before resolving any of
/// them, shared by every scope's resolver.
#[derive(Default, Clone)]
struct Evidence {
    reexports: Rc<Reexports>,
    bases: Rc<Bases>,
}

/// What an adapter calls the crate root when a file's path alone doesn't show where the
/// crate starts (see `Resolver::at_crate_root`).
const UNKNOWN_CRATE_ROOT: &str = "crate";

/// How many re-exports one name is followed through before giving up. Real chains are a
/// handful long.
const MAX_REEXPORT_STEPS: usize = 32;

/// The method names that build an instance. A class that declares none still has one, so a
/// construction that finds none is not a call to some other class's.
pub(crate) const CONSTRUCTORS: &[&str] = &["constructor", "__init__"];

/// The re-exports found among a project's references, indexed by each segment of the
/// barrel's path so an import's lookup only scans barrels that could be its target.
///
/// An adapter reports a re-export as an `Imports` reference from the barrel's module scope
/// whose `to_name` is the re-exported name (`*` for a star export, `origin as exported`
/// for a renamed one) rather than `MODULE_SCOPE`; the ordinary import reference every file gets is the one that names the
/// module scope itself.
#[derive(Debug, Default)]
struct Reexports {
    all: Vec<Reexport>,
    by_segment: HashMap<String, Vec<usize>>,
}

/// A module and a name in it.
type Passed = (String, String);

impl Reexports {
    /// `locate` says where a module named in the barrel at `file`'s module path really
    /// lives, for a re-export of another package (see `Packages::rewrite`).
    fn from_refs(refs: &[RefDecl], locate: impl Fn(&str, &RefDecl) -> Option<String>) -> Self {
        let mut found = Self::default();
        for r in refs {
            let RefTarget::Module(module) = &r.to_target else {
                continue;
            };
            if r.kind != EdgeKind::Imports || r.to_name == MODULE_SCOPE {
                continue;
            }
            let Some(owner) = r
                .from_qualified_path
                .strip_suffix(MODULE_SCOPE)
                .map(|p| p.trim_end_matches("::"))
            else {
                continue;
            };
            let barrel: Vec<String> = owner
                .split("::")
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            let index = found.all.len();
            for segment in &barrel {
                found
                    .by_segment
                    .entry(segment.clone())
                    .or_default()
                    .push(index);
            }
            let (name, origin) = match r.to_name.split_once(" as ") {
                Some((origin, exported)) => (exported, Some(origin)),
                None if r.to_name == "*" => ("*", None),
                None => (r.to_name.as_str(), Some(r.to_name.as_str())),
            };
            found.all.push(Reexport {
                barrel,
                name: name.to_string(),
                origin: origin.map(str::to_string),
                module: locate(owner, r).unwrap_or_else(|| module.clone()),
            });
        }
        found
    }

    /// Whether the file `module` names (or its `index`) re-exports anything.
    fn has_barrel(&self, module: &str) -> bool {
        let wanted: Vec<&str> = module.split("::").filter(|s| !s.is_empty()).collect();
        wanted
            .last()
            .and_then(|last| self.by_segment.get(*last))
            .is_some_and(|found| {
                found
                    .iter()
                    .any(|&i| is_barrel_of(&self.all[i].barrel, &wanted))
            })
    }

    /// What the file that an import of `module` loads passes on under `name`, or may pass on
    /// among everything of another module.
    fn passed_on(&self, module: &str, name: &str) -> Vec<&Reexport> {
        let wanted: Vec<&str> = module.split("::").filter(|s| !s.is_empty()).collect();
        let Some(candidates) = wanted.last().and_then(|last| self.by_segment.get(*last)) else {
            return Vec::new();
        };
        // A barrel indexed under exactly `module` is the one the import loads; failing
        // that, the same segment containment `module_scope` uses (`./lib` meaning
        // `lib/index.ts`).
        let matching = candidates.iter().map(|&i| &self.all[i]);
        let matching = matching.filter(|r| r.name == name || (r.name == "*" && name != "default"));
        let (exact, others): (Vec<&Reexport>, Vec<&Reexport>) =
            matching.partition(|r| is_barrel_of(&r.barrel, &wanted));
        if !exact.is_empty() {
            return exact;
        }
        let contains = |r: &&Reexport| {
            let segments: Vec<&str> = r.barrel.iter().map(String::as_str).collect();
            contains_run(&segments, &wanted)
        };
        others.into_iter().filter(contains).collect()
    }

    /// The module that `name` of `module` stands for, through barrels of barrels.
    fn namespace_of(&self, module: &str, name: &str, seen: &mut Vec<Passed>) -> Option<String> {
        let key = (module.to_string(), name.to_string());
        if seen.len() >= MAX_REEXPORT_STEPS || seen.contains(&key) {
            return None;
        }
        seen.push(key);
        self.passed_on(module, name)
            .into_iter()
            .find_map(|r| match r.origin.as_deref() {
                Some("*") => Some(r.module.clone()),
                origin => self.namespace_of(&r.module, origin.unwrap_or(name), seen),
            })
    }

    /// The module `barrel` exposes as the namespace `name`.
    fn namespace(&self, barrel: &[&str], name: &str) -> Option<&str> {
        self.by_segment
            .get(*barrel.last()?)?
            .iter()
            .map(|&i| &self.all[i])
            .find(|r| {
                r.name == name
                    && r.origin.as_deref() == Some("*")
                    && is_barrel_of(&r.barrel, barrel)
            })
            .map(|r| r.module.as_str())
    }

    /// Whether the file `module` names exports some other symbol under `name`
    /// (`export { other as name }`, with or without `from`).
    fn renames(&self, module: &str, name: &str) -> bool {
        let wanted: Vec<&str> = module.split("::").filter(|s| !s.is_empty()).collect();
        let Some(candidates) = wanted.last().and_then(|last| self.by_segment.get(*last)) else {
            return false;
        };
        candidates.iter().map(|&i| &self.all[i]).any(|r| {
            r.name == name
                && r.origin
                    .as_deref()
                    .is_some_and(|origin| origin != name && origin != "*")
                && r.barrel
                    .iter()
                    .map(String::as_str)
                    .eq(wanted.iter().copied())
        })
    }
}

impl<'g> Resolver<'g> {
    pub fn build(graph: &'g SymbolGraph) -> Self {
        Self::build_where(graph, Default::default(), |_| true)
    }

    /// A resolver over only the nodes `keep` admits — see `link`, which uses this to keep
    /// a call site from resolving into a different language than the one it was written in.
    fn build_where(
        graph: &'g SymbolGraph,
        evidence: Evidence,
        keep: impl Fn(&Node) -> bool,
    ) -> Self {
        let mut by_qualified_path = HashMap::new();
        let mut variants: HashMap<&str, Vec<NodeId>> = HashMap::new();
        let mut held: HashMap<&str, Vec<(&str, NodeId)>> = HashMap::new();
        let mut parameters = HashMap::new();
        let mut by_last_two_segments: HashMap<String, Vec<NodeId>> = HashMap::new();
        let mut by_short_name: HashMap<&str, Vec<Candidate>> = HashMap::new();
        let mut types = HashSet::new();
        let mut paths = HashMap::new();
        let mut generated = std::collections::HashSet::new();
        let mut abstract_ = std::collections::HashSet::new();
        let mut default_exports = Vec::new();
        let mut module_scopes_by_segment: HashMap<&str, Vec<(Vec<&str>, NodeId)>> = HashMap::new();

        // The graph holds its nodes in no particular order. Which of two symbols sharing a
        // path is found under it must not change from one run to the next.
        let mut nodes: Vec<&Node> = graph.nodes().filter(|n| keep(n)).collect();
        nodes.sort_unstable_by(|a, b| {
            (&a.file, a.line, &a.qualified_path, &a.id.0).cmp(&(
                &b.file,
                b.line,
                &b.qualified_path,
                &b.id.0,
            ))
        });
        for node in nodes {
            if node.kind == NodeKind::Value {
                let path = node.qualified_path.as_str();
                let name = path.rsplit("::").next().unwrap_or(path);
                held.entry(name).or_default().push((path, node.id.clone()));
                continue;
            }
            if matches!(node.kind, NodeKind::Module) {
                let segments: Vec<&str> = node.qualified_path.split("::").collect();
                for segment in segments.iter().copied() {
                    module_scopes_by_segment
                        .entry(segment)
                        .or_default()
                        .push((segments.clone(), node.id.clone()));
                }
            }
            if node.is_generated {
                generated.insert(node.id.clone());
            }
            if node.is_abstract {
                abstract_.insert(node.id.clone());
            }
            if node.is_default_export {
                default_exports.push((node.qualified_path.as_str(), node.id.clone()));
            }
            // Every kind is resolvable — including `Type`, so "remove PaymentService" and
            // `RemoveField`'s type-path fallback (see `ChangeSpec`) have something to
            // resolve against, not just functions. A `Module` node is always a file's
            // module scope (see `MODULE_SCOPE`), whose `<module>` last segment no call
            // site's name can match, so only a reference aimed at it on purpose — a
            // top-level call's `from`, an import — ever resolves to one.
            by_qualified_path.insert(node.qualified_path.as_str(), node.id.clone());
            paths.insert(node.id.clone(), node.qualified_path.as_str());

            let path = match &node.method {
                Some(_) => without_variant(&node.qualified_path),
                None => &node.qualified_path,
            };
            if path != node.qualified_path {
                variants.entry(path).or_default().push(node.id.clone());
            }
            if let Some(parameter) = node.method.as_ref().and_then(|m| m.signature.as_deref()) {
                parameters.insert(node.id.clone(), parameter);
            }
            let segments: Vec<&str> = path.split("::").collect();
            if segments.len() >= 2 {
                let last_two = segments[segments.len() - 2..].join("::");
                by_last_two_segments
                    .entry(last_two)
                    .or_default()
                    .push(node.id.clone());
            }

            let short_name = segments.last().copied().unwrap_or(path);
            by_short_name
                .entry(short_name)
                .or_default()
                .push(Candidate {
                    path: node.qualified_path.as_str(),
                    segments,
                    id: node.id.clone(),
                    kind: node.kind,
                });
            if matches!(node.kind, NodeKind::Type | NodeKind::Trait) {
                types.insert(node.qualified_path.as_str());
            }
        }

        Self {
            by_qualified_path,
            variants,
            held,
            parameters,
            by_last_two_segments,
            by_short_name,
            types,
            paths,
            generated,
            abstract_,
            default_exports,
            module_scopes_by_segment,
            evidence,
            subtypes: std::cell::OnceCell::new(),
        }
    }

    pub fn resolve(&self, name: &str) -> Option<(Vec<NodeId>, Confidence)> {
        if let Some(id) = self.by_qualified_path.get(name) {
            return Some((vec![id.clone()], Confidence::Exact));
        }
        if let Some(ids) = self.variants.get(name) {
            return Some((ids.clone(), self.name_confidence(ids)));
        }
        if let Some(ids) = self.by_last_two_segments.get(name) {
            return Some((ids.clone(), self.name_confidence(ids)));
        }
        let matches = self.by_short_name.get(name)?;
        let ids: Vec<NodeId> = matches.iter().map(|c| c.id.clone()).collect();
        let confidence = self.name_confidence(&ids);
        Some((ids, confidence))
    }

    /// The fields that only hold a value which a user can mean by `path`: `User::email`, or
    /// just `email`.
    pub fn values(&self, path: &str) -> Option<Vec<NodeId>> {
        let segments: Vec<&str> = path.split("::").collect();
        let named = self.held.get(segments.last()?)?;
        let ids = |wanted: &dyn Fn(&str) -> bool| -> Vec<NodeId> {
            let found = named.iter().filter(|(path, _)| wanted(path));
            found.map(|(_, id)| id.clone()).collect()
        };
        let exactly = ids(&|p| p == path);
        let found = match exactly.is_empty() && segments.len() <= 2 {
            true => ids(&|p| p.split("::").collect::<Vec<_>>().ends_with(&segments)),
            false => exactly,
        };
        (!found.is_empty()).then_some(found)
    }

    /// The field `name` of the type a user calls `type_path`, if it is indexed.
    pub fn field(&self, type_path: &str, name: &str) -> Option<Vec<NodeId>> {
        let owner = type_path.rsplit("::").next().unwrap_or(type_path);
        let is_known = self.types.contains(type_path);
        let runs_code = |path: &str| -> Vec<NodeId> {
            let named = self.by_short_name.get(name).into_iter().flatten();
            let fields = named.filter(|c| c.kind == NodeKind::Field);
            let wanted: Vec<&str> = path.split("::").collect();
            let found = fields.filter(|c| c.segments.ends_with(&wanted));
            found.map(|c| c.id.clone()).collect()
        };
        // Swift can declare a property away from its type, in a file with another path.
        let mut paths = vec![format!("{type_path}::{name}")];
        if is_known {
            paths.push(format!("{owner}::{name}"));
        }
        paths.into_iter().find_map(|path| {
            let mut found = self.values(&path).unwrap_or_default();
            found.extend(runs_code(&path));
            (!found.is_empty()).then_some(found)
        })
    }

    /// How sure a match by name alone is: `Exact` for one symbol, `Probable` for several
    /// that are one path's variants, `Heuristic` for unrelated ones.
    fn name_confidence(&self, ids: &[NodeId]) -> Confidence {
        let of_one_path = || {
            ids.first()
                .and_then(|id| self.variants.get(without_variant(self.path_of(id)?)))
                .is_some_and(|variants| ids.iter().all(|id| variants.contains(id)))
        };
        if ids.len() == 1 {
            Confidence::Exact
        } else if of_one_path() {
            Confidence::Probable
        } else {
            Confidence::Heuristic
        }
    }

    /// Every symbol at exactly `path`: the one, or each of its variants.
    fn at_path(&self, path: &str) -> Vec<NodeId> {
        match self.by_qualified_path.get(path) {
            Some(id) => vec![id.clone()],
            None => self.variants.get(path).cloned().unwrap_or_default(),
        }
    }

    /// Which of `ids` a call passing an `argument` of a known type (`None` when the call
    /// doesn't say) runs, and how sure that is.
    ///
    /// Only functions that take one of several types depending on the `impl` state a
    /// parameter. A call whose argument matches none of them may still convert on the way
    /// in, or reach an `impl` that couldn't be read, so it stays tied to them, less surely.
    fn for_argument(&self, ids: Vec<NodeId>, argument: Option<&str>) -> (Vec<NodeId>, Confidence) {
        let graded = |ids: Vec<NodeId>| {
            let confidence = if ids.len() == 1 {
                Confidence::Exact
            } else {
                Confidence::Probable
            };
            (ids, confidence)
        };
        let Some(argument) = argument else {
            return graded(ids);
        };
        let parameter = |id: &NodeId| self.parameters.get(id).copied();
        let pick = |wanted: &dyn Fn(Option<&str>) -> bool| -> Vec<NodeId> {
            ids.iter()
                .filter(|id| wanted(parameter(id)))
                .cloned()
                .collect()
        };
        // `Items::new()` says `Items` without saying what of.
        let taking_it =
            pick(&|p| p.is_some_and(|p| p == argument || p.split('<').next() == Some(argument)));
        if !taking_it.is_empty() {
            return graded(taking_it);
        }
        // `&String` where a `&str` is wanted: a reference converts to another one.
        let may_take_it =
            pick(&|p| p.is_none_or(|p| p.starts_with('&') && argument.starts_with('&')));
        if !may_take_it.is_empty() {
            return graded(may_take_it);
        }
        (ids, Confidence::Probable)
    }

    /// Resolves one call site, using whatever the adapter could work out about it (see
    /// `RefTarget`) before falling back to the structural tiers above.
    ///
    /// The rule that matters: a bare name is never enough for `Exact`. Matching exactly
    /// one symbol project-wide says the *name* is unique, not that the call goes there —
    /// `words.len()` matches a lone `Counter::len` while actually calling `Vec::len` from
    /// the standard library, and `x.prune()` matches an unrelated module's `prune`. Only
    /// an import (or a same-file declaration) is real evidence of where a name points, so
    /// only `Module` can produce `Exact`.
    pub fn resolve_ref(&self, r: &RefDecl) -> Option<(Vec<NodeId>, Confidence)> {
        match &r.to_target {
            RefTarget::Module(module) => self.resolve_in_module(r, module),
            // A default import's local name carries no information about what the target
            // is actually called there (unlike `Module`, where the name is an import or
            // same-file declaration the file itself wrote) — so this ignores `r.to_name`
            // entirely and matches on `is_default_export` instead.
            RefTarget::ModuleDefault(module) => {
                let mut ids = self.in_module_default(module);
                if ids.is_empty() {
                    ids = self.in_module_via_reexports(module, "default", &mut Vec::new());
                }
                if ids.is_empty() {
                    return None;
                }
                let confidence = if ids.len() == 1 {
                    Confidence::Exact
                } else {
                    Confidence::Probable
                };
                Some((ids, confidence))
            }
            RefTarget::Opaque => {
                let (ids, confidence) = self.resolve(&r.to_name)?;
                Some((ids, confidence.weaker(Confidence::Probable)))
            }
            RefTarget::Builtin => {
                let (ids, _) = self.resolve(&r.to_name)?;
                Some((ids, Confidence::Heuristic))
            }
            RefTarget::Member | RefTarget::Property => {
                let ids: Vec<NodeId> = self
                    .by_short_name
                    .get(r.to_name.as_str())?
                    .iter()
                    .filter(|c| c.kind == NodeKind::Field && self.is_member(c))
                    .map(|c| c.id.clone())
                    .collect();
                match ids.len() {
                    0 => None,
                    1 if r.to_target == RefTarget::Member => Some((ids, Confidence::Probable)),
                    _ => Some((ids, Confidence::Heuristic)),
                }
            }
            RefTarget::Unscoped => self.resolve(&r.to_name),
            // `Typed` has the first two, `Visible` the others.
            RefTarget::Expression(_)
            | RefTarget::Declarations(_)
            | RefTarget::Visible(_)
            | RefTarget::Follow(_)
            | RefTarget::Fact(_) => None,
        }
    }

    /// `resolve_ref` for a name the adapter tied to a module.
    ///
    /// A name found nowhere under its module is one the import brought in from outside this
    /// project (a dependency, a standard-library module). Dropping the edge is right:
    /// inventing a same-named local match is exactly the false positive this avoids.
    fn resolve_in_module(&self, r: &RefDecl, module: &str) -> Option<(Vec<NodeId>, Confidence)> {
        let rooted = match module.strip_prefix(UNKNOWN_CRATE_ROOT) {
            Some(rest) if rest.is_empty() || rest.starts_with("::") => {
                Some(self.at_crate_root(&r.from_qualified_path, &r.to_name, rest)?)
            }
            _ => None,
        };
        let module = rooted.as_deref().unwrap_or(module);
        let (to_name, argument) = split_argument(&r.to_name);
        let (name, free_only) = match to_name.strip_prefix("::") {
            Some(name) => (name, true),
            None => (to_name, false),
        };
        // An empty module is the project root as its own scope, which carries no more
        // information than the name itself — resolve it structurally.
        if module.is_empty() && !name.contains("::") {
            return self.resolve(name);
        }
        let graded = |ids: Vec<NodeId>| Some(self.for_argument(ids, argument));
        let from = r.from_qualified_path.as_str();
        let ids = self.under_module(from, module, name);
        if free_only {
            let free = self.without_members(&ids);
            if !free.is_empty() {
                return graded(free);
            }
        }
        if !ids.is_empty() {
            return graded(ids);
        }

        let (owner, member) = name.rsplit_once("::")?;
        let owners = self.under_module(from, module, owner);
        let inherited = self.inherited(&owners, member);
        if !inherited.is_empty() {
            return graded(inherited);
        }
        if CONSTRUCTORS.contains(&member) {
            return None;
        }
        // The type is this project's but declares its members somewhere else: a Rust
        // `impl` in another module than the type.
        // Or it isn't this project's at all, and the project adds the method to it (an
        // extension trait's `impl RequestExt for http::Request`), which nothing but the
        // type's name says.
        let type_name = owner.rsplit("::").next().unwrap_or(owner);
        if let Some(ids) = self
            .by_last_two_segments
            .get(&format!("{type_name}::{member}"))
        {
            let confidence = match ids.len() {
                1 if !owners.is_empty() => Confidence::Probable,
                _ => Confidence::Heuristic,
            };
            return Some((ids.clone(), confidence));
        }
        // The type has no such member that can be seen: an alias of another type, a trait's
        // provided method, a wrapper's own (`self.items.push()` on a `Vec<Item>`). Only
        // the name is left, and only the module to look in.
        let ids = self.under_module(from, module, member);
        if !ids.is_empty() {
            return Some((ids, Confidence::Heuristic));
        }
        // An imported value rather than a type (`current_app.ensure_sync()`): it is this
        // project's, but what it holds isn't stated where it was imported from.
        let is_value = !owners.is_empty() && !self.any_type(&owners);
        let candidates = self.by_short_name.get(member).filter(|_| is_value)?;
        Some((
            candidates.iter().map(|c| c.id.clone()).collect(),
            Confidence::Heuristic,
        ))
    }

    /// The path of what the code at `from` means by `name` of `module`, if it is one thing.
    fn locate(&self, from: &str, module: &str, name: &str) -> Option<&'g str> {
        let rooted = match module.strip_prefix(UNKNOWN_CRATE_ROOT) {
            Some(rest) if rest.is_empty() || rest.starts_with("::") => {
                Some(self.at_crate_root(from, name, rest)?)
            }
            _ => None,
        };
        let module = rooted.as_deref().unwrap_or(module);
        let ids = match module.is_empty() {
            true => self.at_path(name),
            false => self.under_module(from, module, name),
        };
        let mut paths: Vec<&str> = ids.iter().filter_map(|id| self.path_of(id)).collect();
        // A type and a function can share a name, and the type says more.
        if paths.iter().any(|path| self.types.contains(path)) {
            paths.retain(|path| self.types.contains(path));
        }
        let first = paths.first()?;
        paths.iter().all(|path| path == first).then_some(first)
    }

    /// The module `crate{rest}` means to the code at `from`, when the adapter couldn't
    /// tell where the crate starts: the nearest directory above it that holds the name.
    fn at_crate_root(&self, from: &str, name: &str, rest: &str) -> Option<String> {
        let name = split_argument(name).0.trim_start_matches("::");
        let head = name.split("::").next().unwrap_or(name);
        let segments: Vec<&str> = from.split("::").collect();
        (0..segments.len())
            .rev()
            .map(|depth| format!("{}{rest}", segments[..depth].join("::")))
            .map(|module| module.trim_start_matches("::").to_string())
            .find(|module| {
                !self.under_module(from, module, name).is_empty()
                    || !self.under_module(from, module, head).is_empty()
            })
    }

    /// What `name` means under `module` to the code at `from`. Inside the file a name was
    /// declared in, it means that declaration; only an importer sees the file's export
    /// list (`export { scheduled as inner }`).
    fn under_module(&self, from: &str, module: &str, name: &str) -> Vec<NodeId> {
        if module.is_empty() {
            return self.in_module(module, name);
        }
        if within_module(from, module) {
            self.declared_in(module, name, &mut Vec::new())
        } else {
            self.exported_from(module, name, &mut Vec::new())
        }
    }

    /// Whether `candidate` is declared inside a type.
    fn is_member(&self, candidate: &Candidate) -> bool {
        candidate
            .path
            .rsplit_once("::")
            .is_some_and(|(owner, _)| self.types.contains(owner))
    }

    fn without_members(&self, ids: &[NodeId]) -> Vec<NodeId> {
        ids.iter()
            .filter(|id| {
                self.path_of(id)
                    .and_then(|path| path.rsplit_once("::"))
                    .is_none_or(|(owner, _)| !self.types.contains(owner))
            })
            .cloned()
            .collect()
    }

    fn any_type(&self, ids: &[NodeId]) -> bool {
        ids.iter()
            .filter_map(|id| self.path_of(id))
            .any(|path| self.types.contains(path))
    }

    fn path_of(&self, id: &NodeId) -> Option<&'g str> {
        self.paths.get(id).copied()
    }

    /// `member` as the types in `owners` get it from what they extend, nearest first: the
    /// first ancestor declaring it ends the search along its own line.
    fn inherited(&self, owners: &[NodeId], member: &str) -> Vec<NodeId> {
        let mut found: Vec<NodeId> = Vec::new();
        let mut seen: HashSet<NodeId> = owners.iter().cloned().collect();
        let mut stack = owners.to_vec();
        while let Some(owner) = stack.pop() {
            let Some(path) = self.path_of(&owner) else {
                continue;
            };
            let Some(bases) = self.evidence.bases.get(path) else {
                continue;
            };
            for (name, target) in bases {
                for base in self.base_ids(path, name, target) {
                    let declared = self
                        .path_of(&base)
                        .map(|p| self.at_path(&format!("{p}::{member}")))
                        .unwrap_or_default();
                    if declared.is_empty() && seen.insert(base.clone()) {
                        stack.push(base);
                    }
                    for id in declared {
                        if !found.contains(&id) {
                            found.push(id);
                        }
                    }
                }
            }
        }
        found
    }

    /// The symbol a reference made at `path` belongs to: `path` itself, or, when that is
    /// nothing an adapter indexed (a closure bound to a local inside a test block), the
    /// nearest thing around it, down to the module.
    fn enclosing_symbol(&self, path: &str) -> Vec<NodeId> {
        if let Some((ids, _)) = self.resolve(path) {
            return ids;
        }
        let mut around = path;
        while let Some((outer, _)) = around.rsplit_once("::") {
            let found = self
                .by_qualified_path
                .get(outer)
                .or_else(|| {
                    self.by_qualified_path
                        .get(format!("{outer}::{MODULE_SCOPE}").as_str())
                })
                .cloned();
            if let Some(id) = found {
                return vec![id];
            }
            around = outer;
        }
        Vec::new()
    }

    /// The types a base named `name` in the declaration of the type at `path` stands for.
    fn base_ids(&self, path: &str, name: &str, target: &RefTarget) -> Vec<NodeId> {
        match target {
            RefTarget::Module(module) => self.under_module(path, module, name),
            RefTarget::ModuleDefault(module) => self.in_module_default(module),
            _ => Vec::new(),
        }
    }

    fn subtypes(&self) -> &HashMap<NodeId, Vec<NodeId>> {
        self.subtypes.get_or_init(|| {
            let mut found: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
            for (path, bases) in self.evidence.bases.iter() {
                let Some(id) = self.by_qualified_path.get(path.as_str()) else {
                    continue;
                };
                for (name, target) in bases {
                    for base in self.base_ids(path, name, target) {
                        found.entry(base).or_default().push(id.clone());
                    }
                }
            }
            found
        })
    }

    /// The methods that may run instead when `r` calls a member of a type others extend:
    /// `router.match()` on an interface runs whichever implementation it was given.
    fn overriding(&self, r: &RefDecl) -> Vec<NodeId> {
        let RefTarget::Module(module) = &r.to_target else {
            return Vec::new();
        };
        let Some((owner, member)) = r.to_name.trim_start_matches("::").rsplit_once("::") else {
            return Vec::new();
        };
        if self.evidence.bases.is_empty() || CONSTRUCTORS.contains(&member) {
            return Vec::new();
        }
        let mut stack = self.under_module(&r.from_qualified_path, module, owner);
        let mut seen: HashSet<NodeId> = stack.iter().cloned().collect();
        let mut found = Vec::new();
        while let Some(id) = stack.pop() {
            for subtype in self.subtypes().get(&id).into_iter().flatten() {
                if !seen.insert(subtype.clone()) {
                    continue;
                }
                if let Some(path) = self.path_of(subtype) {
                    found.extend(self.at_path(&format!("{path}::{member}")));
                }
                stack.push(subtype.clone());
            }
        }
        found
    }

    /// Every symbol named `name` that lives under `module`, where "under" means the
    /// module's `::`-separated segments appear as a contiguous run in the symbol's own
    /// qualified path.
    ///
    /// Segment containment rather than a plain prefix match is what lets one rule serve
    /// languages that scope by file and languages that scope by directory. A TypeScript
    /// import of `./utils` from `a/sync/actions.js` gives the module `a::sync::utils`,
    /// which prefixes `a::sync::utils::camelizeOrder` exactly; a Go import of
    /// `example.com/x/internal/svc` gives the package directory segment `svc`, which
    /// appears mid-path in `internal::svc::handler::Handle`. Both are the same question:
    /// is this symbol inside that module?
    ///
    /// `name` may be qualified by its enclosing type (`Store::Fetch`), which then has to
    /// end the symbol's path, with the module anywhere in front of it — a Go package holds
    /// a file segment between itself and a type (`store::interface::Store::Fetch`), which
    /// a single contiguous module run can't express.
    fn in_module(&self, module: &str, name: &str) -> Vec<NodeId> {
        if name == MODULE_SCOPE {
            return self.module_scope(module);
        }
        let named: Vec<&str> = name.split("::").collect();
        let Some(candidates) = named.last().and_then(|short| self.by_short_name.get(short)) else {
            return Vec::new();
        };
        let wanted: Vec<&str> = module.split("::").filter(|s| !s.is_empty()).collect();
        let matched: Vec<NodeId> = candidates
            .iter()
            .filter(|c| {
                // `name` ends the path; the module has to sit in front of it.
                c.segments.ends_with(&named)
                    && contains_run(&c.segments[..c.segments.len() - named.len()], &wanted)
            })
            .map(|c| c.id.clone())
            .collect();

        // A generated mock living in the same package as the real implementation it
        // mocks (Go's own `mockgen` convention: `interface_mock.go` beside
        // `interface.go`) matches this same module+name lookup and, left in, downgrades
        // the real implementation's own confidence from Exact to Probable on every call
        // reached through its interface — see `SymbolDecl::is_generated`. Preferring the
        // non-generated subset (when there is one) fixes that without touching a query
        // whose only candidates happen to be generated.
        // The interface's own method spec (`SymbolDecl::is_abstract`) matches it too, and
        // is set aside the same way: a call the adapter could tie to the interface
        // reaches the spec through its own type-scoped reference, so the package-scoped
        // one only has to find what implements it.
        let preferred = |skip: &dyn Fn(&NodeId) -> bool| -> Vec<NodeId> {
            matched.iter().filter(|id| !skip(id)).cloned().collect()
        };
        let concrete = preferred(&|id| self.generated.contains(id) || self.abstract_.contains(id));
        if !concrete.is_empty() {
            return concrete;
        }
        let non_generated = preferred(&|id| self.generated.contains(id));
        if !non_generated.is_empty() {
            return non_generated;
        }
        matched
    }

    /// What an import of `name` from `module` reaches. A module that renames something
    /// on export (`export { scheduled as inner }`, or `export { a as inner } from`) binds
    /// the name to that, whatever else in it is called `inner` — an unexported local of
    /// that name is unreachable from outside. Otherwise it is the module's own `name`,
    /// then whatever a barrel passes through under it.
    fn exported_from(
        &self,
        module: &str,
        name: &str,
        seen: &mut Vec<(String, String)>,
    ) -> Vec<NodeId> {
        if name != MODULE_SCOPE && self.evidence.reexports.renames(module, name) {
            return self.in_module_via_reexports(module, name, seen);
        }
        self.declared_in(module, name, seen)
    }

    /// The module's own `name`, or failing that whatever a barrel passes through under it.
    fn declared_in(
        &self,
        module: &str,
        name: &str,
        seen: &mut Vec<(String, String)>,
    ) -> Vec<NodeId> {
        if name == MODULE_SCOPE {
            return self.in_module(module, name);
        }
        // The file the module names comes first: what it declares, then what it passes
        // through. Only then does the module count as a directory, holding whatever sits
        // anywhere below it.
        for path in [
            format!("{module}::{name}"),
            format!("{module}::index::{name}"),
        ] {
            let ids = self.at_path(&path);
            if !ids.is_empty() {
                return ids;
            }
        }
        if self.evidence.reexports.has_barrel(module) {
            let ids = self.in_module_via_reexports(module, name, seen);
            if !ids.is_empty() {
                return ids;
            }
        }
        let ids = self.in_module(module, name);
        if !ids.is_empty() {
            return ids;
        }
        let ids = self.in_module_via_reexports(module, name, seen);
        if !ids.is_empty() {
            return ids;
        }
        self.through_namespace(module, name, seen)
    }

    /// `name` under a module path that goes through a namespace some barrel makes up:
    /// `grep::printer::color`, where `grep` says `pub use grep_printer as printer`.
    fn through_namespace(
        &self,
        module: &str,
        name: &str,
        seen: &mut Vec<(String, String)>,
    ) -> Vec<NodeId> {
        // A namespace can lead back into itself (a crate re-exporting a module that globs
        // the crate), each round making the path longer, so no pair ever repeats.
        if seen.len() >= MAX_REEXPORT_STEPS {
            return Vec::new();
        }
        // `ns.print()`, where the barrel says `export * as ns from './printer'`.
        if let Some((head, rest)) = name.split_once("::") {
            let barrel: Vec<&str> = module.split("::").collect();
            if let Some(target) = self.evidence.reexports.namespace(&barrel, head) {
                let key = (target.to_string(), rest.to_string());
                if !seen.contains(&key) {
                    seen.push(key);
                    return self.exported_from(target, rest, seen);
                }
            }
        }
        let segments: Vec<&str> = module.split("::").collect();
        for at in 1..segments.len() {
            let barrel = &segments[..at];
            let Some(namespace) = self.evidence.reexports.namespace(barrel, segments[at]) else {
                continue;
            };
            let mut target = vec![namespace];
            target.extend(&segments[at + 1..]);
            let target = target.join("::");
            let key = (target.clone(), name.to_string());
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let ids = self.exported_from(&target, name, seen);
            if !ids.is_empty() {
                return ids;
            }
        }
        Vec::new()
    }

    /// `in_module`'s answer when `module` is a barrel: the symbols `name` resolves to
    /// through the `export { name } from` / `export * from` statements of the file an
    /// import of `module` loads, followed through barrels of barrels. `seen` holds the
    /// `(module, name)` pairs already followed, which is what ends a cycle of barrels.
    fn in_module_via_reexports(
        &self,
        module: &str,
        name: &str,
        seen: &mut Vec<(String, String)>,
    ) -> Vec<NodeId> {
        let key = (module.to_string(), name.to_string());
        if seen.len() >= MAX_REEXPORT_STEPS || seen.contains(&key) {
            return Vec::new();
        }
        seen.push(key);

        // A barrel passes a type through under its own name, its members with it:
        // `Body::empty` goes wherever `Body` does.
        let (head, member) = match name.split_once("::") {
            Some((head, member)) => (head, Some(member)),
            None => (name, None),
        };

        let passed_on = self.evidence.reexports.passed_on(module, head).into_iter();
        let barrels = passed_on.filter(|r| r.origin.as_deref() != Some("*"));

        let mut found = Vec::new();
        for reexport in barrels {
            let origin = match (reexport.origin.as_deref(), member) {
                (Some(origin), Some(member)) => format!("{origin}::{member}"),
                (Some(origin), None) => origin.to_string(),
                (None, _) => name.to_string(),
            };
            let origin = origin.as_str();
            let ids = if origin == "default" {
                let ids = self.in_module_default(&reexport.module);
                if ids.is_empty() {
                    self.in_module_via_reexports(&reexport.module, origin, seen)
                } else {
                    ids
                }
            } else {
                self.exported_from(&reexport.module, origin, seen)
            };
            for id in ids {
                if !found.contains(&id) {
                    found.push(id);
                }
            }
        }
        found
    }

    /// The module scope an import of `module` loads — `in_module`'s answer for the name
    /// `MODULE_SCOPE`, computed without scanning every file (see
    /// `module_scopes_by_segment`). A file indexed under exactly `module` is the one an
    /// import of it loads, so that match stands alone; otherwise (`./components` meaning
    /// `components/index.ts`, an alias whose target path doesn't start at the project
    /// root) it falls back to the same segment containment `in_module` uses.
    fn module_scope(&self, module: &str) -> Vec<NodeId> {
        let wanted: Vec<&str> = module.split("::").filter(|s| !s.is_empty()).collect();
        let Some(last) = wanted.last() else {
            return Vec::new();
        };
        let Some(candidates) = self.module_scopes_by_segment.get(last) else {
            return Vec::new();
        };
        if let Some((_, id)) = candidates
            .iter()
            .find(|(s, _)| scope_owner(s) == wanted.as_slice())
        {
            return vec![id.clone()];
        }
        candidates
            .iter()
            .filter(|(segments, _)| contains_run(scope_owner(segments), &wanted))
            .map(|(_, id)| id.clone())
            .collect()
    }

    /// Every node marked `is_default_export` that lives under `module` — the
    /// `ModuleDefault` counterpart to `in_module`, using the same segment-containment
    /// test but never matching on name, since a default import's local alias isn't
    /// evidence of the target's own name the way a named import's is.
    fn in_module_default(&self, module: &str) -> Vec<NodeId> {
        // The file itself has been indexed: whether it has a default export is settled, and
        // the ones below its directory are other modules'.
        let own = |path: &str| {
            self.default_exports
                .iter()
                .find(|(p, _)| p.rsplit_once("::").is_some_and(|(owner, _)| owner == path))
                .map(|(_, id)| id.clone())
        };
        for file in [module.to_string(), format!("{module}::index")] {
            if let Some(id) = own(&file) {
                return vec![id];
            }
            if self
                .by_qualified_path
                .contains_key(format!("{file}::{MODULE_SCOPE}").as_str())
            {
                return Vec::new();
            }
        }
        let wanted: Vec<&str> = module.split("::").filter(|s| !s.is_empty()).collect();
        self.default_exports
            .iter()
            .filter(|(path, _)| {
                let segments: Vec<&str> = path.split("::").collect();
                segments
                    .len()
                    .checked_sub(1)
                    .is_some_and(|end| contains_run(&segments[..end], &wanted))
            })
            .map(|(_, id)| id.clone())
            .collect()
    }
}

/// A function's path without the `[..]` an adapter ends it with when other functions have
/// the same one: `Body::from` for `Body::from[From<String>]`. Only for a symbol with a
/// `SymbolDecl::method`: brackets elsewhere (`it('takes string[]')`) are part of the name.
pub(crate) fn without_variant(path: &str) -> &str {
    let name = path.rfind("::").map_or(0, |at| at + 2);
    // C++'s `operator[]` has brackets in its name.
    let own = match path[name..].starts_with("operator[]") {
        true => "operator[]".len(),
        false => 0,
    };
    match path[name + own..].find('[') {
        Some(at) if own + at > 0 && path.ends_with(']') => &path[..name + own + at],
        _ => path,
    }
}

/// Splits a call's name from the type of its one argument, when the adapter gave it:
/// `Body::from(&str)` (see `RefDecl::to_name`).
fn split_argument(name: &str) -> (&str, Option<&str>) {
    match name.strip_suffix(')').and_then(|n| n.split_once('(')) {
        Some((name, argument)) => (name, Some(argument)),
        None => (name, None),
    }
}

/// Whether the file at `barrel` is the one an import of `module` loads: the module's own
/// file, or the `index` file of the directory it names.
fn is_barrel_of(barrel: &[String], module: &[&str]) -> bool {
    let own = barrel.iter().map(String::as_str);
    own.clone().eq(module.iter().copied())
        || own.eq(module.iter().copied().chain(std::iter::once("index")))
}

/// Whether `path` is a symbol of `module` itself: `module`'s segments start it.
fn within_module(path: &str, module: &str) -> bool {
    let mut segments = path.split("::");
    module
        .split("::")
        .filter(|s| !s.is_empty())
        .all(|wanted| segments.next() == Some(wanted))
}

/// A module-scope node's path segments minus the trailing `<module>`: the file's own
/// module path.
fn scope_owner<'s, 'a>(segments: &'s [&'a str]) -> &'s [&'a str] {
    segments.split_last().map(|(_, rest)| rest).unwrap_or(&[])
}

/// Whether `needle`'s segments appear consecutively, in order, anywhere in `haystack`.
fn contains_run(haystack: &[&str], needle: &[&str]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Which package (see `PackageDecl`) each file belongs to, and what each package may
/// reach — the part of resolution no single file's imports can answer.
struct Packages<'p> {
    packages: Vec<(&'p str, &'p PackageDecl)>,
    /// For each package, the indices of the packages its shipped code can reach: itself
    /// and everything it depends on, directly or not. Transitive, because a value of a
    /// type from a dependency's dependency can still have its methods called.
    visible: Vec<HashSet<usize>>,
    /// The same, plus its dev-only dependencies (and theirs) — what its test code reaches.
    visible_to_tests: Vec<HashSet<usize>>,
}

impl<'p> Packages<'p> {
    fn new(packages: &'p [(String, PackageDecl)]) -> Self {
        let packages: Vec<(&str, &PackageDecl)> =
            packages.iter().map(|(l, p)| (l.as_str(), p)).collect();
        let find = |language: &str, name: &str| {
            packages
                .iter()
                .position(|(l, p)| *l == language && p.name == name)
        };
        let direct: Vec<Vec<(usize, bool)>> = packages
            .iter()
            .map(|(language, package)| {
                package
                    .dependencies
                    .iter()
                    .filter_map(|d| find(language, &d.package).map(|i| (i, d.dev_only)))
                    .collect()
            })
            .collect();
        // Everything reachable from `start` through non-dev dependencies — a dependency's
        // own dev-dependencies are never part of what depends on it.
        let closure = |start: &[usize]| {
            let mut seen: HashSet<usize> = HashSet::new();
            let mut stack = start.to_vec();
            while let Some(i) = stack.pop() {
                if seen.insert(i) {
                    stack.extend(direct[i].iter().filter(|(_, dev)| !dev).map(|(d, _)| *d));
                }
            }
            seen
        };
        let visible: Vec<HashSet<usize>> = (0..packages.len()).map(|i| closure(&[i])).collect();
        let visible_to_tests = (0..packages.len())
            .map(|i| {
                let mut start = vec![i];
                start.extend(direct[i].iter().filter(|(_, dev)| *dev).map(|(d, _)| *d));
                closure(&start)
            })
            .collect();
        Self {
            packages,
            visible,
            visible_to_tests,
        }
    }

    /// The package `file` belongs to: the one with the deepest root containing it, so a
    /// crate nested inside another crate's directory owns its own files.
    fn owner(&self, language: &str, file: &str) -> Option<usize> {
        self.packages
            .iter()
            .enumerate()
            .filter(|(_, (l, p))| *l == language && is_under(file, &p.root))
            .max_by_key(|(_, (_, p))| p.root.len())
            .map(|(i, _)| i)
    }

    /// The package whose library holds `module` — a path under its `module_root`.
    fn owner_of_module(&self, module: &str) -> Option<usize> {
        self.packages
            .iter()
            .enumerate()
            .filter(|(_, (_, p))| within_module(module, &p.module_root))
            .max_by_key(|(_, (_, p))| p.module_root.len())
            .map(|(i, _)| i)
    }

    /// `r` with an import of a package rewritten to where that package's symbols are
    /// indexed, when `r` names one this package can see by its import name — or `r`
    /// unchanged. `use wire_protocol::codec::X` gives `Module("wire_protocol::codec")`,
    /// which says nothing about the `crates::wire-protocol::src::codec` its symbols
    /// actually live under; the manifest does. An import of a dependency from outside the
    /// project goes under `EXTERNAL`, so that a module here of the same name isn't taken
    /// for it.
    fn rewrite(&self, package: usize, r: &RefDecl) -> Option<RefDecl> {
        let module = match &r.to_target {
            RefTarget::Module(m) | RefTarget::ModuleDefault(m) => m,
            _ => return None,
        };
        let rewritten = self.rewrite_module(package, module)?;
        let to_target = match r.to_target {
            RefTarget::ModuleDefault(_) => RefTarget::ModuleDefault(rewritten),
            _ => RefTarget::Module(rewritten),
        };
        Some(RefDecl {
            to_target,
            ..r.clone()
        })
    }

    /// Where the module an import of `package` names is, as `rewrite` says.
    fn rewrite_module(&self, package: usize, module: &str) -> Option<String> {
        let (first, rest) = match module.split_once("::") {
            Some((first, rest)) => (first, Some(rest)),
            None => (module, None),
        };
        let (language, own) = self.packages[package];
        // Already a path into this package's own symbols. A crate `axum` living in a
        // folder `axum/` has every path of its own start with its import name, which
        // reads the same as an import of it.
        if !own.module_root.is_empty() && within_module(module, &own.module_root) {
            return None;
        }
        let target = if own.import_name == first {
            Some(own)
        } else {
            let dependency = own.dependencies.iter().find(|d| d.import_name == first)?;
            self.packages
                .iter()
                .find(|(l, p)| *l == language && p.name == dependency.package)
                .map(|(_, p)| *p)
        };
        Some(match (target, rest) {
            // Without a root to tell this package's own modules by, `cookie` can be one of
            // them as well as the dependency.
            (None, _) if own.module_root.is_empty() => return None,
            (None, _) => format!("{EXTERNAL}::{module}"),
            (Some(target), Some(rest)) if !target.module_root.is_empty() => {
                format!("{}::{rest}", target.module_root)
            }
            (Some(_), Some(rest)) => rest.to_string(),
            (Some(target), None) => target.module_root.clone(),
        })
    }
}

/// A language, a package and whether it is test code.
type Around<'g> = (&'g str, Option<usize>, bool);

/// The resolvers for what the code of each package sees, each made when it is first needed.
struct Scopes<'g> {
    graph: &'g SymbolGraph,
    packages: &'g Packages<'g>,
    evidence: Evidence,
    owners: &'g HashMap<&'g NodeId, (&'g str, Option<usize>)>,
    known: RefCell<HashMap<Around<'g>, Rc<Resolver<'g>>>>,
}

impl<'g> Scopes<'g> {
    /// `as_test` is whether it is code that may also use dev-only dependencies.
    fn get(&self, language: &'g str, package: Option<usize>, as_test: bool) -> Rc<Resolver<'g>> {
        let key = (language, package, as_test);
        if let Some(known) = self.known.borrow().get(&key) {
            return known.clone();
        }
        let visible = package.map(|p| {
            if as_test {
                &self.packages.visible_to_tests[p]
            } else {
                &self.packages.visible[p]
            }
        });
        let made = Rc::new(Resolver::build_where(
            self.graph,
            self.evidence.clone(),
            |n| {
                if matches!(n.kind, NodeKind::Contract(_)) {
                    return true;
                }
                if n.language != language {
                    return false;
                }
                match (
                    visible,
                    self.owners.get(&n.id).and_then(|(_, owner)| *owner),
                ) {
                    (Some(visible), Some(owner)) => visible.contains(&owner),
                    _ => true,
                }
            },
        ));
        self.known.borrow_mut().insert(key, made.clone());
        made
    }
}

/// Finds what modules have under a name for one language (see `followed`).
struct Located<'g> {
    scopes: &'g Scopes<'g>,
    /// The language and the package of the code in each module.
    around: HashMap<&'g str, (&'g str, Option<usize>)>,
    /// The paths of what facts tell of and no symbol is there for, like another name for a type.
    told: HashSet<String>,
    known: RefCell<HashMap<(String, String, String), Option<String>>>,
    namespaces: RefCell<HashMap<(String, String, String), Option<String>>>,
}

impl<'g> Located<'g> {
    fn new(scopes: &'g Scopes<'g>, refs: &'g [RefDecl], graph: &'g SymbolGraph) -> Self {
        let by_path: HashMap<&str, &NodeId> = graph
            .nodes()
            .map(|n| (n.qualified_path.as_str(), &n.id))
            .collect();
        let mut around = HashMap::new();
        let mut told = HashSet::new();
        for r in refs {
            let module = match &r.to_target {
                RefTarget::Follow(used) => used.module.as_str(),
                RefTarget::Fact(fact) => {
                    if fact.types.is_empty() && !matches!(fact.says, Says::Implements(..)) {
                        told.insert(match fact.module.is_empty() {
                            true => r.to_name.clone(),
                            false => format!("{}::{}", fact.module, r.to_name),
                        });
                    }
                    fact.module.as_str()
                }
                _ => continue,
            };
            if around.contains_key(module) {
                continue;
            }
            let from = by_path.get(r.from_qualified_path.as_str());
            if let Some(owner) = from.and_then(|id| scopes.owners.get(*id)) {
                around.insert(module, *owner);
            }
        }
        Self {
            scopes,
            around,
            told,
            known: RefCell::new(HashMap::new()),
            namespaces: RefCell::new(HashMap::new()),
        }
    }

    /// The resolver for the code of the module `from`, and `module` as that code means it.
    fn within(&self, from: &str, module: &str) -> Option<(Rc<Resolver<'g>>, String)> {
        let (language, package) = self.around.get(from).copied()?;
        let rewritten = package.and_then(|p| self.scopes.packages.rewrite_module(p, module));
        let module = rewritten.unwrap_or_else(|| module.to_string());
        Some((self.scopes.get(language, package, true), module))
    }

    fn look(&self, from: &str, module: &str, name: &str) -> Option<String> {
        let (resolver, mut module) = self.within(from, module)?;
        for _ in 0..MAX_REEXPORT_STEPS {
            if let Some(found) = self.look_in(from, &resolver, &module, name) {
                return Some(found);
            }
            // `kit::store` can be another module that `kit` passes on as `store`.
            let (outer, last) = module.rsplit_once("::")?;
            let reexports = &resolver.evidence.reexports;
            module = reexports.namespace_of(outer, last, &mut Vec::new())?;
        }
        None
    }

    fn look_in(
        &self,
        from: &str,
        resolver: &Resolver<'g>,
        module: &str,
        name: &str,
    ) -> Option<String> {
        if let Some((head, rest)) = name.split_once("::") {
            let reexports = &resolver.evidence.reexports;
            if let Some(inner) = reexports.namespace_of(module, head, &mut Vec::new()) {
                return self.locate(from, &inner, rest);
            }
        }
        let told = self
            .told_in(module, name)
            .or_else(|| self.told_through(resolver, module, name, &mut Vec::new()));
        if told.is_some() {
            return told;
        }
        if name == "default" {
            if let [id] = &resolver.in_module_default(module)[..] {
                return resolver.path_of(id).map(|path| format!("::{path}"));
            }
        }
        // Code is inside its own module, whose private names it sees.
        let inside = format!("{from}::{MODULE_SCOPE}");
        let found = resolver.locate(&inside, module, name).and_then(|found| {
            // Something deeper down that has the name of a module isn't what is meant.
            let path = match module.is_empty() {
                true => name.to_string(),
                false => format!("{module}::{name}"),
            };
            let own_scope = format!("{path}::{MODULE_SCOPE}");
            let is_elsewhere = found != path && !resolver.at_path(&own_scope).is_empty();
            (!is_elsewhere).then(|| format!("::{}", without_variant(found)))
        });
        found.or_else(|| {
            let told = self.told_at_crate_root(from, module, name)?;
            Some(format!("::{told}"))
        })
    }

    /// The path of what facts tell of right in `module`.
    fn told_in(&self, module: &str, name: &str) -> Option<String> {
        let path = match module.is_empty() {
            true => name.to_string(),
            false => format!("{module}::{name}"),
        };
        let paths = [path, format!("{module}::index::{name}")];
        let told = paths.into_iter().find(|path| self.told.contains(path));
        told.map(|path| format!("::{path}"))
    }

    /// The same for `crate::shop::TAX` where the adapter couldn't tell where the crate starts.
    fn told_at_crate_root(&self, from: &str, module: &str, name: &str) -> Option<String> {
        let rest = module.strip_prefix(UNKNOWN_CRATE_ROOT)?;
        if !rest.is_empty() && !rest.starts_with("::") {
            return None;
        }
        let segments: Vec<&str> = from.split("::").collect();
        (0..=segments.len())
            .rev()
            .map(|depth| format!("{}{rest}::{name}", segments[..depth].join("::")))
            .map(|path| path.trim_start_matches("::").to_string())
            .find(|path| self.told.contains(path))
    }

    /// The same for what `module` only passes on.
    fn told_through(
        &self,
        resolver: &Resolver,
        module: &str,
        name: &str,
        seen: &mut Vec<Passed>,
    ) -> Option<String> {
        let key = (module.to_string(), name.to_string());
        if seen.len() >= MAX_REEXPORT_STEPS || seen.contains(&key) {
            return None;
        }
        seen.push(key);
        let passed_on = resolver.evidence.reexports.passed_on(module, name);
        passed_on.into_iter().find_map(|r| {
            let name = match r.origin.as_deref() {
                Some("*") => return None,
                origin => origin.unwrap_or(name),
            };
            self.told_in(&r.module, name)
                .or_else(|| self.told_through(resolver, &r.module, name, seen))
        })
    }
}

impl Modules for Located<'_> {
    fn locate(&self, from: &str, module: &str, name: &str) -> Option<String> {
        let key = (from.to_string(), module.to_string(), name.to_string());
        if let Some(known) = self.known.borrow().get(&key) {
            return known.clone();
        }
        let found = module
            .split('|')
            .find_map(|module| self.look(from, module, name));
        self.known.borrow_mut().insert(key, found.clone());
        found
    }

    fn is_own(&self, from: &str, module: &str) -> bool {
        let Some((resolver, own)) = self.within(from, module) else {
            return false;
        };
        let mut module = own.as_str();
        loop {
            if module.is_empty() || !resolver.module_scope(module).is_empty() {
                return true;
            }
            match module.rsplit_once("::") {
                Some((outer, _)) => module = outer,
                None => return false,
            }
        }
    }

    fn is_outside(&self, from: &str, module: &str) -> bool {
        let package = self.around.get(from).and_then(|(_, package)| *package);
        let rewritten = package.and_then(|p| self.scopes.packages.rewrite_module(p, module));
        rewritten.is_some_and(|module| within_module(&module, EXTERNAL))
    }

    fn namespace(&self, from: &str, module: &str, name: &str) -> Option<String> {
        let key = (from.to_string(), module.to_string(), name.to_string());
        if let Some(known) = self.namespaces.borrow().get(&key) {
            return known.clone();
        }
        let found = self.within(from, module).and_then(|(resolver, module)| {
            let reexports = &resolver.evidence.reexports;
            reexports.namespace_of(&module, name, &mut Vec::new())
        });
        self.namespaces.borrow_mut().insert(key, found.clone());
        found
    }
}

/// Whether `file` sits under the directory `root` (`""` being the project root).
fn is_under(file: &str, root: &str) -> bool {
    root.is_empty()
        || file
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Resolves adapter-emitted `RefDecl`s and `ContractRef`s into graph `Edge`s. This is
/// structural (name + qualified-path matching), not semantic — it doesn't know about
/// types, traits, or scope, so a name that could plausibly resolve to several candidates
/// resolves to *all* of them, tagged `Confidence::Heuristic`. A blast-radius tool should
/// over-report rather than silently miss a caller: false positives are visible and
/// filterable, false negatives are not.
///
/// A call site only ever resolves into its own language: no adapter parses a
/// cross-language call, so a bare `Leave()` in a JavaScript file that matches a Rust enum
/// variant by name is always a coincidence, never a caller. Each language gets its own
/// resolver (built lazily, on the first call site from that language), which also keeps
/// the other languages' same-named symbols from diluting a match's confidence. Contract
/// nodes stay visible to every language, since a contract is shared by definition.
///
/// `packages` (see `PackageDecl`) narrows that further for a call site inside a known
/// package: it resolves only into its own package and the packages it depends on, and an
/// import of one of those by its import name is rewritten to where its symbols live. A
/// symbol outside every package stays visible to everything, as before.
pub fn link(
    graph: &SymbolGraph,
    refs: &[RefDecl],
    contract_refs: &[ContractRef],
    packages: &[(String, PackageDecl)],
) -> Vec<Edge> {
    let resolver = Resolver::build(graph);
    let directories = Directories::new(graph, packages, refs);
    let typed = Typed::new(graph, refs);
    let visible = Visible::new(graph, refs);
    let packages = Packages::new(packages);
    let evidence = Evidence {
        reexports: Rc::new(Reexports::from_refs(refs, |barrel, r| {
            let package = packages.owner_of_module(barrel)?;
            match packages.rewrite(package, r)?.to_target {
                RefTarget::Module(module) => Some(module),
                _ => None,
            }
        })),
        bases: Rc::new(bases_from_refs(refs)),
    };
    let owners: HashMap<&NodeId, (&str, Option<usize>)> = graph
        .nodes()
        .map(|n| {
            let language = n.language.as_str();
            (&n.id, (language, packages.owner(language, &n.file)))
        })
        .collect();
    let scopes = Scopes {
        graph,
        packages: &packages,
        evidence,
        owners: &owners,
        known: RefCell::new(HashMap::new()),
    };
    let located = Located::new(&scopes, refs, graph);
    let language_of = |path: &str| {
        let id = resolver.by_qualified_path.get(path);
        id.and_then(|id| owners.get(id))
            .map_or("", |(language, _)| *language)
    };
    let facts = Facts::collect(graph, refs, language_of, &located);
    let mut followed: HashMap<&str, Option<Followed>> = HashMap::new();
    let mut edges = Vec::new();

    // A function that calls the same thing twice depends on it once.
    let mut seen_refs = HashSet::new();
    for r in refs.iter().filter(|r| r.kind != EdgeKind::HasType) {
        if !seen_refs.insert((&r.from_qualified_path, &r.to_name, r.kind, &r.to_target)) {
            continue;
        }
        let from_ids = resolver.enclosing_symbol(&r.from_qualified_path);
        for from_id in &from_ids {
            let found = if Typed::handles(r) {
                let file = graph.node(from_id).map_or("", |n| n.file.as_str());
                Some(typed.resolve(r, file))
            } else {
                let language = owners.get(from_id).map_or("", |(language, _)| language);
                visible.resolve(r, language)
            };
            if let Some(found) = found {
                edges.extend(found.into_iter().map(|(to, confidence)| Edge {
                    from: from_id.clone(),
                    to,
                    kind: r.kind,
                    confidence,
                }));
                continue;
            }
            let (language, package) = owners.get(from_id).copied().unwrap_or_default();
            let otherwise = match &r.to_target {
                RefTarget::Follow(used) => {
                    let followed = followed
                        .entry(language)
                        .or_insert_with(|| Followed::new(graph, &facts, language, &located));
                    if let Some(found) = followed.as_ref().and_then(|f| f.resolve(used)) {
                        edges.extend(found.into_iter().map(|(to, confidence)| Edge {
                            from: from_id.clone(),
                            to,
                            kind: r.kind,
                            confidence,
                        }));
                        continue;
                    }
                    let Some(otherwise) = &used.otherwise else {
                        continue;
                    };
                    Some(RefDecl {
                        to_target: (**otherwise).clone(),
                        ..r.clone()
                    })
                }
                _ => None,
            };
            let r = otherwise.as_ref().unwrap_or(r);
            let rewritten = if Directories::handles(r) {
                let file = graph.node(from_id).map_or("", |n| n.file.as_str());
                match directories.resolve(r, language, file) {
                    Resolved::To(found) => {
                        edges.extend(found.into_iter().map(|(to, confidence)| Edge {
                            from: from_id.clone(),
                            to,
                            kind: r.kind,
                            confidence,
                        }));
                        continue;
                    }
                    Resolved::ByName(by_name) => Some(by_name),
                }
            } else {
                package.and_then(|p| packages.rewrite(p, r))
            };
            let resolved_ref = rewritten.as_ref().unwrap_or(r);
            // Test code may also reach dev-only dependencies: a test function, a file
            // outside the package's shipped source (an integration test, a bench), or a
            // reference an import stands behind — which covers a test-only helper module
            // inside the shipped source too, since it has to import what it uses.
            let as_test = package.is_some_and(|p| {
                graph.node(from_id).is_some_and(|n| {
                    n.is_test || !is_under(&n.file, &packages.packages[p].1.source_root)
                }) || matches!(
                    resolved_ref.to_target,
                    RefTarget::Module(_) | RefTarget::ModuleDefault(_)
                )
            });
            let targets = scopes.get(language, package, as_test);
            let overriding = targets.overriding(resolved_ref);
            let resolved = match targets.resolve_ref(resolved_ref) {
                // A guess by name adds nothing once the implementations are known.
                Some((_, Confidence::Heuristic)) if !overriding.is_empty() => None,
                resolved => resolved,
            };
            edges.extend(overriding.into_iter().map(|to| Edge {
                from: from_id.clone(),
                to,
                kind: r.kind,
                confidence: Confidence::Probable,
            }));
            let Some((to_ids, confidence)) = resolved else {
                continue;
            };
            for to_id in &to_ids {
                edges.push(Edge {
                    from: from_id.clone(),
                    to: to_id.clone(),
                    kind: r.kind,
                    confidence,
                });
            }
        }
    }

    edges.extend(directories.implementations().iter().cloned());

    for cr in contract_refs {
        let Some((symbol_ids, confidence)) = resolver.resolve(&cr.symbol_name) else {
            continue;
        };
        // Contract identity is always an exact match — never the fuzzier tiers, since a
        // bare contract id (a table name, an event type name) could otherwise
        // coincidentally collide with an unrelated function's short name.
        let Some(contract_id) = resolver.by_qualified_path.get(cr.contract_id.as_str()) else {
            continue;
        };
        let kind = match cr.role {
            ContractRole::Produces => EdgeKind::Produces,
            ContractRole::Consumes => EdgeKind::Consumes,
            ContractRole::Reads => EdgeKind::Reads,
            ContractRole::Writes => EdgeKind::Writes,
        };
        for symbol_id in &symbol_ids {
            edges.push(Edge {
                from: symbol_id.clone(),
                to: contract_id.clone(),
                kind,
                confidence,
            });
        }
    }

    edges
}
