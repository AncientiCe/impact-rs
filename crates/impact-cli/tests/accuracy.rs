//! Misses and false matches found by comparing `impact` with each language's own compiler
//! tooling on well-known open-source projects. Every fixture is the smallest copy of a
//! shape those projects use.

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::Value;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

struct Project {
    root: PathBuf,
    cache: tempfile::TempDir,
}

impl Project {
    fn index(name: &str) -> Self {
        let project = Self {
            root: fixture(name),
            cache: tempfile::tempdir().unwrap(),
        };
        project.run(&["index", project.root.to_str().unwrap()], "");
        project
    }

    fn run(&self, args: &[&str], stdin: &str) -> Value {
        let output = Command::cargo_bin("impact")
            .unwrap()
            .current_dir(&self.root)
            .args(args)
            .arg("--json")
            .arg("--cache-dir")
            .arg(self.cache.path())
            .write_stdin(stdin)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "impact {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// The DIRECT dependents of `symbol`, as `last::two segments` and confidence.
    fn direct(&self, symbol: &str) -> Vec<(String, String)> {
        let report = self.run(&["change", &format!("change signature of {symbol}")], "");
        let mut found: Vec<(String, String)> = report["direct"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                let path = d["path"].as_str().unwrap();
                let segments: Vec<&str> = path.split("::").collect();
                let short = segments[segments.len().saturating_sub(2)..].join("::");
                (short, d["confidence"].as_str().unwrap().to_string())
            })
            .collect();
        found.sort();
        found
    }
}

fn exact(paths: &[&str]) -> Vec<(String, String)> {
    paths
        .iter()
        .map(|p| (p.to_string(), "Exact".to_string()))
        .collect()
}

fn has(found: &[(String, String)], path: &str) -> Option<String> {
    found
        .iter()
        .find(|(p, _)| p == path)
        .map(|(_, confidence)| confidence.clone())
}

/// `axum/` holds the crate `axum`: its own paths already start with the crate's name, so
/// reading that as an import of the crate rewrote `webby::src::routing` a second time and
/// lost every call inside the crate.
#[test]
fn rust_crate_in_a_folder_of_its_own_name_keeps_its_callers() {
    let project = Project::index("rust_same_named_crate");
    assert_eq!(
        project.direct("webby::src::routing::set_length"),
        exact(&["Router::finish", "routing::outer"])
    );
}

#[test]
fn rust_self_and_turbofish_paths_reach_their_own_type() {
    let project = Project::index("rust_same_named_crate");
    assert_eq!(
        project.direct("webby::src::routing::Router::with_state"),
        exact(&["Router::new"])
    );
    assert_eq!(
        project.direct("webby::src::routing::Router::new"),
        exact(&["routing::typed"])
    );
    assert_eq!(project.direct("webby::src::routing::Route::new"), vec![]);
    assert_eq!(
        project.direct("webby::src::routing::Router::convert"),
        exact(&["Router::convert_unit"])
    );
}

#[test]
fn rust_call_in_a_match_guard_is_a_caller() {
    let project = Project::index("rust_same_named_crate");
    assert_eq!(
        project.direct("webby::src::routing::Router::peek"),
        exact(&["Router::bump"])
    );
}

#[test]
fn rust_reexports_are_followed_into_the_crate_they_come_from() {
    let project = Project::index("rust_same_named_crate");
    assert_eq!(
        project.direct("webby-core::src::body::Body::empty"),
        exact(&["Router::finish"])
    );
    assert_eq!(
        project.direct("webby-core::src::status::ok"),
        exact(&["routing::status"])
    );
}

#[test]
fn rust_parameter_types_decide_a_method_call() {
    let project = Project::index("rust_same_named_crate");
    assert_eq!(
        has(
            &project.direct("webby::src::routing::Router::finish"),
            "routing::takes"
        ),
        Some("Exact".to_string())
    );
}

/// `matches` is a method of `str`, so a call to it on a value of unknown type is weak
/// evidence even when the project has only one function of that name.
#[test]
fn rust_standard_library_method_name_is_only_a_heuristic_match() {
    let project = Project::index("rust_same_named_crate");
    assert_eq!(
        project.direct("webby-core::src::body::Body::matches"),
        vec![("body::count".to_string(), "Heuristic".to_string())]
    );
}

#[test]
fn python_nested_function_calls_belong_to_the_function_around_them() {
    let project = Project::index("python_classes");
    let callers = project.direct("shop::orders::total");
    assert_eq!(has(&callers, "orders::register"), Some("Exact".to_string()));
    assert_eq!(
        has(&callers, "test_shop::test_total"),
        Some("Exact".to_string())
    );
    assert_eq!(has(&callers, "test_shop::test_shadowed"), None);
}

#[test]
fn python_inherited_method_and_base_class_are_found() {
    let project = Project::index("python_classes");
    assert_eq!(
        project.direct("shop::base::Model::save"),
        exact(&["Order::close"])
    );
    assert!(has(&project.direct("shop::base::Model"), "orders::Order").is_some());
}

#[test]
fn python_property_reads_are_dependents() {
    let project = Project::index("python_classes");
    assert_eq!(
        project.direct("shop::orders::Order::price"),
        exact(&["orders::total"])
    );
    assert_eq!(
        project.direct("shop::base::Model::label"),
        vec![("test_shop::test_label".to_string(), "Probable".to_string())]
    );
}

#[test]
fn python_decorators_and_callbacks_are_dependents() {
    let project = Project::index("python_classes");
    assert_eq!(
        project.direct("shop::orders::audited"),
        exact(&["Order::close"])
    );
    assert_eq!(
        project.direct("shop::orders::by_price"),
        exact(&["orders::sort_orders"])
    );
}

#[test]
fn python_known_receiver_types_pick_one_method() {
    let project = Project::index("python_classes");
    assert_eq!(
        project.direct("shop::orders::Money::add"),
        exact(&["Order::close"])
    );
    assert_eq!(project.direct("shop::orders::Order::add"), vec![]);
    assert_eq!(
        project.direct("shop::orders::Order::close"),
        exact(&["test_shop::test_close"])
    );
    // `dict(..).items()` is the built-in's.
    assert!(project
        .direct("shop::orders::Order::items")
        .iter()
        .all(|(_, confidence)| confidence == "Heuristic"));
}

#[test]
fn ts_constructing_a_class_depends_on_it() {
    let project = Project::index("ts_classes");
    let class = project.direct("context::Context");
    assert_eq!(has(&class, "app::create"), Some("Exact".to_string()));
    assert_eq!(
        project.direct("context::Context::constructor"),
        exact(&["app::create", "app::finish"])
    );
}

#[test]
fn ts_annotated_receiver_picks_its_own_class() {
    let project = Project::index("ts_classes");
    assert_eq!(
        project.direct("context::Context::json"),
        exact(&["app::handle"])
    );
    assert_eq!(project.direct("context::Other::json"), vec![]);
    assert_eq!(
        project.direct("context::Context::wrap"),
        exact(&["Context::json"])
    );
    assert_eq!(project.direct("context::Other::wrap"), vec![]);
}

#[test]
fn ts_inherited_method_and_getter_are_found() {
    let project = Project::index("ts_classes");
    assert_eq!(
        project.direct("context::Base::close"),
        exact(&["app::finish"])
    );
    let readers = project.direct("context::Context::url");
    assert_eq!(has(&readers, "app::handle"), Some("Exact".to_string()));
    // Any object can have a `url`, so the name alone is weak evidence.
    assert_eq!(has(&readers, "app::untyped"), Some("Heuristic".to_string()));
}

#[test]
fn ts_interface_used_in_a_signature_is_a_dependency() {
    let project = Project::index("ts_classes");
    let users = project.direct("context::Options");
    assert_eq!(has(&users, "app::create"), Some("Exact".to_string()));
}

/// `cache.get()` on a `Map` must not look like a likely call of the project's one `get`.
#[test]
fn ts_builtin_method_name_is_never_a_probable_match() {
    let project = Project::index("ts_classes");
    assert!(project
        .direct("context::Context::get")
        .iter()
        .all(|(_, confidence)| confidence == "Heuristic"));
}

/// `@shop/core` is the monorepo's own package, not one from `node_modules`, and what its
/// index passes on, namespaces included, is reached through it.
#[test]
fn ts_workspace_package_imports_reach_the_package() {
    let project = Project::index("ts_monorepo");
    assert_eq!(
        project.direct("money::round"),
        exact(&["main::price"]),
        "through `import * as money` and `export {{ money }}`"
    );
    let users = project.direct("schema::build");
    assert_eq!(has(&users, "main::pick"), Some("Exact".to_string()));
}

/// A closure bound to a local of a test block is no symbol. Its calls used to vanish with
/// it instead of belonging to the block.
#[test]
fn ts_calls_in_a_local_closure_belong_to_the_block_around_it() {
    let project = Project::index("ts_monorepo");
    let users = project.direct("schema::build");
    assert_eq!(
        has(&users, "main.test::schemas"),
        Some("Exact".to_string()),
        "{users:?}"
    );
}

/// Calling an interface's method runs an implementation of it, and only one of those.
#[test]
fn ts_call_through_an_interface_reaches_its_implementations() {
    let project = Project::index("ts_monorepo");
    assert_eq!(
        project.direct("TrieRouter::dispatch"),
        vec![("main::serve".to_string(), "Probable".to_string())]
    );
    assert_eq!(project.direct("Unrelated::dispatch"), vec![]);
}

/// `import shop from '@shop/core'` asks for the index's default export. It has none, and
/// the one of a module below it is not it.
#[test]
fn ts_default_import_is_not_some_other_modules_default() {
    let project = Project::index("ts_monorepo");
    assert_eq!(project.direct("money::format"), vec![]);
}

/// `interface Schema` and `const Schema` are one symbol, and a change to the constant's
/// body is a change to it.
#[test]
fn ts_change_to_a_constant_sharing_an_interface_name_is_seen() {
    let project = Project::index("ts_monorepo");
    let diff = "\
--- a/packages/core/src/schema.ts
+++ b/packages/core/src/schema.ts
@@ -6 +6 @@
-  return { kind: '' }
+  return { kind }
";
    let report = project.run(&["diff"], diff);
    let direct: Vec<&str> = report["direct"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert!(
        direct.contains(&"packages::app::src::main::define"),
        "{direct:?}"
    );
}

/// Plain `git diff` surrounds a change with context lines. The untouched function they
/// belong to used to count as changed, which dropped it from the callers.
#[test]
fn diff_context_lines_are_not_changes() {
    let project = Project::index("python_classes");
    let diff = "\
--- a/shop/orders.py
+++ b/shop/orders.py
@@ -48,7 +48,7 @@ def total(order: t.Optional[Order]):
     return order.price
 
 
 def sort_orders(orders):
-    return sorted(orders)
+    return sorted(orders, key=by_price)
 
 
 def register(app):
";
    let source = std::fs::read_to_string(project.root.join("shop/orders.py")).unwrap();
    let line = source
        .lines()
        .position(|l| l.contains("key=by_price"))
        .unwrap()
        + 1;
    let diff = diff.replace("-48,7 +48,7", &format!("-{0},8 +{0},8", line - 4));
    let report = project.run(&["diff"], &diff);
    assert_eq!(report["direct"], serde_json::json!([]));
    assert_eq!(report["indirect"], serde_json::json!([]));
}

/// axum's `Body` implements `From` once by hand and seven more times through a macro.
/// Every `Body::from(..)` was reported as an `Exact` caller of the one written by hand.
#[test]
fn rust_impls_written_in_a_macro_are_told_from_the_one_beside_it() {
    let project = Project::index("rust_trait_impls");
    assert_eq!(
        project.direct("body::Body::from[From<()>]"),
        exact(&["callers::unit_body"])
    );
    assert_eq!(
        project.direct("body::Body::from[body_from_impl!]"),
        exact(&["callers::formatted_body", "callers::text_body"])
    );
}

#[test]
fn rust_from_impls_are_told_apart_by_the_argument() {
    let project = Project::index("rust_trait_impls");
    let probable = |path: &str| (path.to_string(), "Probable".to_string());
    assert_eq!(
        project.direct("amount::Amount::from[From<Cents>]"),
        [
            exact(&[
                "callers::amount_from_local",
                "callers::amount_from_parameter"
            ]),
            vec![probable("callers::amount_from_unknown")],
        ]
        .concat()
    );
    assert_eq!(
        project.direct("amount::Amount::from[From<&str>]"),
        [
            exact(&["callers::amount_from_literal"]),
            vec![probable("callers::amount_from_unknown")],
        ]
        .concat()
    );
}

/// Without a second `impl` the argument decides nothing: a `&String` still reaches the
/// only `From<&str>` there is.
#[test]
fn rust_only_from_impl_takes_every_caller() {
    let project = Project::index("rust_trait_impls");
    assert_eq!(
        project.direct("amount::Label::from"),
        exact(&[
            "callers::label_from_borrowed",
            "callers::label_from_unknown"
        ])
    );
}

/// The plain path stands for all of them, so a change described without saying which one
/// still finds every caller.
#[test]
fn rust_path_without_the_trait_means_every_impl() {
    let project = Project::index("rust_trait_impls");
    let found = project.direct("Amount::from");
    for caller in [
        "callers::amount_from_literal",
        "callers::amount_from_local",
        "callers::amount_from_parameter",
        "callers::amount_from_unknown",
    ] {
        assert!(has(&found, caller).is_some(), "{caller} is in {found:?}");
    }
}

#[test]
fn rust_same_named_methods_of_two_traits_keep_their_own_calls() {
    let project = Project::index("rust_trait_impls");
    assert_eq!(
        project.direct("amount::rounded"),
        exact(&["Amount::fmt[Display]"])
    );
    assert_eq!(
        project.direct("amount::raw"),
        exact(&["Amount::fmt[Debug]"])
    );
    assert_eq!(
        project.direct("amount::whole"),
        exact(&["Amount::from[From<Cents>]"])
    );
}

/// `cookie::CookieJar` in axum-extra's own `cookie` module is the `cookie` crate's, which
/// `Cargo.toml` says, not the `CookieJar` declared beside it.
#[test]
fn rust_dependency_is_not_a_module_of_the_same_name() {
    let project = Project::index("rust_same_named_crate");
    let found = project.direct("webby::src::cookie::CookieJar::new");
    assert_eq!(has(&found, "cookie::wrapped").as_deref(), Some("Exact"));
    assert_eq!(has(&found, "cookie::parse").as_deref(), Some("Heuristic"));
}

/// A local built through a path (`cookie::CookieJar::new()`) is of the type at that path.
#[test]
fn rust_local_keeps_the_path_of_the_type_it_was_built_from() {
    let project = Project::index("rust_same_named_crate");
    let found = project.direct("webby::src::cookie::CookieJar::named");
    assert_eq!(has(&found, "cookie::parse").as_deref(), Some("Heuristic"));
}

/// Only Rust's functions end in brackets that aren't part of their name. A test titled
/// `string[]` is no `string`.
#[test]
fn ts_test_title_ending_in_brackets_is_no_function_of_that_name() {
    let project = Project::index("ts_bracket_titles");
    assert_eq!(project.direct("options::string[]"), vec![]);
}

/// caddy has a `context.go` of its own, which every `context.WithValue` of the standard
/// library was an `Exact` caller of. `go.mod` says which imports are the project's.
#[test]
fn go_standard_library_is_not_a_file_of_the_same_name() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("context::Context::WithValue"),
        exact(&["web::Root"])
    );
    assert_eq!(project.direct("context::Background"), exact(&["web::Root"]));
}

/// The type of a value decides whose method a call reaches, wherever it is stated: a
/// function's result, a field, a range, an embedded type, in any file of any package.
#[test]
fn go_method_calls_follow_types_across_files() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("store::open::Store::Load"),
        exact(&["Loader::Load", "Server::Handle", "web::Each", "web::Opened"])
    );
    assert_eq!(
        project.direct("store::open::Cache::Load"),
        exact(&["Loader::Load", "web::Literal", "web::Shadowed"])
    );
    assert_eq!(
        project.direct("store::store::Logger::Print"),
        exact(&["web::Shadowed"])
    );
}

#[test]
fn go_embedded_methods_belong_to_the_type_declaring_them() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("store::store::Base::Close"),
        exact(&["Closer::Close", "web::Closed"])
    );
    assert_eq!(
        project.direct("store::open::Cache::Close"),
        exact(&["Closer::Close"])
    );
}

#[test]
fn go_functions_used_as_values_are_dependents() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("store::open::Validate"),
        exact(&["web::Checked"])
    );
    assert_eq!(
        project.direct("web::handler::Server::Handle"),
        exact(&["Server::Routes"])
    );
}

/// A package is one directory. The one below it is another, with names of its own.
#[test]
fn go_package_does_not_include_the_directories_below_it() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("web::handler::render"),
        exact(&["handler::pages"])
    );
    assert_eq!(
        project.direct("web::admin::admin::render"),
        exact(&["admin::Page"])
    );
}

#[test]
fn go_methods_of_a_generic_type_belong_to_the_type() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("store::list::List::Append"),
        exact(&["list::Fill"])
    );
}

/// An interface made of others is satisfied by a type with all of their methods, its own or
/// those of a type it embeds. `Broken` has only one of them.
#[test]
fn go_interface_embedding_another_is_linked_to_its_implementations() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("service::service::Service::Name"),
        exact(&["Base::Name", "Cache::Name", "service::Shutdown"])
    );
    assert_eq!(
        project.direct("service::service::Closer::Close"),
        exact(&[
            "Base::Close",
            "Broken::Close",
            "Cache::Close",
            "service::Shutdown"
        ])
    );
}

/// A function or type from outside the project can hand back one of the project's own when
/// it was given it. That isn't certain, so such a call is never `Exact`.
#[test]
fn go_values_passed_through_a_library_keep_their_callers() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("store::registry::Registry::Register"),
        vec![
            ("shared::UseCurrent".into(), "Probable".into()),
            ("shared::UseShared".into(), "Probable".into()),
        ]
    );
}

#[test]
fn go_generic_functions_keep_callers_that_state_the_types() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("store::convert::Convert"),
        exact(&["convert::One", "generic::Explicit"])
    );
    assert_eq!(
        project.direct("store::convert::One"),
        exact(&["generic::Explicit", "generic::Passed"])
    );
    assert_eq!(
        project.direct("store::convert::Converter::Run"),
        exact(&["generic::Explicit"])
    );
}

/// `min` is Go's own only where the package doesn't declare another.
#[test]
fn go_function_named_like_a_builtin_keeps_its_callers() {
    let project = Project::index("go_packages");
    assert_eq!(
        project.direct("tools::limits::min"),
        exact(&["limits::Shortest"])
    );
}

/// The members of a Kotlin value are followed through function results, lambdas, smart casts
/// and `by`, and those of a companion object belong to its class.
#[test]
fn kotlin_member_calls_follow_the_type_of_the_receiver() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::Cart::close"),
        exact(&[
            "Main::Shelf",
            "Main::companion",
            "Main::dollars",
            "Main::lambdas",
            "Main::narrowed",
            "Main::scoped",
            "Main::shelved",
        ])
    );
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::Clock::now"),
        exact(&["Main::matched"])
    );
}

/// `$$"..."` only fills in what follows two dollars.
#[test]
fn kotlin_strings_of_every_kind_are_read() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::Cart::total"),
        exact(&["Main::dollars", "Main::lambdas"])
    );
}

/// A lambda whose type names a receiver (`Checks.() -> Unit`) has that receiver's members at
/// hand, whether it is handed to a function or stored in a property of that type.
#[test]
fn kotlin_lambdas_with_a_receiver_reach_its_members() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::Checks::fail"),
        exact(&["Main::receivers", "Main::stated", "Shelf::local"])
    );
}

#[test]
fn kotlin_overloads_are_separate_symbols() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::Cart::of[(Row,Int)]"),
        exact(&["Cart::ofRow", "Main::companion"])
    );
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::Cart::of[(Row,List<Book>)]"),
        exact(&["Cart::of[(Row,Int)]"])
    );
}

/// `isEmpty` is declared for a `Cart` and for a `String`, and is imported under another name.
#[test]
fn kotlin_extensions_go_by_what_they_extend() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Extensions::isEmpty[Cart.()]"),
        exact(&["Main::chained", "Main::negated"])
    );
    assert!(project
        .direct("shop::src::main::kotlin::shop::Extensions::isEmpty[String.()]")
        .is_empty());
}

#[test]
fn kotlin_operators_and_delegates_count_as_callers() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::Cart::invoke"),
        exact(&["Main::invoked", "Shelf::current"])
    );
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Extensions::Setting::setValue"),
        exact(&["Shelf::current"])
    );
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Extensions::Provided::provideDelegate"),
        exact(&["Shelf::provided"])
    );
}

/// A call through the base may end up in any override, which isn't certain.
#[test]
fn kotlin_calls_through_a_base_reach_its_overrides_as_probable() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::State::next"),
        exact(&["Main::mixed"])
    );
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::State::CLOSED::next"),
        vec![("Main::mixed".into(), "Probable".into())]
    );
}

#[test]
fn kotlin_companion_functions_can_be_handed_on() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Cart::Cart::ofRow"),
        exact(&["Main::handedOn"])
    );
}

/// A property holding a function doesn't take a call whose arguments only fit the extension
/// function of the same name.
#[test]
fn kotlin_property_of_the_same_name_leaves_an_extension_its_callers() {
    let project = Project::index("kotlin_types");
    assert_eq!(
        project.direct("shop::src::main::kotlin::shop::Extensions::then"),
        exact(&["Extensions::twice"])
    );
}

/// Every pair of functions in `cart.position(of:)` and `cart.position(where:)` was one symbol, with
/// the callers of both. What a call names its arguments tells them apart.
#[test]
fn swift_overloads_are_told_apart_by_their_argument_labels() {
    let project = Project::index("swift_overloads");
    let cart = "Sources::Shop::Cart::Cart";
    assert_eq!(
        project.direct(&format!("{cart}::position[(of:)]")),
        exact(&["Checkout::open"])
    );
    // A closure behind the parentheses is given without its label.
    assert_eq!(
        project.direct(&format!("{cart}::position[(where:)]")),
        exact(&["Checkout::reopen"])
    );
    // Without labels, both are meant.
    assert_eq!(
        project.direct(&format!("{cart}::position")),
        exact(&["Checkout::open", "Checkout::reopen"])
    );
    // Only one takes any number of rows. The other two differ in nothing but types.
    assert_eq!(
        project.direct(&format!("{cart}::add[(_:_:)]")),
        exact(&["Checkout::fill"])
    );
    assert_eq!(
        project.direct(&format!("{cart}::add[(_: Row, at: Int)]")),
        vec![]
    );
}

#[test]
fn swift_initializers_are_read_and_called_by_their_type() {
    let project = Project::index("swift_overloads");
    let cart = "Sources::Shop::Cart::Cart";
    assert_eq!(
        project.direct("Sources::Shop::Helpers::checked"),
        exact(&["Cart::init[(rows:)]"])
    );
    assert_eq!(
        project.direct(&format!("{cart}::init[(rows:)]")),
        exact(&["Cart::init[(id:cached:)]", "Checkout::open"])
    );
    assert_eq!(
        project.direct(&format!("{cart}::init[(id:cached:)]")),
        exact(&["Checkout::reopen"])
    );
    // The type itself is used where it is made, as before.
    let users = project.direct(cart);
    assert_eq!(
        has(&users, "Checkout::reopen"),
        Some("Exact".to_string()),
        "{users:?}"
    );
}

#[test]
fn swift_code_in_properties_subscripts_and_deinitializers_is_read() {
    let project = Project::index("swift_overloads");
    for (called, caller) in [
        ("sum", "Cart::total"),
        ("describe", "Cart::note"),
        ("store", "Cart::note"),
        ("label", "Cart::isOpen"),
        ("sortRows", "Cart::sorted"),
        ("lookUp", "Cart::subscript"),
        ("fallback", "Cart::compare"),
    ] {
        let found = project.direct(&format!("Sources::Shop::Helpers::{called}"));
        assert_eq!(
            has(&found, caller),
            Some("Exact".to_string()),
            "{called}: {found:?}"
        );
    }
    // Inherited through a protocol.
    assert_eq!(
        project.direct("Sources::Shop::Basket::Labeled::tag"),
        exact(&["Priced::show"])
    );
    // Inherited from another file.
    assert_eq!(
        project.direct("Sources::Shop::Basket::Basket::close"),
        exact(&["Cart::deinit"])
    );
}

#[test]
fn swift_reading_a_computed_property_makes_a_dependent() {
    let project = Project::index("swift_overloads");
    assert_eq!(
        project.direct("Sources::Shop::Cart::Cart::note"),
        exact(&["Checkout::sheet"])
    );
}

/// `tokens[0]` parses like a call, and counted as one of any function named `tokens`.
#[test]
fn swift_subscript_is_not_a_call() {
    let project = Project::index("swift_overloads");
    assert_eq!(project.direct("Sources::Shop::Cart::Cart::tokens"), vec![]);
}

#[test]
fn swift_bare_call_goes_to_what_is_in_sight() {
    let project = Project::index("swift_overloads");
    // `count` is a parameter in `run`, and `a + count(of:)` is a call of `count`.
    assert_eq!(
        project.direct("Sources::Shop::Cart::Cart::count"),
        exact(&["Cart::compare"])
    );
    // `Printer` has a `sum` as well, which takes something else.
    assert_eq!(
        project.direct("Sources::Shop::Helpers::sum"),
        exact(&["Cart::total", "Printer::show"])
    );
    assert_eq!(
        project.direct("Sources::Shop::Checkout::Printer::checked"),
        vec![]
    );
    // A function inside another one is part of it.
    assert_eq!(
        project.direct("Sources::Shop::Helpers::tie"),
        exact(&["Crate::seal"])
    );
    assert_eq!(
        project.direct("Sources::Shop::Basket::Crate::strap"),
        vec![]
    );
    let loading = project.direct("Sources::Shop::Helpers::load");
    assert_eq!(
        has(&loading, "Checkout::each"),
        Some("Exact".to_string()),
        "{loading:?}"
    );
}

#[test]
fn swift_call_on_self_can_run_an_override() {
    let project = Project::index("swift_overloads");
    assert_eq!(
        project.direct("Sources::Shop::Basket::Basket::weigh"),
        exact(&["Basket::ship", "Crate::seal"])
    );
    assert_eq!(
        project.direct("Sources::Shop::Basket::Crate::weigh"),
        vec![("Basket::ship".to_string(), "Probable".to_string())]
    );
}

/// All constructors of a class were one symbol, `new` was no call, and what a constructor's
/// initializer list calls had no caller.
#[test]
fn cpp_constructors_are_told_apart_by_how_many_arguments_they_take() {
    let project = Project::index("cpp_overloads");
    let block = "include::slice::shop::Block::Block";
    assert_eq!(
        project.direct(&format!("{block}[(const Slice&)]")),
        exact(&["shop::Open"])
    );
    assert_eq!(
        project.direct(&format!("{block}[(const Slice&,int)]")),
        exact(&["shop::OpenLimited"])
    );
    assert_eq!(
        project.direct("include::slice::shop::Base::Base"),
        exact(&[
            "Block::Block[(const Slice&)]",
            "Block::Block[(const Slice&,int)]"
        ])
    );
    let slice = project.direct("include::slice::shop::Slice::Slice[(const char*,int)]");
    for caller in ["Slice::Slice", "shop::Local"] {
        assert_eq!(has(&slice, caller), Some("Exact".to_string()), "{slice:?}");
    }
    assert_eq!(
        project.direct("include::slice::shop::Slice::Slice[()]"),
        exact(&["shop::BlockTest.Limited"])
    );
}

#[test]
fn cpp_overloads_are_separate_symbols() {
    let project = Project::index("cpp_overloads");
    assert_eq!(
        project.direct("src::block::shop::Block::Read[(int)]"),
        exact(&["Block::Peek"])
    );
    assert_eq!(
        project.direct("src::block::shop::Block::Read[(int,int)]"),
        exact(&["Block::Read[(int)]"])
    );
    // Called in an initializer list.
    assert_eq!(
        project.direct("src::block::shop::measure[(const char*,int)]"),
        exact(&["Slice::Slice[(const char*,int)]"])
    );
    // Called to set a global, and in a test whose title has `::` in it.
    assert_eq!(
        project.direct("src::block::shop::measure[(const char*)]"),
        exact(&["block_test::measures: a:b", "shop::first"])
    );
    // A specialization's member isn't the general one's.
    let noted = project.direct("src::block::shop::note");
    for caller in [
        "Base::Base",
        "Block::Lock",
        "Writer::write[(int)]",
        "block_test::typed",
    ] {
        assert_eq!(has(&noted, caller), Some("Exact".to_string()), "{noted:?}");
    }
    assert_eq!(noted.len(), 4, "{noted:?}");
}

/// Every `TEST_F(...)` of a file was one function called `TEST_F`, and a Catch2 `TEST_CASE`
/// wasn't one at all.
#[test]
fn cpp_test_blocks_are_tests_of_their_own() {
    let project = Project::index("cpp_overloads");
    assert_eq!(
        project.direct("src::block_test::shop::BlockTest::Fill"),
        exact(&["shop::BlockTest.Empty", "shop::BlockTest.Limited"])
    );
    assert_eq!(
        project.direct("src::block::shop::Open"),
        exact(&["block_test::opens a block"])
    );
    let report = project.run(&["change", "change signature of shop::OpenLimited"], "");
    assert_eq!(report["tests"], 1);
}

#[test]
fn cpp_function_handed_on_by_address_is_used() {
    let project = Project::index("cpp_overloads");
    assert_eq!(
        project.direct("src::block::shop::DropBlock"),
        exact(&["shop::OpenLimited"])
    );
    // `std::sort` is the standard library's.
    assert_eq!(project.direct("src::block::shop::sort"), vec![]);
}

/// A default value stands in the header, and not where the function is defined.
#[test]
fn cpp_default_values_in_a_header_count() {
    let project = Project::index("cpp_overloads");
    assert_eq!(
        project.direct("src::report::shop::total"),
        exact(&["shop::Guarded", "shop::Summary"])
    );
}

/// Each `.cc` file can have a `static` function of the same name.
#[test]
fn cpp_static_functions_stay_in_their_file() {
    let project = Project::index("cpp_overloads");
    assert_eq!(
        project.direct("src::report::shop::Round"),
        exact(&["shop::Guarded"])
    );
    assert_eq!(
        project.direct("src::summary::shop::Round"),
        exact(&["shop::Summary"])
    );
}

#[test]
fn cpp_calls_between_overloads_and_past_other_scopes_are_found() {
    let project = Project::index("cpp_overloads");
    assert_eq!(
        project.direct("src::report::shop::widen"),
        exact(&["shop::widen[(short,int)]"])
    );
    // The parameter of a local class's constructor is called `target` too.
    assert_eq!(
        project.direct("src::report::shop::target"),
        exact(&["shop::Wrapped"])
    );
}

/// `@Setting(name: "limit") var limit = 3` calls an initializer, and gives it the 3 as well.
#[test]
fn swift_property_wrappers_are_constructed() {
    let project = Project::index("swift_overloads");
    let setting = "Sources::Shop::Wrapped::Setting::init";
    assert_eq!(
        project.direct(&format!("{setting}[(wrappedValue:name:)]")),
        exact(&["Wrapped::Panel"])
    );
    assert_eq!(
        project.direct(&format!("{setting}[(name:)]")),
        exact(&["Wrapped::Plain"])
    );
    assert_eq!(
        project.direct("Sources::Shop::Wrapped::Marked::init"),
        exact(&["Wrapped::Tagged"])
    );
}

/// The closures behind the parentheses are arguments too.
#[test]
fn swift_trailing_closures_are_given_to_the_call() {
    let project = Project::index("swift_overloads");
    assert_eq!(
        project.direct("Sources::Shop::Wrapped::Rule::init[(help:_:examples:)]"),
        exact(&["Rule::quietest", "Wrapped::loud"])
    );
    // The parser can't read this parameter's default value.
    assert_eq!(
        project.direct("Sources::Shop::Wrapped::located"),
        exact(&["Wrapped::locate"])
    );
}

/// `.standard` leaves out the type it is a member of.
#[test]
fn swift_members_without_their_type_are_used() {
    let project = Project::index("swift_overloads");
    let probable = |caller: &str| vec![(caller.to_string(), "Probable".to_string())];
    assert_eq!(
        project.direct("Sources::Shop::Wrapped::Rule::standard"),
        exact(&["Wrapped::applyAll"])
    );
    // Two of them, with an operator in between.
    for side in ["left", "right"] {
        assert_eq!(
            project.direct(&format!("Sources::Shop::Wrapped::Sides::{side}")),
            probable("Wrapped::both")
        );
    }
    let made = project.direct("Sources::Shop::Wrapped::Rule::init[(quiet:)]");
    assert_eq!(has(&made, "Wrapped::applyAll"), Some("Exact".to_string()));
    // Here the type is written next to it.
    assert_eq!(
        project.direct("Sources::Shop::Wrapped::Rule::spare"),
        exact(&["Wrapped::pick", "Wrapped::pickLater"])
    );
}

#[test]
fn cpp_code_behind_an_include_guard_is_read() {
    let project = Project::index("cpp_overloads");
    assert_eq!(
        project.direct("include::guarded::plain"),
        exact(&["guarded::guarded"])
    );
}

/// The dependents of `symbol` found with `confidence`, by their last name.
fn sure(project: &Project, symbol: &str, confidence: &str) -> Vec<String> {
    let found = project.direct(symbol).into_iter();
    let mut names: Vec<String> = found
        .filter(|(_, c)| c == confidence)
        .map(|(path, _)| path.rsplit("::").next().unwrap_or_default().to_string())
        .collect();
    names.sort();
    names
}

/// Every type here has a `scan()`. A call went to all of them, as `heuristic`, whatever it
/// was called on.
#[test]
fn swift_calls_go_to_the_type_they_are_made_on() {
    let project = Project::index("swift_receivers");
    let types = "Sources::Shop::Types";
    assert_eq!(
        sure(&project, &format!("{types}::Cart::scan"), "Exact"),
        [
            "byAlias",
            "byAnnotation",
            "byBinding",
            "byBound",
            "byCase",
            "byCast",
            "byChain",
            "byFallback",
            "byGeneric",
            "byGuard",
            "byLibraryExtension",
            "byLocalType",
            "byParameter",
            "byRequirement",
            "byResult",
            "byStatic",
            "byTuple",
            "byVariable",
            "own",
            "state",
        ]
    );
    assert_eq!(
        sure(&project, &format!("{types}::Row::scan"), "Exact"),
        [
            "each",
            "fetch",
            "rowByClosure",
            "rowByFirst",
            "rowByIndex",
            "rowByKey",
            "rowByLoop",
            "rowByNamedClosure",
            "rowByNumberedLoop",
            "rowByOwnClosure",
            "rowByPair",
            "rowBySubscript",
        ]
    );
    let shelf = [
        "ownProperty",
        "shelfByField",
        "shelfByOwnClosure",
        "shelfByRequirement",
        "shelfByShadow",
        "state",
    ];
    assert_eq!(
        sure(&project, &format!("{types}::Shelf::scan"), "Exact"),
        shelf
    );
    // The shelf can be a deep one.
    assert_eq!(
        sure(&project, &format!("{types}::DeepShelf::scan"), "Probable"),
        shelf
    );
    assert_eq!(
        sure(&project, &format!("{types}::String::scan"), "Exact"),
        ["text"]
    );
    // Only what nothing is known about can still be any of them.
    assert_eq!(
        sure(&project, &format!("{types}::Cart::scan"), "Heuristic"),
        ["<module>", "unknown"]
    );
}

/// What an attribute is given is wanted by the initializer of the type it makes.
#[test]
fn swift_members_without_their_type_are_used_in_attributes() {
    let project = Project::index("swift_receivers");
    let types = "Sources::Shop::Types";
    let plain = project.direct(&format!("{types}::Mark::plain"));
    assert_eq!(plain, exact(&["Use::Labels"]));
    assert_eq!(project.direct(&format!("{types}::Tint::plain")), vec![]);
    let load = project.direct(&format!("{types}::Cart::load"));
    assert_eq!(load, exact(&["Use::fetch"]));
    let make = project.direct(&format!("{types}::Cart::make"));
    assert!(make.contains(&("Use::byLocalType".to_string(), "Exact".to_string())));
}

/// A stored property or a case isn't indexed, but it doesn't hide a property that is: a case
/// can have the same name, and so can a type of another package.
#[test]
fn swift_properties_are_not_hidden_by_cases_of_the_same_name() {
    let project = Project::index("swift_receivers");
    let types = "Sources::Shop::Types";
    let label = project.direct(&format!("{types}::Tag::label"));
    let probable = |path: &str| vec![(path.to_string(), "Probable".to_string())];
    assert_eq!(label, probable("Use::tagLabel"));
    let code = project.direct(&format!("{types}::Ticket::code"));
    assert_eq!(code, probable("Use::ticketCode"));
    assert_eq!(project.direct(&format!("{types}::Titled::title")), vec![]);
    // Reading `raw` isn't a use of the function `raw(upTo:)`.
    let raw = project.direct(&format!("{types}::Tag::raw"));
    assert_eq!(raw, exact(&["Use::tagStart"]));
}

/// Where a type can't be worked out, the members of that name are still listed.
#[test]
fn swift_reads_are_kept_when_the_type_is_not_known() {
    let project = Project::index("swift_receivers");
    let size = "Sources::Shop::Types::Cart::size";
    assert_eq!(
        sure(&project, size, "Exact"),
        ["afterOperator", "besideOperator"]
    );
    assert_eq!(
        sure(&project, size, "Probable"),
        ["ofMappedFlag", "ofUnknownElements"]
    );
}

#[test]
fn swift_members_are_found_on_generic_parameters() {
    let project = Project::index("swift_receivers");
    let kind = sure(&project, "Sources::Shop::Types::Named::kind", "Exact");
    assert_eq!(kind, ["ofConstraint", "ofParameter", "ofType"]);
}

/// Every type can have an `init()`, so without the type `.init()` says nothing.
#[test]
fn swift_initializers_are_not_guessed_without_type_and_labels() {
    let project = Project::index("swift_receivers");
    let lamp = project.direct("Sources::Shop::Types::Lamp::init");
    assert_eq!(lamp, vec![]);
}

/// In code that can't be parsed, a name can be that of a parameter that isn't seen.
#[test]
fn swift_names_in_unparsed_code_are_not_followed() {
    let project = Project::index("swift_receivers");
    let scan = project.direct("Sources::Shop::Types::Cart::scan");
    let mut callers = scan.iter().map(|(caller, _)| caller.as_str());
    assert!(callers.any(|c| c.starts_with("Unread::")), "{scan:?}");
}

/// The library's own type can have a member that a protocol of the project adds, too.
#[test]
fn swift_members_added_to_library_types_are_not_certain() {
    let project = Project::index("swift_receivers");
    let end = project.direct("Sources::Shop::Types::Bounded::upperBound");
    let of = |name: &str| {
        let mut found = end.iter().filter(|(caller, _)| caller == name);
        found.next().map(|(_, confidence)| confidence.as_str())
    };
    assert_eq!(of("Use::windowEnd"), Some("Exact"));
    assert_eq!(of("Use::rangeEnd"), Some("Probable"));
}

#[test]
fn swift_types_inside_others_are_told_apart() {
    let project = Project::index("swift_receivers");
    let types = "Sources::Shop::Types";
    assert_eq!(
        project.direct(&format!("{types}::Cart::Options::apply")),
        exact(&["Options::reapply", "Use::options"])
    );
    assert_eq!(
        project.direct(&format!("{types}::Shelf::Options::apply")),
        exact(&["Use::inner"])
    );
}

#[test]
fn cpp_calls_go_to_the_type_they_are_made_on() {
    let project = Project::index("cpp_receivers");
    let types = "src::types::shop";
    assert_eq!(
        sure(&project, &format!("{types}::Cart::Scan"), "Exact"),
        [
            "ByAlias",
            "ByAuto",
            "ByCast",
            "ByChain",
            "ByCondition",
            "ByDereference",
            "ByHandle",
            "ByLambda",
            "ByLocalClass",
            "ByMove",
            "ByNearAlias",
            "ByParameter",
            "ByReference",
            "ByResult",
            "ByShared",
            "ByVariable",
        ]
    );
    assert_eq!(
        sure(&project, &format!("{types}::Row::Scan"), "Exact"),
        [
            "RowByIndex",
            "RowByIterator",
            "RowByLoop",
            "RowByMember",
            "RowByOperator",
            "RowByPair",
        ]
    );
    let shelf = [
        "ShelfByList",
        "ShelfByNamedLikeType",
        "ShelfByPointer",
        "ShelfByShadow",
    ];
    assert_eq!(
        sure(&project, &format!("{types}::Shelf::Scan"), "Exact"),
        shelf
    );
    assert_eq!(
        sure(&project, &format!("{types}::DeepShelf::Scan"), "Probable"),
        [&["SharedAlias"], &shelf[..]].concat()
    );
    assert_eq!(
        sure(&project, &format!("{types}::Cart::Scan"), "Heuristic"),
        ["Unknown"]
    );
    // Two headers give the name `Picked` to different types.
    for either in ["Cart", "Shelf"] {
        let callers = sure(&project, &format!("{types}::{either}::Scan"), "Probable");
        assert!(callers.contains(&"SharedAlias".to_string()), "{callers:?}");
    }
    let types = "include::types::shop";
    assert_eq!(
        project.direct(&format!("{types}::Cart::Options::Apply")),
        exact(&["shop::OptionsOf"])
    );
    assert_eq!(
        project.direct(&format!("{types}::Shelf::Options::Apply")),
        exact(&["shop::OptionsNamed"])
    );
}

/// Checks for each overload in `owner` which functions use it for sure.
fn check_overloads(project: &Project, owner: &str, expected: &[(&str, &[&str])]) {
    for (overload, callers) in expected {
        let found = sure(project, &format!("{owner}::{overload}"), "Exact");
        assert_eq!(found, *callers, "{overload}");
    }
}

#[test]
fn swift_overloads_are_chosen_by_the_types_of_arguments() {
    let project = Project::index("swift_argument_types");
    let store = "Sources::Shop::Types::Store";
    let expected: &[(&str, &[&str])] = &[
        ("find[(_: Row)]", &["findRow", "serveTwo"]),
        ("find[(_: String)]", &["findName"]),
        ("find[(_: Int)]", &["findNumber"]),
        ("seek[(_: Kind)]", &["seekKind", "seekPlain", "serveOne"]),
        ("seek[(_: Mark)]", &["seekMark", "seekStart"]),
        ("route[(_: Tag)]", &["routeOne"]),
        ("route[(_: [Tag])]", &["routeAll"]),
        ("pay[(_: Priced)]", &["payFruit"]),
        ("pay[(_: Row)]", &["payRow"]),
        ("feed[(_: Animal)]", &["feedAnimal"]),
        ("feed[(_: Cat)]", &["feedCat"]),
        ("mixed[(_: Row)]", &["mixedRow"]),
        ("mixed[(_: T)]", &["mixedName"]),
        ("run[(_: (Int) -> Void)]", &["runOne"]),
        ("run[(_: (Int, Int, Int) -> Void)]", &["runThree"]),
        ("run[(_: Handler)]", &["runHandler"]),
        ("serve[(_: async -> Void)]", &["serveTwo"]),
        ("serve[(_: async throws -> Void)]", &["serveOne"]),
        ("isOpen", &["readOpen"]),
        ("isOpen[(_:)]", &["askOpen"]),
        ("make[(_: Animal.Type)]", &["makeCat"]),
        ("make[(_: [String])]", &[]),
        ("cut[(_: Range<Int>)]", &["cutHalfOpen"]),
        ("cut[(_: ClosedRange<Int>)]", &["cutClosed"]),
        ("put[(_: ArraySlice<Row>)]", &[]),
        ("put[(_: [Row])]", &["putRows"]),
        ("sort[(by: KeyPath<Item, Int>)]", &["sortNumber"]),
        ("sort[(by: KeyPath<Item, String>)]", &["sortName"]),
        ("fill[(_: [Row])]", &["fillRows"]),
        ("fill[(_: [String])]", &["fillNames"]),
    ];
    check_overloads(&project, store, expected);
    check_overloads(
        &project,
        "Sources::Shop::Types::Label",
        &[
            ("init[(_: Row)]", &["labelRow"]),
            ("init[(_: String)]", &["labelText"]),
        ],
    );
    // What a function makes of a type it is given isn't what that has to conform to.
    let show = "Sources::Shop::Types::Item::show";
    assert_eq!(
        project.direct(show),
        [("Use::readDecoded".to_string(), "Probable".to_string())]
    );
    // What isn't known could be any of them.
    for taken in ["Row", "String", "Int"] {
        let overload = format!("{store}::find[(_: {taken})]");
        assert_eq!(sure(&project, &overload, "Probable"), ["findUnknown"]);
    }
}

#[test]
fn cpp_overloads_are_chosen_by_the_types_of_arguments() {
    let project = Project::index("cpp_argument_types");
    let shop = "src::types::shop";
    let expected: &[(&str, &[&str])] = &[
        ("Store::Find[(const Row&)]", &["FindHandle", "FindRow"]),
        (
            "Store::Find[(const Slice&)]",
            &["FindResult", "FindString", "FindText"],
        ),
        ("Store::Seek[(int)]", &["SeekNumber"]),
        ("Store::Seek[(const Key&)]", &["SeekKey"]),
        ("Store::Write[(bool)]", &["WriteFlag"]),
        ("Store::Write[(double)]", &["WriteNumber"]),
        ("Store::Write[(const std.string&)]", &["WriteString"]),
        ("Store::Feed[(const Base&)]", &["FeedDerived"]),
        ("Store::Feed[(const Row&)]", &[]),
        ("Store::Hold[(Row*)]", &["HoldRow"]),
        ("Store::Hold[(Key*)]", &["HoldKey"]),
        ("Store::Any[(const T&)]", &["AnyNumber"]),
        ("Store::Any[(const Row&)]", &["AnyRow"]),
        ("Store::Tie[(const std.vector<const void*>&)]", &["TieAll"]),
        ("Store::Tie[(const std.string&)]", &[]),
        ("Store::Fill[(const std.vector<Row>&)]", &["FillRows"]),
        ("Store::Fill[(const std.vector<Key>&)]", &[]),
        ("Slice::Slice[(const char*)]", &["SliceOfText"]),
        ("Slice::Slice[(const std.string&)]", &["SliceOfString"]),
    ];
    check_overloads(&project, shop, expected);
    for taken in ["Row", "Slice"] {
        let overload = format!("{shop}::Store::Find[(const {taken}&)]");
        assert_eq!(sure(&project, &overload, "Probable"), ["FindUnknown"]);
    }
}

/// Nothing in this project has a type to follow: no results, fields or interfaces.
#[test]
fn go_calls_are_found_where_no_function_gives_anything() {
    let project = Project::index("go_only_functions");
    assert_eq!(project.direct("main::setUp"), exact(&["main::init"]));
    assert_eq!(project.direct("run::run"), exact(&["main::main"]));
}

/// The grammar doesn't know `is Box if box.isFull() ->`, and lost the whole file over it.
#[test]
fn kotlin_guards_in_a_when_are_read() {
    let project = Project::index("kotlin_when_guards");
    for (symbol, callers) in [
        ("Shop::Box::open", &["Use::after", "Use::openAll"][..]),
        ("Shop::Box::isFull", &["Use::openAll"]),
        ("Shop::Bag::open", &["Use::openAll"]),
        ("Shop::allowed", &["Use::openAll", "Use::plain"]),
        ("Shop::label", &["Use::openAll", "Use::plain"]),
    ] {
        assert_eq!(project.direct(symbol), exact(callers), "{symbol}");
    }
}

/// `@Test` makes a function a test wherever it stands, and whatever its name.
#[test]
fn swift_testing_functions_are_tests() {
    let project = Project::index("swift_testing");
    let report = project.run(&["change", "change signature of Prices::price"], "");
    let mut tests: Vec<&str> = report["affected_tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["path"].as_str().unwrap())
        .collect();
    tests.sort_unstable();
    let suite = "Prices::PriceTests";
    let expected = [
        format!("{suite}::each"),
        format!("{suite}::onMain"),
        format!("{suite}::plain"),
        "Prices::free".to_string(),
    ];
    assert_eq!(tests, expected);
}

/// Only what uses this field, not everything that uses its type.
#[test]
fn removing_a_field_reaches_what_uses_it() {
    let email = ["given", "made", "nested", "typed", "written"];
    for (language, module) in [
        ("go", "shop"),
        ("kotlin", "shop"),
        ("swift", "shop"),
        ("cpp", "shop"),
    ] {
        let project = Project::index(&format!("fields/{language}"));
        let users = |change: &str| {
            let report = project.run(&["change", change], "");
            let direct = report["direct"].as_array().unwrap().clone();
            let mut found: Vec<String> = direct
                .iter()
                .map(|d| {
                    let path = d["path"].as_str().unwrap();
                    let path = path.strip_prefix(&format!("{module}::")).unwrap_or(path);
                    assert_eq!(d["confidence"], "Exact", "{language}: {change}: {path}");
                    path.to_string()
                })
                .collect();
            found.sort();
            found
        };
        let (wanted, name, owner) = match language {
            "go" => ("User.Email", "User.Name", "Shop.Owner"),
            _ => ("User.email", "User.name", "Shop.owner"),
        };
        let mut expected = email.map(str::to_string).to_vec();
        if language == "cpp" {
            expected.insert(0, "User::size".to_string());
        }
        assert_eq!(users(&format!("remove field {wanted}")), expected);
        assert!(users(&format!("remove field {name}")).contains(&"other".to_string()));
        assert_eq!(users(&format!("remove field {owner}")), ["nested"]);
        assert_eq!(
            users(&format!("remove field Firm.{}", &wanted[5..])),
            ["firm"]
        );
        if matches!(language, "kotlin" | "swift") {
            let case = if language == "kotlin" { "RED" } else { "red" };
            assert_eq!(users(&format!("remove variant Color::{case}")), ["red"]);
        }
    }
}

#[test]
fn swift_overloads_differing_in_async_are_told_apart() {
    let project = Project::index("swift_effects");
    check_overloads(
        &project,
        "Sources::Shop::Store",
        &[
            ("load[(_: Int)]", &["loadNow"]),
            ("load[(_: Int) async]", &["loadLater"]),
            ("work[(_: (Row) -> Void)]", &["workNow"]),
            ("work[(_: (Row) async -> Void)]", &["workLater"]),
        ],
    );
}

#[test]
fn swift_self_in_an_extension_has_its_element_type() {
    let project = Project::index("swift_effects");
    let expected = ["scanEach", "scanLast", "scanOne"];
    assert_eq!(
        sure(&project, "Sources::Shop::Row::scan", "Exact"),
        expected
    );
    assert_eq!(project.direct("Sources::Shop::Other::scan"), []);
}

/// Only `main.swift` has code outside every declaration.
#[test]
fn swift_code_behind_a_syntax_error_belongs_to_the_declaration_in_front() {
    let project = Project::index("swift_effects");
    let stamp = "Sources::Formatter::Formatter::stamp";
    assert_eq!(sure(&project, stamp, "Probable"), ["indent"]);
    let swap = "Sources::Formatter::Formatter::swap";
    assert_eq!(sure(&project, swap, "Probable"), ["indent"]);
}

#[test]
fn cpp_overloads_differing_in_const_and_references_are_told_apart() {
    let project = Project::index("cpp_qualifiers");
    let expected: &[(&str, &[&str])] = &[
        ("front[()]", &["changes", "owns", "poke"]),
        ("front[() const]", &["loops", "peek", "points", "reads"]),
        ("take[() const&]", &["keeps"]),
        ("take[() &&]", &["moves"]),
        ("write[(T const&)]", &["number"]),
        ("write[(bool)]", &["flag"]),
        ("write[(double)]", &[]),
    ];
    check_overloads(&project, "buffer::Buffer", expected);
    let either = sure(&project, "buffer::Buffer::front[() const]", "Probable");
    assert_eq!(either, ["unknown"]);
}

/// `shop::format` could be the member of a type as far as the names went, and a bare `printf`
/// was the project's own for certain.
#[test]
fn cpp_names_in_a_namespace_a_macro_opens_are_no_members() {
    let project = Project::index("cpp_macro_namespace");
    let format = "format::format";
    assert_eq!(sure(&project, format, "Probable"), ["free_function"]);
    assert_eq!(project.direct("format::formatter::format"), []);
    let printf = "format::printf";
    assert_eq!(sure(&project, printf, "Probable"), ["by_namespace"]);
    assert_eq!(sure(&project, printf, "Heuristic"), ["by_library"]);
}

/// The one specialization that writes a constructor was taken for the only one there is.
#[test]
fn cpp_a_constructor_of_one_specialization_is_not_certain() {
    let project = Project::index("cpp_specializations");
    let constructor = "lists::Printer::Printer";
    assert_eq!(sure(&project, constructor, "Exact"), Vec::<String>::new());
    assert_eq!(sure(&project, constructor, "Probable"), ["print_number"]);
}
