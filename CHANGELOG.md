# Changelog

All notable changes to `impact` are documented here. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.15.0] - 2026-12-24

### Changed

- Go, Kotlin, Swift and C++: `remove field User.email` reports what reads, writes or sets that
  field, not everything that uses `User`. The types in front of it are followed the same way
  as for calls. A field the index doesn't know still gives everything that uses the type. In
  Kotlin and Swift, `remove variant Color::RED` works for enum cases.
- Swift and C++: a call or property read goes to the type its receiver has, followed through
  variables, function results, properties, closures, generics, casts, smart pointers,
  iterators, aliases and inheritance in any file of the project. `cart.add(row)` used to go to
  every `add` that takes such arguments.
- Swift and C++: a call goes to the overloads whose parameters can be what it gives. The types
  of arguments are compared, with subtypes, literals, enum cases, key paths and how many
  parameters a closure has in Swift, and with constructors, `operator` conversions and numbers
  in C++. A call used to go to every overload with as many parameters and the same labels.
- Python, TypeScript, JavaScript and Rust: the same goes for these. A method call or a field
  goes to the type it is used on, followed through imports, annotations, inferred variables,
  function results, closures, generics, traits, base classes and re-exports. What a type from
  the standard library gives is known for the common ones. A call through a trait reaches the
  functions that implement it as `probable`.
- Python, TypeScript and Rust: fields are indexed, and `remove field User.email` reports what
  reads, writes or sets that field.
- On 200 functions each of six Python, TypeScript and Rust projects, this version finds 4,368
  of 4,493 callers, and 0.14.0 finds 4,294 of 4,492. Right `exact` callers went from 2,784 to
  3,893, and wrong callers listed as `probable` or `heuristic` from 9,122 to 1,595.
- On 200 functions each of six Swift and C++ projects, 0.14.0 and this version both find 99%
  of the real callers. Right `exact` callers went from 1,272 to 3,386, and wrong callers
  listed as `probable` or `heuristic` from 6,424 to 1,262.
- Indexing reads files on every core and writes them down in batches: 1.0 seconds instead of
  2.2 for the 196 files of SwiftFormat, 0.7 instead of 1.6 for ripgrep, 1.9 instead of 6.0
  for Zod.
- Swift: functions that differ only in `async`, or in a parameter that is an `async` function,
  are told apart by whether the call awaits. Their paths say it: `load[(_: Int) async]`. In
  C++ the same goes for `const`, `&` and `&&` behind the parameters (`front[() const]`), and
  a template that takes any type is preferred to an overload that has to convert.
- C++: `shop::format()` is no longer listed as a possible call of a type's member `format`
  when a macro opens the namespace, and a bare `printf()` is no longer a certain call of a
  project's own function of that name.
- C++: a member that only a specialization of a template has (`struct formatter<Row>`) is
  `probable` rather than `exact`, as the name `formatter` doesn't say which one is used.
- Swift: `.init()` or `.init(x)` is no longer listed as a possible call of every type's
  initializer when the type can't be worked out.

### Fixed

- Rust: functions with a body inside a trait are indexed, and uses through a crate that
  another one passes on (`pub extern crate store_core as store;`) are found.
- Python: names passed on in `__all__` or under a second name, and what a pytest fixture
  gives, are followed. Calls right in a class body belong to the class.
- TypeScript: default and namespace re-exports are followed, and so is what
  `await import('./shop')` gives. Object literals count as the type they have to have.
- TypeScript: files with `export type *`, `in` and `out` on type parameters, or signatures
  without `;` no longer lose the code behind them.
- `impact index --force` left no mark of its version, so the next run indexed everything again.
- Swift: `self` in `extension Collection<Row>` or `extension Array where Element == Row` has
  elements of that type, so calls on them are found.
- Swift: code behind a spot the parser can't read belongs to the function it is in, not to the
  file.
- Swift: a computed property is found when an enum case, or a type of the same name in
  another package, has a stored member called the same.
- Swift: reading a property no longer counts as a use of a function with the same name.
- Swift: functions marked `@Test` are tests.
- Kotlin: a guard in a `when` (`is Box if box.full ->`) no longer loses the rest of the file.
- Go: calls inside a project that declares only functions without results are found.

## [0.14.0] - 2026-12-24

### Added

- The GitHub Action has a `v1` tag: `uses: AncientiCe/impact-rs@v1`.
- `scripts/accuracy` measures `impact` against language servers on twenty open-source
  projects.
- Go: a function or method used as a value (`Run: serve`, `mux.Handle("/", s.handle)`) is
  now a dependent, also in a package-level variable.
- Go: an interface that embeds others is linked to the types implementing it, and a type
  counts the methods it gets from the types it embeds.
- Kotlin: objects, companion object members, the members of enum entries, and properties that
  run code (a getter, a `by` delegate, a call as the initial value) are indexed. A companion's
  members belong to its class: `Cart::of`.
- Kotlin: operators and delegates count as callers of the `operator` functions behind them
  (`invoke`, `getValue`, `provideDelegate`), and so do functions handed on as `Cart::of`.
- Swift: initializers, `deinit`, subscripts, protocols and properties that run code are
  indexed, and what they call counts. `Cart(rows: rows)`, `.init(rows: rows)` and
  `@Setting(name: "limit") var limit = 3` are calls of the initializer they fit. Reading a
  computed property, `cart.total` or `.standard`, makes a dependent.
- C++: `new Block(contents)`, `Block block(contents)` and a constructor's initializer list
  are calls of the constructor they fit, and a function handed on (`&DropBlock`) is used.
- C++: each GoogleTest `TEST(...)` and Catch2 `TEST_CASE("...")` or `SCENARIO("...")` block is
  a test of its own, named `BlockTest.Empty` or by its title, and listed as an affected test.

### Changed

- Kotlin: a call goes to the function the receiver's type has, followed through function
  results, properties, smart casts, lambdas and their receivers, generics, extensions and
  inheritance in any file of the project. Imports go by package, not by folder. On 200
  functions each of three projects, the share of real callers in Kotlin files found went from
  71-93% to 98-100%, the share of `exact` ones that are right from 77-97% to 99-100%, and the callers
  listed as `heuristic` from 2,750 to 13.
- Kotlin: overloads and extension functions of one name are separate symbols, shown as
  `Cart::of[(Row,Int)]` and `isEmpty[Cart.()]`. `Cart::of` in `--change` still means all of
  them.
- Go: `go.mod` is read, so an import means exactly the directory it names. Imports from
  outside the project no longer match a folder or file of the same name: every use of the
  standard library's `context.WithValue` counted as an `exact` caller of a project's own
  `context.go`.
- Go: a method call goes to the type its receiver has, followed through function results,
  fields, variables, ranges and embedded types in any file of the project. Such calls are now
  `exact`, where most were `probable` or `heuristic` guesses by name. On 200 functions each of
  four projects, the callers listed as `heuristic` went from 1,044 to 36, while the share of
  real callers found went from 93-100% to 100%.
- Swift and C++: a name goes to what the code there can see: a member of the types around it
  or of what they extend, a function outside every type, or a member of the type or namespace
  in front of it. Together with the changes below, on 200 functions each of six projects, the
  share of real callers found went from 32-93% to 95-100%.
- Swift and C++: overloads are separate symbols, shown as `Cart::index[(of:)]` and
  `Block::Read[(int,int)]`. A call goes to those that take its argument labels, or in C++ as
  many arguments as it has. `Cart::index` in `--change` still means all of them.
- An index built by an earlier version is rebuilt on the next `impact index`.

### Fixed

- Swift: `tokens[index]` is no longer a call of a function named `tokens`.
- C++: code behind an include guard or any other `#if` is indexed, and so is code in
  `extern "C"`. Macros in a declaration (`class LEVELDB_EXPORT Slice`,
  `void Lock() LOCKS_REQUIRED(mutex_)`) no longer hide it or get taken for functions.
- A source file that isn't valid UTF-8 no longer stops the whole project from being indexed.
- Go: a package no longer includes the packages in the folders below it.
- Go: methods of a generic type (`func (l *List[T]) Append`) belong to the type, not to its
  parameter `T`, and every type in a `type ( ... )` group is indexed.
- Rust: functions of one name on one type are no longer merged into one. A type's
  `From<String>` and `From<&str>`, or its `Display` and `Debug`, are now separate symbols,
  shown as `Body::from[From<String>]`. A call goes to the one that takes its argument's type
  when the code states it, and to all of them as `probable` when it doesn't. `Body::from` in
  `--change` still means all of them.
- Rust: functions in an `impl` that a `macro_rules!` writes for a named type
  (`impl From<$ty> for Body`) are indexed. Calls to them went to the hand-written `impl`
  beside it as `exact`.
- Rust: a dependency from outside the project (`cookie::CookieJar`) is no longer
  taken for a module of the project with the same name.
- Kotlin: a negated call (`!cart.isEmpty()`) keeps its receiver, and `context(...)` parameters
  and `$$"..."` strings no longer hide the code around them.
- The GitHub Action works on Windows runners. It needed `unzip`, which they don't have.

## [0.13.0] - 2026-12-23

Every entry below comes from comparing `impact` with each language's own tooling
(rust-analyzer, Pyright, the TypeScript language server) on open-source projects. On 200
functions per project, the share of real callers found went from 65% to 98% on httpx, 58%
to 97% on Flask, 77% to 95% on Hono, 79% to 97% on Zod, 94% to 97% on ripgrep and 80% to
99% on axum. (Corrected after the release: the figures first given here came from the
functions the fixes were made on. These come from a new sample. See `scripts/accuracy`.)

### Added

- Classes and interfaces: extending or implementing one is now a dependency on it, a method
  a class inherits resolves to the class that declares it, and a call through an interface
  or base class reaches the methods that implement it, as `probable`. (TypeScript, Python)
- Constructing a class (`new Order()`, `Order()`) is now a dependency on the class and on
  its constructor. (TypeScript, Python)
- Reading a getter or `@property` is now a dependency on it. (TypeScript, Python)
- A function or class used as a value (a callback, a decorator, a type annotation, an
  object property) is now a dependency on it. (TypeScript, Python, and in more places than
  before in Rust)
- The type of a parameter, local variable or field, where the code states it, now decides
  which type's method a call reaches. (Rust, TypeScript, Python)
- TypeScript: imports of a monorepo's own packages by name (`@shop/core`) resolve to the
  package's `src/`, and `export * as ns` and `export { ns }` are followed.
- Python: names a package's `__init__.py` imports are followed to where they are defined.

### Changed

- A method call on a receiver of unknown type whose name a built-in type also has (`get`,
  `map`, `items`, `push`) is now `heuristic` even when the project has one method of that
  name. It used to be `probable`, and was usually wrong.
- An index built by an earlier version is rebuilt on the next `impact index`.

### Fixed

- `impact diff` counted a diff's unchanged context lines as changes, so with a plain
  `git diff` the functions next to a change were reported as changed themselves, and left
  out of the callers.
- `impact diff` on a line inside a method no longer counts the whole class as changed.
- Rust: a crate in a folder of its own name (`axum/` holding `axum`) lost the calls between
  its own modules.
- Rust: `self.method()`, `Self::f()`, `Type::<T>::f()`, calls in match guards and in
  macros, imports inside functions, and re-exports of other crates (`pub use grep_printer
  as printer`) resolve.
- TypeScript: an interface and a constant of the same name (`interface User`, `const User`)
  are one symbol. They used to be two under one path, and which of them got the callers
  changed from one index to the next.
- TypeScript: calls inside a closure bound to a local (`const make = () => build()` in a
  `describe` block) were dropped.
- TypeScript: abstract classes were not indexed, and neither were class fields holding an
  arrow function as methods.
- TypeScript: a default import of a module without a default export matched the default
  exports of the modules below it.
- Python: calls inside a nested `def` or a lambda belong to the function around it.

## [0.12.11] - 2026-12-23

### Added

- A GitHub Action (`uses: AncientiCe/impact-rs@master`) that comments on a pull request
  with the callers, API routes, events, database tables and tests its changes reach, and
  updates that comment on every push.
- `impact diff --markdown` prints the report as markdown sized for a pull request comment.

### Fixed

- Updated `serde_json` for RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659,
  and replaced the yanked `serde` 1.0.229.

## [0.12.10] - 2026-12-01

### Fixed

- Go: a method called on a constructor's result now resolves through the constructor's
  package. That covers a local bound to one (`w := worker.New(..)`, then `w.Run(ctx)`,
  goroutine closures included), one built through builder methods
  (`w := worker.New(..).WithMetrics(..)`), and a call chained on it (`New(..).Run(ctx)`). These used
  to match the method by name only, which put them in the heuristic tier whenever another
  type had a method of that name, so `--min-confidence probable` or `exact` dropped them.
  ([#27](https://github.com/AncientiCe/impact-rs/issues/27))
- Go: a parameter or local of one function no longer decides the type of a same-named
  value in another function of the same file. A `report(w io.Writer)` used to send
  `main`'s `w.Run()` to package `io`, and the call was then dropped as outside the project.
  ([#27](https://github.com/AncientiCe/impact-rs/issues/27))

## [0.12.9] - 2026-12-01

### Fixed

- Rust/axum: every `.route(..)` in a chained router
  (`Router::new().route(a).route(b).with_state(s)`) is now reported under API. Only the
  outermost call of a method chain used to be checked, so any route followed by another
  call in the chain was dropped, which in practice meant most of a router's routes. A
  verb written with its path (`axum::routing::put(create)`) now counts as a verb too.
  ([#26](https://github.com/AncientiCe/impact-rs/issues/26))
- Rust/axum: a route whose handler is declared beside the router is now tied to that
  handler alone. The handler was matched by bare name, so `post(search)` attached the
  route to every symbol named `search` in the project.
  ([#26](https://github.com/AncientiCe/impact-rs/issues/26))
- Rust: a method call through any struct field (`s.semantic.search(..)`), not only
  `self.field`, now resolves through the field's declared type. A field typed with a
  module path (`semantic: semantic::Engine`) resolves to that module. This covers app
  state reached through a closure parameter handed to a helper (`app.blocking(|s| ..)`),
  which used to match by method name only and drop to the heuristic tier.
  ([#26](https://github.com/AncientiCe/impact-rs/issues/26))

### Changed

- Dropped the `homepage` manifest key, which only repeated `repository` and now draws
  a cargo warning.

## [0.12.8] - 2026-11-27

### Fixed

- Rust: a fully qualified call to an associated function through a re-exported type
  (`store_core::Store::open(..)` with no `use`, where the crate root has
  `pub use store::*;` or `pub use store::Store;`) now reports the caller. The path
  names the type at the crate root while the type is declared one module down, and the
  type segment used to be read as a module, so nothing matched. The type now stays with
  the function name and still narrows the match: a same-named `Cache::open` in the same
  crate isn't reached. The same applies to such a path passed as a value
  (`.map(store_core::Store::open)`).
  ([#25](https://github.com/AncientiCe/impact-rs/issues/25))

## [0.12.7] - 2026-11-19

### Fixed

- TypeScript/JavaScript: a method call on an imported object constant (`store.get()`,
  `store.update(...)`, where `export const store = { get, set, update }`) now makes the
  caller a dependent of the module that exports it. The object's properties aren't
  symbols of their own, so the call used to resolve to nothing, and a module whose
  callers only used member calls reported an empty blast radius. The receiver binding
  now gets a reference edge, the same one passing `store` as a value already got.
  ([#24](https://github.com/AncientiCe/impact-rs/issues/24))

## [0.12.6] - 2026-11-17

### Fixed

- C++: a preprocessor conditional in the middle of an expression
  (`if (\n#ifdef A\n x != 1 &&\n#endif\n y)`) no longer hides the rest of the file. The
  parser can't read a directive inside an expression, and the statement used to swallow
  the closing braces after it, so every later function in that file lost its symbol and
  its calls, including calls behind `#ifdef FEATURE`, vanished from the call graph while
  the report still looked complete. When a file has parse errors, impact now also reads
  it with every branch of each `#if`/`#ifdef`/`#else` visible and keeps that reading if it
  has fewer errors. Files that already parse cleanly are unchanged.
  ([#23](https://github.com/AncientiCe/impact-rs/issues/23))
- TypeScript/JavaScript: the trap methods of a handler written inline in `new Proxy(...)`
  (`get`, `apply`, ...) are no longer indexed as functions, so untyped `map.get()` or
  `fn.apply()` calls elsewhere in the project no longer resolve to them and list unrelated
  modules as probable callers of the file that builds the proxy. Calls inside a trap now
  count as calls from the function that creates the proxy.
  ([#18](https://github.com/AncientiCe/impact-rs/issues/18))
- TypeScript/JavaScript: `fn.apply(...)`, `fn.call(...)` and `fn.bind(...)` on an untyped
  receiver, and calls on built-in namespaces such as `Reflect`, `Object` and `Math` that
  the file doesn't import or declare, no longer link to a project function that shares
  the member's name.
  ([#18](https://github.com/AncientiCe/impact-rs/issues/18))
- Rust: a function handed on as a value instead of called — `.map(render_row)` through
  an import, `let f = render_row;`, or a `module::function` path inside macro arguments
  such as `format!(..)` — is now reported as a dependent of that function, so
  `change signature of` lists it next to the direct call sites.
  ([#20](https://github.com/AncientiCe/impact-rs/issues/20))
- Rust: paths that start with more than one `super` (`super::super::format::render_row`),
  in code or in a `use`, now climb one module per `super` instead of resolving to a
  module that doesn't exist.
  ([#20](https://github.com/AncientiCe/impact-rs/issues/20))
- Rust: `self.method()` now reaches a method defined in another module's `impl` block for
  the same type (`impl Session` split across `session.rs` and `session_auth.rs`), so the
  calling method is reported as a dependent instead of the call being dropped. The lookup
  is narrowed to that type, so a same-named method on another type isn't matched.
  ([#21](https://github.com/AncientiCe/impact-rs/issues/21))
- TypeScript/JavaScript: `Date.now()` and calls on the other built-in globals (`Map`,
  `Set`, `Error`, `RegExp`, `BigInt`, ...) that a file doesn't import or declare no longer
  link unrelated modules through a same-named symbol such as `const now = Date.now()`.
  ([#22](https://github.com/AncientiCe/impact-rs/issues/22))

## [0.12.5] - 2026-11-10

### Changed

- Upgrade bundled SQLite via rusqlite 0.41.1 / libsqlite3-sys 0.39.1 to address
  RUSTSEC-2026-0459 (a crafted database/WAL pair could expose process memory).
  Building from source now requires Rust 1.89 or newer.

### Fixed

- TypeScript: calls inside a default-exported function with no name
  (`export default (options) => async (dispatch) => { ... }`, the shape of a redux thunk
  factory) are attributed to that function, registered as `default`, instead of to the file's
  module scope. A module scope runs in every file that loads the module, so one call there
  made the whole chain of importers a dependent: on a large app a single such file put about
  nine hundred entries into one diff report. A default import of such a module now resolves
  to the function too.

- Go: SQL literals passed to `Exec`, `Query`, and `QueryRow` (including `Context`
  variants) now contribute table names to file and symbol database reports. Multiline
  raw strings, interpreted strings, and SQL comments are supported.
  ([#17](https://github.com/AncientiCe/impact-rs/issues/17))

- TypeScript: a module-level object literal (`const defaultOptions = { ... }`,
  including `as const` and `satisfies`) is now indexed, so a file that imports it and
  passes it as `screenOptions={defaultOptions}` is reported as a dependent instead of
  the module showing none. Spreading it into another object
  (`{ ...defaultOptions, detachPreviousScreen: true }`) counts as well.
  ([#16](https://github.com/AncientiCe/impact-rs/issues/16))
- TypeScript: code that navigates to a screen by its route name is now reported as
  depending on that screen. `navigation.navigate(Screens.Detail)`, `popTo`, `push`,
  `replace`, `jumpTo` and `navigate('Detail')` link to the component registered under that
  name, whether it is registered with `<Stack.Screen name=... component={...} />` or in a
  static `screens: { Detail: { screen: DetailScreen } }` config. A registration shows up in
  reports as a `route:<name>` entry. Specs that register a stub screen do not count as
  registrations, and a method like `push` only counts on a receiver named like a
  navigation object, so `tags.push('Detail')` is not navigation. Nested navigation
  (`navigate('Root', { screen: 'Detail' })`) is not followed. ([#16](https://github.com/AncientiCe/impact-rs/issues/16))

## [0.12.4] - 2026-10-20

### Fixed

- Go: a type imported from another package and only named, never called, now counts as
  a dependency. That covers a struct field (`Svc source.Service`), a parameter or
  result, a composite literal, and an interface method signature. Renaming or moving the
  type now reports those places instead of no dependents.
  ([#15](https://github.com/AncientiCe/impact-rs/issues/15))

## [0.12.3] - 2026-10-19

### Fixed

- TypeScript: a default export wrapped in a higher-order component
  (`export default memo(List)`, `export default withTheme('card', styles)(Card)`) now
  resolves to the wrapped component, so a file that imports it by default and renders
  `<Card />` is reported as its caller. ([#14](https://github.com/AncientiCe/impact-rs/issues/14))

## [0.12.2] - 2026-10-15

### Security

- rustls bumped to 0.23.46, fixing RUSTSEC-2026-0346, -0347, -0348 and -0349. The
  temporary `cargo audit` ignores for them are removed.

## [0.12.1] - 2026-10-15

### Fixed

- TypeScript: an import of a name a module exports under an alias
  (`export { scheduled as inner }`) now reaches the aliased function, not an unexported
  local that happens to share the public name. Calls inside the module still reach its own
  declaration. ([#13](https://github.com/AncientiCe/impact-rs/issues/13))

## [0.12.0] - 2026-10-12

### Added

- `impact install --client gemini` registers the MCP server with Gemini CLI
  (`~/.gemini/settings.json`, or `.gemini/settings.json` with `--scope project`) and adds
  the rule as a managed block in `GEMINI.md`. `uninstall` and `doctor` cover it too.
- `impact install --client kiro` registers the MCP server with Kiro
  (`~/.kiro/settings/mcp.json`, or `.kiro/settings/mcp.json` with `--scope project`) and
  writes the rule as an always-included steering file, `.kiro/steering/impact.md`.
- `impact install --client windsurf` registers the MCP server in
  `~/.codeium/windsurf/mcp_config.json` and adds the rule as a managed block in Windsurf's
  global rules (`memories/global_rules.md`), or with `--scope project` as an always-on
  workspace rule, `.windsurf/rules/impact.md`.
- `impact install --client opencode` registers the MCP server as a local server in
  OpenCode's `~/.config/opencode/opencode.json` (or the project's `opencode.json` with
  `--scope project`) and adds the rule as a managed block in `AGENTS.md`.
- `impact install --client vscode` registers the MCP server with VS Code (GitHub Copilot)
  in the user profile's `mcp.json`, or `.vscode/mcp.json` with `--scope project`, and
  writes the rule as an instructions file applied to every file
  (`prompts/impact.instructions.md` in the profile, or
  `.github/instructions/impact.instructions.md`). `mcp.json` is edited in place, so
  comments and formatting in it survive install and uninstall.
- `impact install --client zed` registers the MCP server under `context_servers` in Zed's
  `settings.json`, keeping its comments. With `--scope project` it also adds the rule as a
  managed block in the rules file Zed reads for that project (the first of `.rules`,
  `.cursorrules`, …, `AGENTS.md`, `CLAUDE.md`, `GEMINI.md` that exists, else a new
  `AGENTS.md`). Zed has no user-level rules file, so a user-scope install adds no rule.
- `--client all` now also reaches agents beyond the original four, but only those whose
  config directory already exists (`~/.gemini`, `~/.kiro`, `~/.codeium/windsurf`,
  `~/.config/opencode`, VS Code's user profile, Zed's config folder), so a default
  install never creates config folders for tools you don't use.

### Changed

- `impact doctor --json` reports `rule_path` as `null` for a client with no rule file at
  the chosen scope (Zed at user scope), and the human output omits its rule line.

## [0.11.14] - 2026-10-11

### Changed

- README rewritten for first-time users: a two-minute quick start using the installed
  binary, a per-language support matrix, a guide to reading a report and its confidence
  tiers, every subcommand (including `install`/`uninstall`/`doctor`) in the command
  reference, MCP tool arguments (with the now-required `project_path`), a privacy section,
  and a troubleshooting table. It also fixes two stale claims: TypeScript/JavaScript do
  detect tests (by `*.test.*`/`*.spec.*`/`__tests__/` file name), and API route detection is
  not Rust/Go-only (Python and TypeScript detect FastAPI/Flask and Express/Fastify routes).
- README visuals: a light/dark-aware banner (`docs/images/banner.svg`), a rendered report
  (`docs/images/report.svg`), mermaid diagrams of the agent loop, indexing pipeline and
  cross-project matching, a FAQ, and a social preview image
  (`docs/images/social-preview.png`, from `social-preview.svg`) for the GitHub repo card.

### Fixed

- Windows: `scripts/install.ps1` no longer fails with "impact.exe and impact.old.exe are
  both in use" when long-running agent sessions still run two older versions. Each running
  binary is now moved aside under its own `impact.old-*.exe` name, and every install removes
  the leftovers that are no longer running.

## [0.11.13] - 2026-10-11

### Fixed

- Windows: `scripts/install.ps1` can now upgrade impact while it is running. Agent sessions
  keep `impact mcp` running, which locks `impact.exe`, so the installer failed with "being
  used by another process". It now moves the running binary to `impact.old.exe`, installs
  the new one in its place, and removes the leftover on the next install. Sessions that are
  already running keep the old version until they restart.

## [0.11.12] - 2026-10-11

### Fixed

- MCP: `impact_file`, `impact_change` and `impact_diff` now require `project_path`, like
  `impact_index`, and reject a call without it with `project_path is required`
  ([#12](https://github.com/AncientiCe/impact-rs/issues/12)). They used to fall back to the
  server's working directory, which MCP clients often set to `/`, so the call failed with
  `creating cache directory /.impact`, an error that looks like a disk permission problem.
- Querying a project that was never indexed (`impact query`/`change`/`diff`, or the MCP
  tools) now fails with "has not been indexed — run `impact index` first". It used to create
  an empty `.impact/cache.sqlite` in the project and report no dependents, which reads as
  "nothing depends on this".

## [0.11.11] - 2026-09-30

### Fixed

- TypeScript: a function imported under a local alias (`import { print as render } from
  './printer'`) is now linked as a caller of the exported function
  ([#11](https://github.com/AncientiCe/impact-rs/issues/11)). The call was recorded under the
  alias, which the target module has no symbol for, so the aliased caller and everything that
  reaches the function through it were missing from `impact_file`/`impact_change`. Named
  imports, CommonJS `const { a: b } = require('./x')`, `export { a as b } from`, and value
  references (JSX tags and attributes, call arguments, array elements, object values) all
  resolve to the exported name now.
- TypeScript: `import { default as run } from './x'` now resolves through the module's default
  export, like `import run from './x'`, instead of looking for a symbol named `run`.
- TypeScript/JavaScript: a function a CommonJS module exports by assignment
  (`exports.name = function () {}`, `module.exports.name = () => ...`) is now indexed under
  its exported name, and the calls inside it are attributed to it. Before, they were
  attributed to the file's `<module>` scope, so the blast radius named the file, not the
  function.
- TypeScript: a caller that imports through a barrel file is now linked to the symbol the
  barrel re-exports. `export { a } from`, `export * from` and `export * as ns from` are
  followed, through chains of barrels, wherever the barrel sits; before, only a barrel beside
  its origin resolved, and only for named re-exports. The barrel's module scope also gets an
  edge to each named symbol it re-exports. Renamed re-exports (`export { a as b } from`,
  `export { default as b } from`) are followed back to the original name, and a default
  import of a barrel (`import X from './lib'`) reaches whatever the barrel passes through as
  its default (`export { default } from`, `export { a as default } from`), wherever the barrel
  sits. `export *` does not carry a default, as in the language.

## [0.11.10] - 2026-09-29

### Added

- Agents are now asked to put impact's blast radius in the description of the pull or merge
  request they open. The installed rule gains an *Opening a pull request* trigger
  (`impact_diff` on `git diff <base>...HEAD`, report what it returned and what was done about
  it), and the Claude Code `PreToolUse` hook reminds on `gh pr create` and `glab mr create`
  the same way it already does on `git commit`. Re-run `impact install` to pick up the new
  rule; `impact doctor` flags an installed rule that is out of date.

## [0.11.9] - 2026-09-28

### Fixed

- Go: an interface's method specs are now indexed, as `<file module>::<Interface>::<Method>`
  ([#10](https://github.com/AncientiCe/impact-rs/issues/10)). Before, only the interface
  type was, so querying the file that declares an interface reported no dependents, and
  `impact change` on one of its methods failed to resolve, even though a signature change
  there breaks every implementation and every caller. A call through a value whose
  declared type the file states (`func Load(s store.Store) { s.Fetch() }`, or a struct
  field) is now a caller of the interface's method at `Exact`, in addition to the methods
  implementing it in the interface's package. The implementations keep their own
  confidence: a package-scoped call prefers a concrete method over the interface's spec,
  as it already preferred a real method over a generated mock. An embedded interface
  contributes no specs of its own.
- Go: an interface's method specs are linked to the methods implementing them, found
  the way the compiler finds them: a type implements an interface when it has every
  method the interface declares with the same signature (parameter and result types,
  names dropped, package qualifiers stripped), in any package or file. Changing an
  interface method now reports every implementation, generated mocks and test fakes
  included; changing an implementation reports the spec it satisfies and, through it,
  every call made through the interface, which for an adapter implementing a port in
  another package was nothing at all before. An interface embedding another is left out
  of matching, since its full method set isn't visible where it's declared. Not covered:
  a mockgen recorder's `EXPECT().Method(...)` call sites, whose recorder takes
  `interface{}` arguments and doesn't implement the interface. The cache schema moves to
  v8, so the first index after upgrading rebuilds from scratch.

## [0.11.8] - 2026-09-28

### Fixed

- TypeScript/JavaScript: a call at a module's top level, outside any function body
  (`init();`, run on every import), is now reported. It used to leave no edge at all
  ([#9](https://github.com/AncientiCe/impact-rs/issues/9)). The call is attributed to
  the file's module scope, reported as `<file module>::<module>`. Every file that imports
  that file, by name or only for its side effects (`import './boot'`), and transitively,
  is a dependent of it, since loading any of them runs the call. `import type` loads
  nothing and is skipped. A test file's module scope counts as a test. A file query
  doesn't seed the file's own module scope, so importing a file that runs nothing on
  load adds no dependents. `symbols_indexed` doesn't count module scopes.
- TypeScript/JavaScript: a curried call (`withTheme(name, getStyles)(Button)`) was
  recorded as a call to the last identifier inside its callee (`getStyles`). That
  matched every same-named function in the project heuristically, and the inner
  `withTheme(...)` call was never recorded. Now the inner call is the call site, and the
  outer call records nothing.
- Python: the same two fixes. A bare top-level call is attributed to the module's
  `<module>` scope. Every module that imports it at the top level (`import a.b`,
  `from a.b import x`, relative or not) is a dependent, and so is every transitive
  importer. Imports inside functions or under `if TYPE_CHECKING:` don't count. A test
  module's scope (`test_*.py`, `*_test.py`) counts as a test. A curried call
  (`register(name, get_styles)(handler)`) is now a call to `register` only.
- The same query against the same index could give a different report on each run. When
  a dependent was reachable through several edges in the same hop, it took its
  confidence from whichever edge was visited first, and visit order came from a hash
  set. When that edge was `Heuristic`, the dependent's own callers were dropped from the
  report. It now takes its strongest edge, and ties are broken by node id, so the
  `--explain` chains are stable too.

## [0.11.7] - 2026-09-27

### Added

- `impact` says when a newer release is out. After `index`, `query`, `change` or `diff`,
  it prints `impact X is available (you have Y)` on stderr, with the upgrade step for how
  it was installed: `brew upgrade impact`, re-running the install script, or the
  releases page. GitHub is asked at most once a day, with a 2-second
  timeout, and the notice repeats at most once a day. Offline, nothing is printed and the
  command is unaffected. Nothing is ever downloaded or installed. The check is off when
  `CI` is set, and `IMPACT_NO_UPDATE_CHECK=1` turns it off entirely.
- The MCP server delivers the same notice to agents, once per session, as an extra
  content item on the first tool result. It is addressed to the user: it asks the agent
  to pass it on and not to run the upgrade itself.
- A blind-spot draft (`impact report-blindspot` without `--submit`, and the
  `impact_report_blindspot` MCP tool without `submit`) says when a newer release is
  known, since the gap may already be fixed there. It prints a note after the draft, and
  the JSON draft gets a `newer_release` field (`null` when none is known). The draft
  uses only what an earlier command cached, so drafting still makes no network call,
  and it doesn't run the release check either.

## [0.11.6] - 2026-09-26

### Added

- `impact report-blindspot` (and the `impact_report_blindspot` MCP tool) stamps the
  `impact` version into every draft as an `**impact version:**` line. A missed edge may
  already be fixed in a later release, so a report is only actionable against the version
  it came from. The version is read from the binary rather than asked of the reporting
  agent, and it isn't part of the fingerprint, so re-reporting the same gap from a newer
  release still finds the earlier issue.

## [0.11.5] - 2026-09-24

### Fixed

- `impact-lang-rust`: workspace crates with hyphenated names are found through their
  underscored import names. A crate named `wire-protocol` is written `wire_protocol` in
  code, which never matched the `wire-protocol` directory its symbols are indexed under.
  So `use wire_protocol::X` in another crate produced no edge, and most of a shared
  protocol crate's consumers were missing from its blast radius. `impact index` now reads
  every `Cargo.toml`, and an import of a package (or of a dependency renamed with
  `package = "..."`, or a lib renamed with `[lib] name`) resolves to where that package's
  symbols live, submodules included (`use wire_protocol::codec::encode`).
- A reference only resolves into its own package and the packages it depends on
  (transitively). Before, a method call on a value of unknown type (`queue.push(x)`) could
  match a same-named method in a crate that depends on the caller, which the caller can
  never reach. That listed a crate's upstream dependencies as its `[probable]` callers.
  Dev-dependencies are visible only to test code: tests, benches, examples, `#[test]`
  functions, and references backed by an import.
- `impact-lang-rust`: a type named in a function signature, or in a type position inside a
  body (a `let` annotation, a generic argument, a plain struct literal), is now a reference.
  A file that only takes an imported struct as a parameter used to have no edge to it. Only
  names backed by an import or a same-file declaration count, so `String` or a generic `T`
  never matches a project type by name alone.
- `crate::` in a `use` or a path means the file's own crate root, and `self::` its own
  module. Before, both were dropped, so `crate::store::X` could match any `store` module
  in the workspace.

## [0.11.4] - 2026-09-24

### Fixed

- `impact index` no longer descends into `node_modules/`. It used to be indexed whenever
  nothing ignored it (an untracked install, or a project that isn't a git repository), so
  minified bundles flooded the graph with colliding short names.
- A call site only resolves to symbols in its own language. A bare `Leave()` in a
  JavaScript file used to match a Rust enum variant of the same name and show up as a
  `[probable]`/`[heuristic]` dependent of the Rust file. Contract nodes are still shared
  across languages.
- `impact-lang-rust`: enum variants used without a call are now references. A unit variant
  used as a value (`ClientMessage::Leave`) now creates an edge. So do a struct-variant
  literal (`ClientMessage::Join { room }`) and a struct-variant pattern, in a `match` arm
  or an `if let`/`let`. Before, a `match` whose arms were all struct variants, and every
  unit- or struct-variant construction, had no edge to the enum. These references resolve
  through the file's imports, so a consumer in another workspace crate
  (`use proto::ClientMessage`) is found. Fixes
  [#7](https://github.com/AncientiCe/impact-rs/issues/7).

## [0.11.3] - 2026-09-23

### Fixed

- `impact-lang-ts`: a JSX tag name (`<Screen>`, or the namespaced form
  `<Screen.Scrollable>` a component exported via `Object.assign(Base, { Variant })`
  is reached through) produced no edge at all — `collect_refs` already turned a bare
  identifier handed off as a JSX attribute value, an object-literal value, an array
  element, or a call argument into a `References` edge, but never did the same for
  the tag name itself, the single most common way a React/React Native component is
  actually consumed. A shared component rendered almost exclusively as a JSX tag
  (rather than passed around as a value) reported a drastically undersized blast
  radius as a result. Fixes [#6](https://github.com/AncientiCe/impact-rs/issues/6).

## [0.11.2] - 2026-09-21

### Fixed

- `impact-lang-ts`: a function handed off as a *value* — put into an array literal
  registry (`const sagas = [fooSaga, barSaga]`, the shape a redux-saga-style
  `array.map(fn => spawn(fn))` root saga uses) or passed directly as a call's
  argument (`testRunner(theFunction)`, a test-runner/saga-testing entry point that
  invokes its argument internally) — produced no edge at all, since `collect_refs`
  only ever recognized a bare identifier as a value reference inside a JSX attribute
  or an object literal. Both shapes now emit the same `References` edge kind those
  do. Fixes [#5](https://github.com/AncientiCe/impact-rs/issues/5).
- `impact-lang-ts`: `function* foo() {}` (and the `const foo = function* () {}`
  expression form) was completely invisible to this adapter — not indexed as a
  symbol, not tracked as a function scope, calls inside its body never attributed,
  and nothing could be reported as calling it — because a generator function parses
  as its own distinct tree-sitter node kind, never `function_declaration`/
  `function_expression`. Found while verifying the fix above against the real app
  that reported issue #5: every redux-saga generator in it was blind to
  `impact_file`/`impact_diff` regardless of that fix, since the enclosing scope
  never existed in the first place.

## [0.11.1] - 2026-09-18

### Fixed

- `impact-lang-cpp`: a call from a function nested inside `namespace outer { namespace
  inner { ... } }` to another function elsewhere in the project (by bare name) was
  silently dropped as a caller. `collect_refs`'s namespace traversal didn't extend the
  qualified-path prefix the way `extract_symbols`'s `walk` does, so the caller's
  `from_qualified_path` omitted its own namespace segments and the linker's resolver
  (which needs an exact, last-two-segment, or short-name match) found nothing to attach
  the edge to. Fixes [#4](https://github.com/AncientiCe/impact-rs/issues/4).

## [0.11.0] - 2026-09-18

### Added

- `impact-lang-cpp`: a C++ `LanguageAdapter` (`.cpp`, `.cc`, `.cxx`, `.c++`, `.hpp`,
  `.hh`, `.hxx`, `.h`). Indexes free functions, classes/structs, and methods —
  including out-of-line `Type::method() { ... }` definitions, the dominant real-world
  C++ pattern where a header only declares a prototype and a `.cpp` file defines it.
  Unresolved bare calls fall back to project-wide structural resolution (`Unscoped`,
  the same choice `impact-lang-swift` makes) since C++'s `#include` gives an adapter
  no file-level import to narrow a name the way `use`/`import` does elsewhere. No test
  detection (GoogleTest/Catch2/Boost.Test are library macros, not core-language
  syntax) and no contract detection yet — both honestly empty, not stubbed. Fixes a
  reported blind spot where a large C++ tree (hundreds of `.cpp`/`.h` files) indexed
  as 0-1 files because no adapter claimed those extensions at all.

### Changed

- `impact_report_blindspot` (CLI `report-blindspot` and its MCP tool) now tells the
  caller to redact workspace-specific detail before drafting: no local paths, no
  private repo names, no internal file/symbol names, no product-specific architecture.
  The tool description and the `body`/`title` field docs ask for a generic description
  of the miss (language, rough counts, kind of construct) instead, since the draft
  files against a public repo while `impact` itself runs on private codebases.

### Fixed

- `crates/impact-cli/tests/blindspot.rs` and `tests/mcp.rs` no longer require a POSIX
  shell to compile or run their `--submit` tests. The fake `gh` stand-in they shelled
  out to was an unconditional `std::os::unix::fs::PermissionsExt` script, which failed
  to even compile on Windows; replaced with a real compiled test binary
  (`src/bin/fake_gh.rs`, driven by a small JSON config file) so there's no shell/batch
  script at all — a `.bat`/`.cmd` script couldn't have worked here anyway, since
  Windows refuses to spawn a batch file with the multi-line, markdown-carrying `--body`
  argument `impact report-blindspot --submit` actually passes to `gh issue create`.
- Added `.gitattributes` (`* text=auto eol=lf`) so a Windows checkout with
  `core.autocrlf=true` can no longer convert tracked sources to CRLF. Without it,
  `install/rule.rs`'s `RULE_BODY` — a raw multi-line string literal — silently
  embedded whatever line ending was physically checked out in `rule.rs`, making
  `impact install`'s output (and the `readme_publishes_the_installed_rule_text_verbatim`
  test comparing it against `README.md`) diverge from the actually-committed content on
  a Windows dev machine even though nothing was really stale.

## [0.10.0] - 2026-09-18

### Added

- `impact report-blindspot <title>` composes a GitHub issue draft describing a case
  where `impact` missed or misreported something (`--body`, `--kind
  missed-edge|false-positive|crash|other`, `--language`, `--repo`, `--json`).
  Composition is pure and offline — it only prints the draft, including a stable
  fingerprint for later de-duplication; nothing is ever sent to GitHub by this
  subcommand alone.
- `impact report-blindspot --submit` files the drafted issue via `gh issue create`,
  after first checking `gh issue list` for an existing report with the same
  fingerprint so the same gap is never reported twice. The `gh` binary is
  overridable via `IMPACT_GH_BIN` (default: `gh`, resolved from `PATH`).
- The MCP server now exposes `impact_report_blindspot`, mirroring the CLI subcommand
  (`title`, `body`, `kind`, `language`, `repo`, `submit`) for agents that only speak
  MCP.
- The installed agent rule gained a "BLIND SPOT FOUND" section: only after manually
  confirming a gap, draft it with `impact report-blindspot`, then get the user's
  explicit go-ahead before ever passing `--submit`. Reflected in `impact install`'s
  managed rule block/file and in the README's reproduced copy of the rule text.

## [0.9.4] - 2026-09-15

### Fixed

- `impact-lang-swift`'s `build_scope` only ever declared a file's *top-level*
  function/class/protocol names as locals — never a class's own methods — so an
  *implicit-self* call (`helper()` from another method of the same type, valid Swift
  with no `self.` prefix required, arguably Swift's single most common calling
  convention; `self.helper()` already resolved correctly via `FileScope::own()`) fell
  through to `RefTarget::Unscoped` and was resolved as if it named something in a
  completely different file — the dominant real-world source of the fan-out
  `heuristic_fanout_bound` bounds. `build_scope` now recurses into a type's body (and
  any type nested inside it, matching `walk`'s own recursion) declaring every method it
  finds, the same way a bare call to a top-level function already resolved. New
  `swift_implicit_self_scope` fixture and 1 behavior test.

  Verified against the real ~30k-symbol repo this was found in (local release build,
  full re-index): this fix alone doesn't move `impact_file` on the original Swift file
  much (most of its `direct` dependents turn out to be *other* files' own unscoped bare
  calls to a common name — `render`, `map`, `select` — that also happens to be a method
  this file declares, the reverse direction from what this fix addresses), but it's a
  real, independently-verified correctness fix on its own terms (see
  `swift_implicit_self_scope`) and a genuine contributor to the fan-out this file's
  *own* calls caused elsewhere. The residual noise is the structural short-name-
  collision limitation described below, at a scale a type-unaware tool can't fully
  resolve without deeper (semantic) analysis.

- `compute_impact`'s BFS (`impact-core`) used to keep chasing a dependent's own callers
  for further hops even after a hop resolved at `Confidence::Heuristic` — a bare short
  name matching more than one candidate, structurally the weakest evidence this tool
  produces. One ambiguous short-name collision could therefore fan out through an
  unbounded number of further hops, compounding an already-weak signal instead of just
  reporting it: found while dogfooding against a real ~30k-symbol, 7-language monorepo,
  where querying one Swift file (whose own call resolution is deliberately module-wide by
  name rather than import-scoped, and so hits the short-name-collision tier far more than
  a file-scoped language does) returned 61 direct + 7066 indirect dependents, all
  `Heuristic`, pointing at unrelated JS/TS files — 34k+ lines, exceeding the MCP response
  limit. A `Heuristic`-confidence dependent is still reported (over-report rather than
  silently miss a caller), but the BFS no longer treats it as a trusted stepping stone:
  its own callers are not explored. New `heuristic_fanout_bound` fixture and 1 behavior
  test.

- `impact-lang-ts`'s `References` edges for a bare value reference (a JSX attribute's
  expression value, an object-literal property's value, or shorthand — see 0.9.3) were
  emitted even when the identifier had no import and no same-file top-level declaration
  backing it. The linker then resolved that `Opaque` target by matching the bare name
  against *any* same-named symbol project-wide (the same fallback a call target already
  legitimately uses), which is a false positive far more often here: React's own
  callback-prop convention (`onDone`, `onSave`, `onSuccess`, ...) means a local parameter
  forwarded as a JSX attribute value collides with an unrelated same-named function
  elsewhere constantly. Found while dogfooding the 0.9.3 fix against a real React Native
  app: `AddAttribution.tsx`'s own local `onDone` callback parameter was reported as a
  dependent of an unrelated `PrinterEditor.tsx`, at `Probable` confidence, purely because
  both files happen to use the name `onDone` for something. A `References` edge is now
  only emitted for a bare value reference when `FileScope::bare` finds real evidence (an
  import or a same-file top-level declaration) — no fallback, since unlike a call site a
  value reference has no "might still be a real call we'd otherwise miss" excuse to trade
  precision for. New `ts_value_ref_scope_guard` fixture and 1 behavior test.

## [0.9.3] - 2026-09-14

### Fixed

- `impact-lang-ts`'s call extraction (`collect_refs`) only ever walked `call_expression`
  nodes, so a symbol handed somewhere as *data* rather than called produced no edge at
  all. Found while dogfooding on a real React Native app: `impact_file` on a screen
  component reached only through a React Navigation-style route registry
  (`<Stack.Screen component={PrinterEditor} />`) or an object-literal registry
  (`{ PrinterEditor }`, or `{ screen: PrinterEditor }`) reported zero consumers, even
  though the component is real and used in production — the same blind spot applies to
  Redux action/selector registries and any other "pass a symbol as data" pattern. Now
  emits an `EdgeKind::References` edge (already used by `impact-lang-rust`'s enum-variant
  references, already unioned into blast-radius traversal) for a bare identifier used as a
  JSX attribute's expression value, an object-literal property's value, or object-literal
  shorthand — resolved through the same module+name `scope` a call-target identifier
  already uses, so it gets the same confidence tiering. Scoped deliberately to a bare
  identifier only (not a member expression, call, or inline function) and to sites with an
  enclosing named function, consistent with how a top-level call site is already handled.
  New `ts_jsx_registry_refs` fixture and 1 behavior test.

- A second, independent blind spot found while verifying the fix above against a real
  repo: a screen exported as `export default XScreen` and imported under a *different*
  local alias (`import Foo from './XScreen'` — the file/alias name matching a project's
  own naming convention, not the internal symbol's own name) still resolved to zero
  consumers, whether referenced by a plain call or the JSX-attribute-value fix above.
  `Resolver::in_module` required the reference's name to exactly match the target
  symbol's own declared name, but a default import's local name is chosen entirely by
  the importer and carries no information about what the target actually calls itself —
  unlike every other import kind. `impact-lang-ts` now marks which symbol in a file is
  its own default export (`SymbolDecl`/graph `Node` gained `is_default_export`, cache
  schema bumped v5->v6) and binds a default import via a new `RefTarget::ModuleDefault`,
  resolved by a new `Resolver::in_module_default` that matches on that flag instead of on
  name. New `ts_default_import_alias` fixture and 1 behavior test, covering both a plain
  call and a JSX attribute value through a renamed default import.

## [0.9.2] - 2026-09-11

### Fixed

- `impact-lang-ts`'s symbol extraction (`walk`) now finds a named function/arrow/expression
  declared *inside* another function's body — a local helper closure, e.g.
  `function outer() { const helper = () => {...} }` — instead of stopping after one level.
  Call extraction (`collect_refs`) already recursed into every function body and attributed
  a nested helper's own calls to a flat `file_prefix::helper` qualified path (never truly
  nested through intermediate scopes, regardless of depth); `walk` never created that same
  symbol, so the linker's caller-side lookup failed and the whole call was silently
  dropped — independent of whether the callee itself resolved. This was a significant,
  general false-negative (a named local helper closure is a common pattern in async
  React/React Native code) that could leave a real call with zero chance of ever appearing
  as a dependent. `class_declaration`/`interface_declaration` bodies keep their existing
  nested-prefix handling; a test file's `describe`/`it` blocks are still handled entirely
  by `walk_test_blocks`, which already fully recurses on its own. New
  `ts_nested_helper_functions` fixture and 1 behavior test. Verified against a real
  production repo where this was originally found: three real call sites that `impact_file`
  previously reported as zero consumers now resolve at `Exact` confidence.

## [0.9.1] - 2026-09-11

### Fixed

- `impact-lang-ts` now indexes a TypeScript `interface`'s callable members as symbols
  nested under the interface, the same way `class_declaration` methods already are —
  covering both shorthand `method_signature` (`foo(x): T`) and a `property_signature`
  typed with a function type (`foo: (x) => T`, detected by inspecting its type annotation;
  a plain data property like `name: string` isn't a symbol). Before this, a value typed
  only by an `interface` — never implemented as a class in the same file, a common shape
  for hand-typed service objects, ports, or bindings to code this adapter can't see into —
  was invisible on the receiving end of a method call: the callee name never existed in
  the graph under that module, so the resolver's module+name lookup came up empty and the
  edge was silently dropped, indistinguishable from an import that resolved outside the
  project entirely. New `ts_interface_methods` fixture and 1 behavior test.

## [0.9.0] - 2026-09-11

### Added

- `impact index`/`impact_index` now reports `orphaned_events`: any event contract that had
  both a producer and a consumer on the previous index and lost one of those sides on this
  one. Motivated by a real incident this project can't structurally catch in full (an
  event-based document-notification path replaced by a direct HTTP call whose new handler
  silently dropped a field the old consumer always set) — this doesn't detect that kind of
  behavioral-equivalence gap, only the narrower, mechanically-detectable precursor most
  such migrations share: the old event losing its last producer or consumer. Not proof of
  a mistake (removing an event's last producer is often exactly the point of a change) —
  a second-look signal, printed as a `warning:` line in tree-text output and returned as
  structured `{event, lost_producer, lost_consumer}` entries in JSON/MCP output. Computed
  by diffing `Produces`/`Consumes` wiring against a snapshot of the graph taken before this
  run touches anything, so it fires exactly once, on the transition, not on every
  subsequent index. `IndexStats` is no longer `Copy` (it now owns a `Vec`). New
  `event_orphan` fixture and 1 behavior test (indexing three times: once with the event
  fully wired, once right after its producer is removed, once more to confirm the warning
  doesn't linger).

### Fixed

- `impact-lang-ts` now resolves `tsconfig.json`/`jsconfig.json` path aliases
  (`compilerOptions.paths`/`baseUrl`), including a bare catch-all `"*"` pattern. Before
  this, only relative (`./`/`../`) specifiers resolved at all — a real repo's own
  internal-module convention (`@scope/*` -> `./src/packages/*`, the dominant import style
  in a React Native monorepo dogfooded against this release) produced a confidently
  *missing* edge, the same module reported with real dependents when imported relatively
  and with none when imported through its alias. `TsAdapter::new` now takes the project
  root and reads the config file itself (JSONC-tolerant — `tsconfig.json` allows `//`/`/*
  */` comments that plain `serde_json` rejects); a missing or unparseable config file
  yields no aliases rather than an error, since most projects have neither. `extends` (a
  base config elsewhere, often inside `node_modules`) is deliberately not followed. New
  `ts_path_aliases` fixture and 3 behavior tests covering a wildcard-to-wildcard alias, a
  wildcard pattern with a fixed (non-wildcard) target, and the catch-all `"*"` pattern.

- A generated mock (`mockgen`'s `interface_mock.go`, or any other tool following Go's
  standard `// Code generated ... DO NOT EDIT.` convention) living beside the real
  implementation it mocks no longer dilutes that implementation's own confidence.
  Reproduced from a real checkout service: an interface-typed field calling a method
  reached only through its package (the common cross-package DI shape — `resolve_ref`'s
  `RefTarget::Module` path) resolved to *every* same-named method in that package,
  generated mock included, downgrading the one real implementation's confidence from
  `Exact` to `Probable` — invisible at `--min-confidence exact`, the level this project's
  own Impact protocol tells an agent to trust before editing. Confirmed against the real
  repo: `impact change` on `HTTPRepository.Notify` at `--min-confidence exact` reported an
  empty blast radius despite one real production caller. `SymbolDecl`/`Node` gain
  `is_generated` (only `impact-lang-go` sets it so far, via the same marker comment every
  Go codegen tool emits — never a name-based guess); `Resolver::in_module` now prefers the
  non-generated subset of a module-scoped name match when there is one, falling back to
  the full set when every candidate happens to be generated. Deliberately scoped to
  `in_module` only — the plain short-name/last-two-segment tiers, and a same-package call
  that already resolves precisely to a generated symbol, are untouched. Cache schema
  bumped to v5 for the new column. New `go_generated_mock` fixture (interface + real impl
  + generated mock, cross-package caller) and 2 behavior tests.

## [0.8.0] - 2026-09-09

### Added

- `--summary` (CLI: `query`/`change`/`diff`) and `summary: true` (MCP: `impact_file`/
  `impact_change`/`impact_diff`) — a compact response mode built for a symbol with a wide
  blast radius, where the full report's per-entry INDIRECT listing risks exceeding an MCP
  client's response size limit on an ordinary query (observed hitting it repeatedly against
  a 432-file/~3.2k-symbol Go repo, on entirely normal single-file and 20-file-diff queries).
  Computed from the report's own data via a new `impact_core::summarize`, not a
  post-hoc truncation of the full report: every category's true count is preserved
  (`counts`), DIRECT entries stay listed in full (that bucket is usually small — it's
  INDIRECT that fans out), and INDIRECT entries are grouped and counted by file
  (`indirect_by_file`), with only the first 3 shown inline per file. Opt-in and off by
  default — chosen over making it the default because every other CLI/MCP output knob in
  this project (`--json`, `--explain`, `--min-confidence`) is opt-in with an unchanged
  default, and changing the default report shape would silently break existing scripts and
  JSON consumers parsing `direct`/`indirect` today.

### Changed

- The `--change`/`impact_change` qualified-path syntax now has a non-Rust worked example
  (a Go method reached through nested packages) in both the README's `--change` grammar
  section and the `impact_change` MCP tool description, plus an explicit note that a
  filesystem path (`some/file.go::Symbol`) is never a valid qualifier — the only prior
  example anywhere was Rust-flavored (`rename some::Type::variant`), leaving every other
  supported language's qualified-path shape to be guessed.

### Fixed

- The Go adapter now resolves calls through idiomatic dependency-injection selector chains
  — `uc.ChangesRepository.AddOperation(...)`, where the receiver's field (not the receiver
  itself) is what carries the type whose method is actually being called. Previously the
  callee's selector operand was read as flat source text, so a nested selector
  (`uc.ChangesRepository`) produced the literal string `"uc.ChangesRepository"` — not a
  name in scope at all — and the call fell all the way through to a bare, `Opaque`-capped
  short-name match (`Probable` at best), invisible under `--min-confidence exact`.
  Confirmed via a real dogfooding session against a Go service using this idiom: grep found
  7 real call sites across 6 files; `impact change` at `--min-confidence exact` found only
  1 (the same-file one). Fixed by resolving the callee's operand *node*, recursively
  through as many struct-field hops as the calling file's own declarations can answer
  (`impact-lang-go`'s new `collect_struct_fields`/`expr_declared_type`), rather than only
  a plain identifier. Self-measured on a fixture reproducing the exact shape
  (`tests/fixtures/go_di_fields`): before, 0 dependents at `--min-confidence exact` (1 at
  `Probable`); after, 1 dependent at `Exact`.

- A `--change`/`impact_change` target that fails to resolve now suggests a bare-name match
  when one exists, instead of a dead-end "doesn't resolve to anything": if the resolver's
  weakest tier (short-name-only) finds a symbol for the path's trailing segment, the error
  now names it — the most common real cause of a failed resolution is a correct symbol
  name with a wrong module/package qualifier guessed in front of it.

## [0.7.0] - 2026-09-08

### Added

- The installed agent rule and the MCP server's `initialize` instructions now carry an
  unconditional `SESSION START` trigger: load impact's tools and run `impact_index` once
  on the project root when a session begins, whether or not the task looks like it will
  touch code. In clients that defer MCP tools behind a tool search, a protocol whose every
  trigger was conditional never got impact's tools loaded at all, so nothing was there to
  reach for when a trigger finally fired.
- The "before editing" trigger in the installed rule and the MCP `initialize`
  instructions now names two checkpoints that need no judgment call — before the
  session's first edit and before any commit — alongside the existing rename/remove/
  signature-change wording, which only fires once the agent has correctly classified its
  own change.
- `impact hook pre-tool-use`: a Claude Code `PreToolUse` hook that reads the hook payload
  on stdin and returns the protocol as `additionalContext` at the two mechanical
  checkpoints — once on the session's first file edit, and on every `git commit`. Any
  other payload produces no output and a clean exit, so it never fails the tool call it
  wraps.
- `impact install` now registers that hook in Claude Code's `settings.json` (user scope
  `~/.claude/settings.json`, project scope `<project>/.claude/settings.json`) alongside
  the MCP server and the agent rule, merging into whatever hooks are already there;
  `impact uninstall` removes only impact's own entry, and `impact doctor` reports whether
  it is installed and current. `--no-hook` skips it. No other supported client has a hook
  mechanism, so none of them grow a settings file.

### Changed

- `impact_file`, `impact_change` and `impact_diff` now disclose impact's dynamic-dispatch
  blind spot in their MCP tool descriptions (and the README): a call reached through a
  registry/selector indirection, or a function passed as a value rather than called,
  leaves no edge, so an empty result is not proof that nothing consumes the symbol.

## [0.6.0] - 2026-09-08

### Changed

- Confidence tiers now describe *what evidence* tied a call to a symbol, not just whether
  its name was unique. `Exact` means an import, a declared field/binding type, or a
  same-file declaration ties the call to this symbol; the previously unused `Probable`
  tier means only a project-unique name did; `Heuristic` still means an ambiguous name.
  A bare name can no longer produce `Exact`, so some dependents that used to be reported
  as `exact` are now reported as `probable`. `--min-confidence probable` and the MCP
  `min_confidence: "probable"` value expose the new tier.
- The README's resolution and confidence sections now describe the three tiers and the
  import/declared-type resolution that produces them, instead of the two-tier,
  resolve-by-name behavior they documented before.

### Added

- `describe`/`it`/`test` blocks in a JS/TS test file are now indexed as symbols named
  after their own titles, so an affected test is reported as something you can go and run
  rather than just a file. Lifecycle hooks (`beforeEach` and friends) aren't tests and
  aren't counted as any; their bodies belong to the block that encloses them.

### Fixed

- A JS/TS project's tests were invisible to the whole tool: `tests: 0` and an empty
  `affected_tests` on every query, however many spec files imported the module. Every
  assertion in a Jest/Vitest/Mocha suite lives inside an anonymous callback passed to
  `it()`, and an anonymous callback introduced no scope, so every call inside one was
  dropped.
- A call in a top-level binding's initializer is no longer dropped. `var Startup =
  compute()`, `SETTINGS = load_config()`, `export const CLIENT = createClient(config)` and
  their Kotlin/Swift equivalents run at load time and are real dependencies, but had no
  enclosing function to be attributed to, so every adapter silently discarded them. The
  binding is the call site, so it's now indexed as one — but only when its initializer
  actually calls something, since this is about not losing edges rather than cataloguing
  constants. Rust is exempt: a `const`/`static` initializer there must be const-evaluable
  and can't call ordinary functions.
- Calls made through a chained call's receiver are no longer dropped. `expect(value)` in
  `expect(value).toEqual(x)`, and `getUser()` in `getUser().save()`, sit in the callee
  rather than in the arguments, and only the arguments were being walked. Fixed in the
  TypeScript, Rust, Python and Go adapters (Kotlin and Swift already descended there),
  with a fixture per language covering it.
- `impact-lang-ts` now resolves calls through the importing file's own `import`/`require`
  statements instead of by module basename. Querying a file called `utils.js` used to
  return dozens of confident dependents from every unrelated `utils` module in the repo —
  and a class calling its own `this.prune()` counted as a caller of any `prune` anywhere.
  Named, default, namespace (`import * as ns`) and `export ... from` bindings all resolve,
  as does `require()` bound to a `const`. A bare specifier (`react`, `@scope/pkg`) still
  can't be followed without reading `tsconfig.json`, so those calls stay unresolved rather
  than being pinned to a guess.
- The Python, Go, Kotlin and Swift adapters resolve calls the same way: Python through
  `import`/`from ... import` (including relative imports) and `self`, Go through package
  selectors on its imports plus the declared type of every receiver, parameter and `var`,
  Kotlin through its `import` headers plus same-package visibility, and Swift through
  `self` and its own declarations. Swift deliberately keeps module-wide structural
  resolution for bare names, since it has no import that narrows one — every top-level
  symbol in a Swift module is visible throughout it, so the name really is the evidence
  there.
- Calls are no longer resolved by short name alone, which reported confident, wrong
  dependents on every language. `words.len()` calling `Vec::len` from the standard
  library was reported as an `Exact` caller of the project's only `len`, and
  `--min-confidence exact` did nothing to hide it. Adapters now read what their own file
  says about a name — its imports, its declarations, the declared type of a field or
  binding a method is called on — and the linker only accepts `Exact` when one of those
  ties the call to a specific module.
- A cache written by a different build of `impact` is now detected and rebuilt
  automatically. Content hashes only say whether a *file* changed, never whether the
  *extractor* did, so upgrading `impact` used to leave every unchanged file skipped and
  its stale symbols in place until someone ran `--force` — the cause of an index that
  reported `files_indexed: 11, files_skipped: 2859` on a 2870-file repo right after an
  upgrade. The cache now records the build that wrote it and re-indexes from scratch on a
  mismatch, with a notice on stderr.
- Files deleted from disk are now pruned from the index on the next run instead of
  lingering forever. A deleted file's symbols used to stay in the graph and keep showing
  up as callers in a blast radius, pointing at a path that no longer existed. `impact
  index` reports the count as `files_pruned`.

## [0.5.2] - 2026-09-03

### Fixed

- `impact-lang-ts` no longer misses calls made from arrow-function or function-expression
  components/hooks — `const Foo = () => {...}` and `const Foo = function () {...}` were
  previously invisible to both `extract_symbols` and `extract_references`, since `walk`
  and `collect_refs` only recognized `function_declaration`/`method_definition` as
  function-scope-introducing constructs. This was a significant false-negative for any
  React/React Native codebase favoring arrow-function components/hooks over the
  `function` keyword — the dominant modern style. Both now also recognize a
  `lexical_declaration`/`variable_declaration`'s `variable_declarator` whose value is an
  `arrow_function` or `function_expression` as a named function-scope, including a
  concise/expression-bodied arrow (`() => helper()`, no braces) where tree-sitter puts the
  call directly in the `body` field rather than inside a `statement_block`. New
  `ts_arrow_functions` fixture and 1 new behavior test covering all four shapes (block-body
  arrow, exported block-body arrow, function expression, concise-body arrow).

## [0.5.1] - 2026-09-03

### Fixed

- `cargo test`/`make check` in this checkout no longer pollutes a developer's real
  `~/.impact/analytics.sqlite`: dozens of pre-existing integration tests invoke the
  compiled `impact` binary via `assert_cmd` without knowing anything about usage
  analytics, so every one of them fell through to `analytics::db_path`'s real default
  and quietly recorded test noise into it on every test run — including MCP-sourced
  rows attributed to `"unknown"` (`tests/mcp.rs`'s hand-rolled JSON-RPC helper never
  sends `clientInfo`, unlike a real MCP client). New `.cargo/config.toml` sets
  `IMPACT_ANALYTICS_DB` to a `target/`-local, gitignored path for every `cargo`
  invocation in this workspace (`cargo run`/`cargo test` alike), so only a properly
  installed/released `impact` binary — never a dev checkout's build or test suite —
  writes to the real global DB. `crates/impact-cli/tests/analytics.rs`'s own tests
  already set `IMPACT_ANALYTICS_DB` explicitly per test and are unaffected.

### Changed

- `impact gain`'s human (non-`--json`) output is now a colored bar chart instead of a
  plain aligned list: each `BY CLIENT`/`BY COMMAND` entry gets a `█`/`░` bar plus a
  percentage of the bucket's total, bucket totals are thousands-grouped (`1,234 calls`),
  and a bucket with any failed calls shows the count in yellow. Color (bold headers, a
  dim divider rule, a cyan bar fill) is only emitted when stdout is a real terminal and
  `NO_COLOR` isn't set — piped/redirected output (scripts, `impact gain | less`, this
  project's own tests) stays plain ASCII with no ANSI escapes. 1 new behavior test
  (`crates/impact-cli/tests/analytics.rs`) asserting the piped output is escape-free and
  contains the bar/percentage columns.

## [0.5.0] - 2026-09-03

### Added

- `impact gain`: local usage analytics for the four analysis operations (`index`/
  `file`/`change`/`diff`), recorded from both the CLI (`impact index`/`query`/`change`/
  `diff`) and the MCP tools (`impact_index`/`impact_file`/`impact_change`/`impact_diff`)
  into a new global SQLite DB (`~/.impact/analytics.sqlite` by default, overridable via
  `IMPACT_ANALYTICS_DB`; disable entirely with `IMPACT_NO_ANALYTICS=1`). Each event
  carries which command ran, whether it came via the CLI or MCP, the reporting AI
  client's name (taken from the MCP `initialize` request's `clientInfo`, so usage can be
  broken down "by all the AIs using this" — falls back to `"cli"`/`"unknown"` when no
  client identifies itself), duration, and success. `impact gain` rolls these up by day/
  week/month (`--daily`/`--weekly`/`--monthly`; defaults to monthly) into per-bucket
  totals plus `by_client`/`by_command` breakdowns, printed as tree-text or `--json`.
  Recording is best-effort and silent on failure — it can never fail the real command
  that triggered it, and never makes a network call. `install`/`uninstall`/`doctor`
  stay untracked (one-off setup, not repeated "usage"). New `crates/impact-cli/src/
  analytics.rs` module and `crates/impact-cli/tests/analytics.rs` behavior tests
  (CLI recording + rollup, period label shapes, the opt-out env var, and the MCP
  `clientInfo` attribution) driving the compiled binary and the real MCP stdio protocol.

## [0.4.1] - 2026-09-03

### Changed

- The installed agent rule (`CLAUDE.md`/`AGENTS.md`/Cursor's `impact.mdc`) and the MCP server's `initialize` `instructions` now widen the "before editing" trigger to also cover *proposing* a fix: once a proposed fix is concrete enough to state as a rename/remove/signature-change target, agents are told to run impact analysis before presenting the proposal, even if no code has been written yet. Vague, exploratory "here's roughly how I'd approach it" discussion still doesn't need it. Previously the trigger only fired once an edit had actually started, which could leave a concrete proposal evaluated without blast-radius info. 2 new behavior tests (`crates/impact-cli/tests/install.rs`, `crates/impact-cli/tests/mcp.rs`) asserting the installed rule text and the MCP instructions both mention proposing while still excluding vague/exploratory discussion.

## [0.4.0] - 2026-09-02

### Added

- The SQLite index cache now carries a schema version (`PRAGMA user_version`, `impact_core::cache::SCHEMA_VERSION`). `Cache::migrate` compares it against the current version on open and, if a previously-created cache is stale, wipes every table and re-stamps it before continuing — instead of silently trying to reuse rows in a shape the running binary no longer understands. Prints a one-line notice to stderr when this happens; a brand-new cache (nothing to wipe) stays silent. This is the precondition for evolving the cache schema (e.g. adding new columns) without requiring every user to remember `impact index --force` after an upgrade. 2 new behavior tests (`crates/impact-cli/tests/schema_version.rs`) hand-writing a pre-versioning-shaped cache.sqlite and confirming both the wipe-and-reindex path and the fresh-cache silent path.
- Every `Dependent` (a DIRECT/INDIRECT entry) now carries `file`/`line` alongside `path`/`confidence`, taken from the graph node it resolved to. Tree-text output prints them inline (`caller::maybe_this  src/caller.rs:12`) instead of a bare qualified path, so an agent (or human) can jump straight to the location without a second JSON round-trip. Additive JSON change — existing `path`/`confidence` fields are untouched.
- `ImpactReport` gains `affected_tests: Vec<Dependent>` alongside the existing `tests: usize` count — the actual test dependents (already carrying their own file/line), not just how many there are, so an agent can run exactly those tests instead of the whole suite. `tests` now always equals `affected_tests.len()`, including after `--min-confidence` filtering (which now also filters `affected_tests`). Tree-text output lists them under `TESTS`, below the existing count line. 1 new behavior test (`crates/impact-cli/tests/contracts.rs`) asserting both the JSON `affected_tests` field and the tree-text rendering for a real cross-file test dependent.
- `impact query`/`impact change`/`impact diff --explain` and the equivalent `explain: true` argument on the `impact_file`/`impact_change`/`impact_diff` MCP tools: populates each INDIRECT `Dependent`'s new `via` field with the chain of intermediate dependents back to its nearest DIRECT ancestor (the shortest path the BFS blast-radius walk already found), so an agent can verify a `[heuristic]` entry's connection to what it queried without a second read of the code. `via` is computed unconditionally by the engine (cheap — following existing BFS parent pointers) but cleared by `apply_explain` unless `explain` is requested, and omitted from JSON entirely when empty (`#[serde(skip_serializing_if)]`), so a default report's shape is unchanged. Tree-text output prints it as an indented `via a -> b` line under the entry. 3 new behavior tests (2 CLI in `crates/impact-cli/tests/query.rs`, 1 MCP in `crates/impact-cli/tests/mcp.rs`) covering the default-empty case, `--explain` populating a real 2-hop chain, and the MCP argument reaching the same mechanism.
- `impact-lang-python` now detects one API contract shape (gated on `impact.toml`'s `api_frameworks` containing `"fastapi"` and/or `"flask"`, both on by default): a route decorator directly above a `def` — `@app.get("/payments")`-style verb aliases (both frameworks share this shape) and Flask's original `@app.route("/payments", methods=["POST"])` form (verb read from the first string in `methods=[...]`, defaulting to `GET` when absent). The decorated function is the handler, so `symbol_name` is its own qualified path — no separate handler argument to extract, unlike axum/net-http's `.route(path, verb(handler))` shape. `PythonAdapter` now takes a `DetectorConfig` (`PythonAdapter::new(config)`), mirroring `RustAdapter`/`GoAdapter`; the config-less form remains available via `PythonAdapter::default()`. New `python_contracts` fixture and 1 new behavior test covering both decorator forms.
- `impact-lang-ts` now detects one API contract shape (same `api_frameworks` gate, `"express"` and/or `"fastify"`, both on by default): an `app.get(path, handler)`-style route registration call — Express's method-chaining API and Fastify's shortcut methods share the exact same call shape, so one detector covers both. Only a named-function or `object.method` handler reference is recognized; an inline arrow/function-expression handler yields no route rather than guessing at one of its inner identifiers. `TsAdapter` now takes a `DetectorConfig` the same way. New `ts_contracts` fixture and 1 new behavior test covering both the recognized and unrecognized handler forms. Both adapters' route detectors were written only after dumping a real tree-sitter parse tree for each decorator/call shape first, per this project's established practice.
- `impact-lang-ts` now detects tests by file-naming convention: every function/method declared in a file whose name contains `.test.` or `.spec.` (`foo.test.ts`, `foo.spec.tsx`), or that lives under a `__tests__/` directory, is marked `is_test` — the one convention Jest, Vitest, and Mocha's default configs all actually share, unlike each framework's own call-based marker (`test()`/`it()`) which this adapter still doesn't attempt to recognize (would need call-site analysis, and the three frameworks disagree on it). New `ts_test_detection` fixture (one caller per recognized convention, plus a same-shaped caller in an ordinarily-named file to prove this isn't "every caller gets marked") and 1 new behavior test.
- `impact.toml`'s new `[index]` table: `exclude = [...]`, extra glob patterns (matched the same way a `LanguageAdapter`'s own `file_globs` are) for files the indexer skips even though some adapter's globs would otherwise claim them — for vendored or generated code that isn't already covered by `.gitignore` (which the indexer's file walker already respects on its own). `Indexer::new` gains a `with_exclude` builder method; `impact_core::IndexConfig::load` reads the new table the same way `DetectorConfig::load` reads `[detectors]` (both now share one `parse_impact_toml` helper so the file is only read/parsed once). New `index_exclude` fixture and 1 new behavior test comparing indexing the fixture as-is against an identical copy with `impact.toml` removed.
- `SymbolDecl`/`Node` now carry `end_line` — the 1-indexed, inclusive last line of a symbol's own declaration span — alongside the existing `line`, populated by all seven language adapters from their tree-sitter node's `end_position()` (bumps the cache schema to v2, wiping any v1 cache on next open per the versioning above). `compute_diff_impact` now matches a diff's touched lines against each candidate symbol's real `[line, end_line]` span instead of falling back to "the nearest declaration at or before the touched line" for anything inside a symbol's body — a strictly more precise structural approximation, not a claim of full AST containment (an `impl` block's own boundary, for instance, still isn't a symbol of its own). 1 new behavior test (`crates/impact-cli/tests/diff.rs`) touching a line past a function's closing brace but before the next declaration, which the old nearest-preceding-declaration fallback would have wrongly attributed to the earlier function; span matching correctly reports no impact.
- `release.yml`'s build matrix now also produces `aarch64-unknown-linux-gnu` binaries (cross-compiled on the `ubuntu-latest` x86_64 runner via an installed `gcc-aarch64-linux-gnu` toolchain, needed both for linking and for building rusqlite's bundled SQLite through `cc`). `scripts/install.sh` no longer refuses Linux ARM64 with a "not shipped yet" error — it resolves the target and installs normally, same as every other supported platform.

## [0.3.0] - 2026-09-02

### Added

- `ImpactReport.direct`/`.indirect` entries now carry a `confidence` tier (`Exact`/`Probable`/`Heuristic`) alongside `path`, surfacing data the linker already computed (`Confidence::Exact`/`Heuristic` per edge, see `impact-core::linker::Resolver`) but previously discarded before it reached the CLI/MCP output. A multi-hop chain's confidence is its weakest link, not just the last hop's — one heuristic hop (a bare short-name call site matching more than one candidate) makes the whole chain only as trustworthy as that hop.
- `impact query`/`impact change --min-confidence exact|heuristic` and the equivalent `min_confidence` argument on the `impact_file`/`impact_change` MCP tools: filters DIRECT/INDIRECT entries below the given confidence, so an agent (or human) can ask for only unambiguous dependents instead of reading every heuristic match.
- Tree-text output tags non-`Exact` entries inline (`caller::maybe_this [heuristic]`) rather than leaving confidence JSON-only.
- New `confidence` fixture and 2 new behavior tests (`crates/impact-cli/tests/confidence.rs`) hand-verifying a single query surfacing both an `Exact` and a `Heuristic` DIRECT entry, and `--min-confidence exact` filtering the heuristic one out. Plus 1 new MCP-level test confirming `impact_file`'s `min_confidence` argument reaches the same filter.
- `impact-lang-go` now detects one API contract shape: `net/http`'s Go 1.22+ method-prefixed routing (`mux.HandleFunc("POST /payments", handler)`), gated on `impact.toml`'s `api_frameworks` containing `"net/http"` (on by default, alongside `axum`, so both Rust and Go projects get useful API detection with no config file). The pattern's verb-prefixed form already matches the exact `"{VERB} {path}"` identity string `impact-lang-rust`'s axum detector produces, so a Go and a Rust service registering the same route are identity-matchable across a `workspace.toml` with no extra normalization. `GoAdapter` now takes a `DetectorConfig` (`GoAdapter::new(config)`), mirroring `RustAdapter`; the config-less form remains available via `GoAdapter::default()`. Method-less patterns (`mux.HandleFunc("/path", handler)`) are deliberately not recognized — there's no verb to report. New `go_contracts` fixture and 1 new behavior test.
- `impact diff` CLI subcommand and `impact_diff` MCP tool: the combined blast radius of a unified diff (`git diff | impact diff`, or `impact diff --file some.patch`; the MCP tool takes the diff text directly as a `diff` argument) — every symbol the diff's touched lines fall inside, across every file it mentions, computed in one call instead of one `impact query`/`impact_file` per touched file. New `impact_core::diff` module (`parse_unified_diff`, hand-rolled — recognizes `+++ b/path` headers and `@@ -o,oc +n,nc @@` hunk headers, nothing else) and `compute_diff_impact` (maps each touched line to the nearest symbol declaration at or before it in the same file — there's no end-line span recorded per symbol, so this is a structural approximation, same as every other adapter's scope, not precise AST containment). Same `--workspace`/`--min-confidence`/`--json` support as `query`/`change`. 5 new behavior tests (3 CLI, 1 MCP, reusing the existing `multi_file` fixture with hand-crafted diffs) covering a diff that only touches a function's body (not its declaration line, to prove the nearest-preceding-declaration fallback), a leaf file with no callers, and the `--file`-vs-stdin input paths.

### Changed

- **Breaking**: `ImpactReport.direct`/`.indirect` changed from `Vec<String>` to `Vec<Dependent>` (`{path, confidence}`) in both the Rust API and the JSON output — every existing CLI/MCP consumer parsing these fields as bare strings needs to read `.path` instead.

## [0.2.0] - 2026-09-01

### Added

- `impact install`/`impact uninstall`/`impact doctor` CLI subcommands: register (or remove) the `impact` MCP server at user (global) or project scope in Cursor (`~/.cursor/mcp.json`), Codex (`~/.codex/config.toml`, via `toml_edit` to preserve comments/formatting), Claude Code (`~/.claude.json`), and Claude Desktop (platform-specific config path; unsupported on Linux) — plus an `impact`-owned agent rule (Cursor: standalone `.cursor/rules/impact.mdc`; Codex/Claude: a managed `<!-- BEGIN IMPACT -->`/`<!-- END IMPACT -->` block in `AGENTS.md`/`CLAUDE.md`) telling the agent to call `impact_index`/`impact_file`/`impact_change` before and after editing code, in every project automatically instead of only ones wired up by hand. `impact doctor` reports per-client configured/missing/rule-installed/rule-current status. `--dry-run`, `--no-rule`, `--scope user|project`, `--home-dir` (portable/non-standard profile support), and `--json` supported across all three subcommands.

## [0.1.0] - 2026-09-01

### Added

- Installation: `scripts/install.sh` / `scripts/install.ps1` (download, checksum-verify, and install a release binary, or install from a local archive via `IMPACT_VERSION=local`), a tag-triggered `.github/workflows/release.yml` building linux x86_64 / macOS x86_64+arm64 / Windows x86_64 binaries with checksums, and `.github/workflows/update-homebrew.yml` which opens a PR against the [`homebrew-impact`](https://github.com/AncientiCe/homebrew-impact) tap after each release. CI's `install` job runs the install scripts against a freshly built binary on Linux, macOS, and Windows on every push; `release.yml`'s `install-smoke` job additionally proves them against a real published release on all three OSes.
- Project rules (`AGENTS.md`, `CLAUDE.md`): TDD via behavior tests only, quality gates (fmt/clippy/audit/test/build), internal API discipline, no mocks/placeholders/unsafe unwrap, changelog discipline.
- Quality gate tooling: `Makefile` (`make check` running all five gates) and CI (`.github/workflows/ci.yml`, one job per gate).
- Phase 0 scaffolding: Cargo workspace with `impact-core` (language-agnostic symbol graph, `LanguageAdapter` trait, SQLite-backed cache with content-hash-gated re-indexing, file-walking indexer), `impact-lang-rust` (tree-sitter-based Rust adapter extracting functions/structs/enums/traits with approximate module-path qualification), and `impact-cli` (the `impact` binary's `index` subcommand).
- Behavior tests for `impact index`: symbol count against a hand-counted fixture crate, and unchanged-file skip on a second run — both via `assert_cmd` against the real binary.
- Phase 1: call-reference extraction (`LanguageAdapter::extract_references`, `RefDecl`), a structural linker (`impact_core::link`) that resolves call sites to graph `Calls` edges with `Exact`/`Heuristic` confidence, and a `BlastRadiusEngine` (`compute_file_impact`) doing reverse BFS for DIRECT (1-hop) and INDIRECT (2+-hop) callers.
- `impact query <file>` CLI subcommand: prints the DIRECT/INDIRECT tree-text report (or `--json`) for a file's blast radius, against an already-built index.
- Behavior tests for `impact query`: DIRECT/INDIRECT callers traced across a 3-file fixture, a leaf file with no callers, and a generic-`impl` regression (found by dogfooding against `impact-core` itself: `impl<'a> Indexer<'a>` was leaking `<'a>` into the reported qualified path) fixed via `impl_type_name`.

- Phase 2: `impact.toml`-driven contract detectors (`impact_core::config::DetectorConfig`) for all three remaining report sections — API (axum `.route(path, verb(handler))` registrations), EVENTS (marker-trait `impl Event for X`, or a configurable naming-suffix convention), DATABASE (`sqlx::query!`-family macros, naive `FROM`/`JOIN`/`INTO`/`UPDATE` table extraction) — plus TESTS (`#[test]`/`#[tokio::test]` detection feeding a reverse-reachability count). `ImpactReport` now carries `api`/`events`/`database`/`tests` alongside `direct`/`indirect`.
- The blast-radius engine's reverse-BFS now walks `Produces`/`Consumes`/`Reads`/`Writes` edges as reverse-dependency edges too, not just `Calls`/`References` — otherwise querying the file that *declares* an event or is the only writer of a table (rather than the file that calls into it) reported nothing, even though every producer/consumer of that contract is exactly its blast radius.
- 4 new fixtures (`contracts`, `naming_events`) and 4 new behavior tests covering all four contract kinds, the `NamingConvention` event strategy read from a real `impact.toml`, and the cross-cutting Produces/Consumes reverse-dependency behavior.

### Fixed

- Generic `impl<T> Type<T>` blocks no longer leak their type-parameter list into extracted qualified paths.
- Calls wrapped in a macro invocation (`assert!(handler.charge())`, `assert_eq!(...)`) were invisible to the call graph — tree-sitter doesn't parse macro arguments into `call_expression` nodes, just a flat token sequence — so every test written the normal way (`assert!(some_call())`) was silently excluded from TESTS counts and caller chains. Fixed with a dedicated macro-token-tree call scanner (`scan_macro_calls`), found by dogfooding the `contracts` fixture and noticing an expected test caller was missing.
- `#[test]`/`#[tokio::test]` detection was reading a `path` field on the `attribute` node that doesn't exist in this tree-sitter-rust grammar (silently always `None`), so no function was ever marked as a test. Fixed to read the `attribute` node's own text instead.

- Phase 3: a deterministic `--change` grammar (`impact_core::change`, `ChangeSpec`/`parse_change`) — `rename`, `remove`, `remove variant <Enum>::<Variant>`, `remove field <Type>.<field>`, `change signature of` — parsed by hand, never NLP, so unparseable input is a hard error with a usage hint rather than a best-effort guess. `impact change "<description>"` CLI subcommand.
- Enum variants are now indexed as their own symbols, and match-arm patterns (`Enum::Variant`) are tracked as `References` edges — needed so `remove variant Enum::Variant` has something precise to resolve against instead of only working at whole-enum granularity.
- `Resolver` (refactored out of the linker for reuse by symbol-mode queries): a three-tier name resolver — exact qualified path, then `Enum::Variant`-shaped "last two segments", then bare short name — shared by call-site linking and `--change`/symbol-mode target resolution.
- `compute_symbol_impact`/`compute_change_impact`: the same blast-radius engine as file-mode, seeded from one resolved symbol instead of a whole file — `rename`, `remove`, and `change signature of` all reduce to this identical computation, differing only in what a human/agent should read into the result.
- 1 new fixture (`enum_variants`) and 4 new behavior tests covering variant removal across files (including through a `format!` macro argument), all three symbol-level change kinds agreeing on the same target, and both error paths (unparseable grammar, unresolved target).

### Fixed

- `Resolver` (and its linker predecessor) only considered `Function`/`Field`/`Contract` nodes, so a `--change` target naming a type directly (`remove PaymentService`, or `remove field`'s type-path fallback) always failed to resolve even when the type was indexed. Now every non-`Module` node kind is a valid resolution target.

- Phase 4: MCP stdio server (`impact mcp`), hand-rolled line-delimited JSON-RPC 2.0 (no MCP SDK dependency, matching the `palace-rs` sibling project's own server) exposing `impact_index`/`impact_file`/`impact_change` as tools with full JSON Schema. `impact index --force` wipes and fully re-indexes a project (`Cache::clear`), for when the cache itself might be stale in a way content hashes can't detect (e.g. after upgrading `impact`).
- `impact-cli`'s three subcommands and the three MCP tools now share one computation layer (`ops.rs`) instead of each reimplementing indexing/querying/change-resolution — the CLI and MCP surfaces render the same `IndexStats`/`ImpactReport` values, never independently recomputed.
- 4 new behavior tests driving `impact mcp` over its real stdio protocol: `initialize`/`tools/list` describe the server, an unknown method is a proper JSON-RPC error, all three tools produce results matching the CLI's already-verified output for the same fixture, and a tool-level failure (bad grammar) comes back inside the tool result rather than as a protocol error.

- Phase 5: cross-project workspace matching (`impact_core::workspace`). A `workspace.toml` registers sibling projects (each with an optional `cache_dir` override); `--workspace`/`workspace_path` on `query`/`change` and the `impact_file`/`impact_change` MCP tools extends the local report with which other registered projects share an API route/event/table identity, tiered `Declared` (a `[[links]]` entry names the exact contract) / `Strong` (a link relates the two projects generally) / `Weak` (identity match only, nothing declared) — deterministic given the same workspace and indexed graphs, never a fuzzy score. A sibling project with no cache yet is silently skipped, not an error.
- 3 new fixtures (`workspace_backend`/`workspace_web`/`workspace_reporting`, sharing event contracts by name) and 4 new behavior tests: all three confidence tiers from one workspace, an unindexed sibling being skipped rather than erroring, and the MCP `workspace_path` plumbing reaching the same matcher the CLI tests already verified in full.

- Phase 6: `impact-lang-ts`, a second `LanguageAdapter` (TypeScript — functions, classes, methods, cross-file call resolution) written specifically to prove the adapter boundary: nothing in `impact-core` changed to support it. Registered alongside `RustAdapter` in the same `Indexer`, so a project mixing both languages gets both indexed, linked, and queried through identical machinery. Deliberately scoped down from the Rust adapter — no contract detection (an honest empty result, not a stub) and no test-attribute detection (JS/TS test conventions vary too much to guess).
- 1 new fixture (`mixed_lang`, one Rust file plus a 3-file TypeScript call chain including a class method) and 2 new behavior tests: cross-file TypeScript call resolution through the same DIRECT/INDIRECT engine Rust uses, and confirmation that the Rust file in the same project is indexed by `RustAdapter` unaffected by `TsAdapter` also being registered.

All seven phases of the original plan are now complete: scaffolding, the call-graph engine, contract detectors (API/EVENTS/DATABASE/TESTS), the `--change` grammar, the MCP server, cross-project workspace matching, and a second language adapter proving the core is actually language-agnostic. 21 behavior tests across 11 fixtures, all five quality gates green throughout.

- `README.md`: what the tool does, how it works (structural resolution, over-report philosophy), CLI/MCP/`--change`-grammar reference, `impact.toml`/`workspace.toml` config shapes, architecture table, development gates.
- `LICENSE` (MIT) — `Cargo.toml` already declared `license = "MIT"` with no accompanying file.
- Per-crate `description`/`keywords`/`categories`/`homepage` metadata on all four crates.

- Multi-language expansion, phase 1: React and React Native support in `impact-lang-ts` (not a new crate — both are TypeScript/JavaScript with JSX). `TsAdapter` now claims `.tsx`/`.jsx`/`.js`/`.mjs` alongside `.ts`, selecting `tree-sitter-typescript`'s TSX grammar per file (verified empirically to parse plain JSX-containing JavaScript with zero errors and identical node kinds to what the adapter already handled) except for `.ts` itself, which keeps the plain TypeScript grammar because it and TSX genuinely disagree on `<Foo>bar` legacy type-assertion syntax. No new extraction logic needed.
- 2 new behavior tests: cross-file call resolution through a JSX expression in both a `.tsx` function component and a plain `.jsx` file (no TypeScript syntax at all), and updated symbol/file counts on the existing mixed-language test.

- Multi-language expansion, phase 2: `impact-lang-python`, a new `LanguageAdapter` (`tree-sitter-python`) mirroring `impact-lang-ts`'s structure and scope boundaries — functions, classes, methods, cross-file call resolution, no contract detection. Unlike TypeScript, this adapter *does* detect tests: pytest's real discovery rule ("any function/method name starting with `test`") is unambiguous and framework-independent, unlike JS/TS's fragmented Jest/Vitest/Mocha conventions, so `is_test` is wired up here.
- 1 new fixture (`python_lang`, a 4-file chain including a class method and a pytest-style test in its own file) and 1 new behavior test covering cross-file call resolution and test detection together.

- Multi-language expansion, phase 3: `impact-lang-go`, a new `LanguageAdapter` (`tree-sitter-go`). Structurally different from every other adapter: Go methods are top-level declarations carrying a receiver (`func (t T) Method()`), not nested inside a class/impl body, so the qualified path is built from the receiver's type name directly rather than via recursion into an enclosing block. Detects tests via the standard-library `go test` convention (`TestXxx` in a `_test.go` file) — unambiguous, not a third-party framework choice.
- 1 new fixture (`go_lang`, a 4-file same-package chain including an unqualified same-package call, a receiver method, and a `_test.go` file) and 1 new behavior test.

- Multi-language expansion, phase 4: `impact-lang-kotlin` (Android — Java explicitly out of scope), a new `LanguageAdapter` (`tree-sitter-kotlin-ng`). This grammar doesn't field-name a function's/class's body at all (`child_by_field_name("body")` returns `None`); found via a real parse-tree dump before writing any extraction code, so the adapter finds `function_body`/`class_body` by child *kind* instead. Detects tests via the `@Test` annotation (JUnit, matching both JUnit4's bare `@Test` and JUnit5's fully-qualified form by extracting the rightmost path segment) — unambiguous and near-universal on Android, unlike TypeScript's fragmented test-framework situation.
- 1 new fixture (`kotlin_lang`, a 4-file chain including a class method and a `@Test`-annotated JUnit test) and 1 new behavior test.

- Multi-language expansion, phase 5 (final): `impact-lang-swift`, a new `LanguageAdapter` (`tree-sitter-swift`) — sequenced last since it's the only community-maintained (not tree-sitter-org) grammar of the six languages now supported, and turned up the sharpest API surprise: `call_expression` has no `function`/`arguments` fields at all, so the callee is purely positional (`child(0)`), matching the same defensive choice `impact-lang-kotlin` already needed. Detects tests via XCTest's real convention — a `test`-prefixed method inside a class that inherits `XCTestCase` (checked via its `inheritance_specifier` children), not just any `test`-prefixed method anywhere.
- 1 new fixture (`swift_lang`, a 4-file chain including a class method and an `XCTestCase` subclass whose test calls through a nested `XCTAssertTrue(...)` wrapper, proving nested-call resolution) and 1 new behavior test.

All five phases of the multi-language expansion are now complete: React/React Native (via `impact-lang-ts`), Python, Go, Kotlin (Android), and Swift. `impact` now indexes, links, and queries seven languages (Rust, TypeScript/TSX, JavaScript/JSX, Python, Go, Kotlin, Swift) through one unchanged core — every new adapter added zero lines to `impact-core`, the strongest evidence yet that the language-agnostic architecture holds. 42 behavior tests across 15 fixtures, all five quality gates green throughout. Every new adapter's field names and node shapes were verified against real tree-sitter parse-tree dumps before any extraction code was written, catching real API surprises (Kotlin's and Swift's ungated `body`/`function` fields) before they became silent bugs rather than after.
