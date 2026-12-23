# Measuring accuracy

`measure.py` compares the callers `impact` finds with the references a language server finds, on open-source projects pinned to one commit each (`projects.json`).

## Results

impact 0.13.0, 200 functions per project, seed 2026, measured on Windows on 2026-12-23:

| Project | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|
| httpx | 98% (466/477) | 99% (357/359) | 84% (65/77) | 6% (44/797) |
| Flask | 97% (427/439) | 99% (349/351) | 33% (44/134) | 5% (34/631) |
| Hono | 95% (1268/1341) | 98% (1096/1121) | 57% (56/98) | 5% (101/1960) |
| Zod | 97% (2171/2231) | 94% (1791/1897) | 96% (26/27) | 8% (302/3712) |
| ripgrep | 97% (459/472) | 96% (318/330) | 96% (24/25) | 12% (117/1016) |
| axum | 99% (595/604) | 89% (221/247) | 67% (32/48) | 11% (342/2996) |

"Callers found" counts every confidence tier. "Right" is the share of the callers listed in a tier that the language server confirms.

19 of axum's 26 wrong `exact` results are callers of `Body::from`, which has one implementation per source type. `impact` 0.13.0 treats them as one function. Later versions don't.

Go, 200 functions per project (chi has 133), seed 90125, measured in Docker on 2026-12-23. "Now" is the code after 0.13.0:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| cobra | 0.13.0 | 98% (768/782) | 99% (373/376) | 95% (349/366) | 82% (46/56) |
| | now | 100% (782/782) | 100% (781/783) | 100% (1/1) | none |
| gin | 0.13.0 | 100% (808/809) | 100% (693/695) | 93% (38/41) | 13% (77/605) |
| | now | 100% (809/809) | 100% (786/786) | 100% (16/16) | 88% (7/8) |
| caddy | 0.13.0 | 93% (608/653) | 99% (396/399) | 93% (189/204) | 8% (23/297) |
| | now | 100% (653/653) | 100% (639/641) | 75% (9/12) | 18% (5/28) |
| chi | 0.13.0 | 93% (422/453) | 99% (292/294) | 71% (96/135) | 40% (34/86) |
| | now | 100% (453/453) | 100% (453/453) | none | none |
| Hugo | 0.13.0 | can't index it | | | |
| | now | 99% (570/573) | 98% (565/575) | 100% (3/3) | 10% (2/21) |

cobra, gin and caddy are the projects the Go changes were made on, with other functions. chi and Hugo were only measured afterwards, though a call form missing in an earlier Hugo sample was then added. The two calls of `min` missed in Hugo here have been fixed since, too.

Kotlin, 200 functions per project, seed 2718, measured in Docker on 2026-12-23:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| clikt | 0.13.0 | 75% (658/876) | 87% (174/200) | 72% (252/349) | 14% (230/1651) |
| | now | 99% (828/837) | 100% (772/775) | 67% (56/83) | none |
| detekt | 0.13.0 | 71% (310/436) | 97% (130/134) | 75% (144/192) | 8% (35/418) |
| | now | 100% (456/457) | 99% (389/392) | 82% (67/82) | 0% (0/2) |
| Moshi | 0.13.0 | 93% (580/621) | 77% (173/225) | 36% (146/411) | 38% (261/681) |
| | now | 98% (694/710) | 100% (607/607) | 66% (87/131) | 0% (0/11) |

clikt and detekt are the projects the Kotlin changes were made on, with other functions. Moshi was only measured afterwards. Many of its tests are in Java, which `impact` doesn't read: callers there are left out of the table, and with them it finds 78% (694/894).

The two versions index different functions, so their samples differ.

Swift and C++, 200 functions per project (fmt has 184), seed 5150, measured in Docker on 2026-12-23 with the code after 0.13.0:

| Project | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|
| swift-argument-parser | 58% (237/410) | 82% (84/102) | 75% (113/150) | 18% (42/229) |
| SwiftFormat | 96% (1569/1638) | 53% (401/757) | 33% (326/984) | 87% (844/971) |
| Vapor | 88% (516/585) | 75% (38/51) | 63% (152/242) | 11% (328/2966) |
| LevelDB | 83% (387/466) | 96% (214/224) | 87% (71/82) | 26% (103/401) |
| fmt | 29% (131/450) | 49% (33/68) | 27% (37/135) | 5% (61/1327) |
| Catch2 | 77% (235/306) | 100% (42/42) | 33% (2/6) | 62% (191/306) |

Nothing in `impact` has been changed for these projects. For Swift and C++ it goes by names, without following types across files, and:

- Functions of one name in one type or file are one function to it: Swift and C++ overloads, and every GoogleTest `TEST(...)` or Catch2 `TEST_CASE(...)` of a file. Calls in all of those tests but one count as missed, which is 136 of the 195 missed references in LevelDB and 161 of the 205 in Catch2.
- Swift's `tokens[index]` is read as a call of a function named `tokens`. That is 284 of the 356 wrong `exact` results in SwiftFormat.
- Swift initializers and computed properties, and C++ `new` expressions and constructors' initializer lists, aren't read as calls or callers.

## Running it

It needs Python 3.10 or newer, Git, and these on `PATH`:

- `impact`, or the path to a binary passed as `--impact`
- for httpx and Flask: `npm install -g pyright` (measured with 1.1.414)
- for Hono and Zod: `npm install -g typescript@5 typescript-language-server` (5.9.3 and 6.1.0)
- for ripgrep and axum: `rust-analyzer` (0.3.3162) and a Rust toolchain
- for the Go projects: `gopls` (0.25.0) and a Go toolchain (1.27.5), or Docker, as below
- for the Kotlin projects: JetBrains' `kotlin-lsp` (271.4960.0) and a JDK (21), or Docker, as below
- for the Swift projects: a Swift 6.4 toolchain, which has `sourcekit-lsp`, or Docker, as below
- for the C++ projects: `clangd` (19.1.7), CMake and a C++ compiler, or Docker, as below

```sh
python scripts/accuracy/measure.py --work /tmp/impact-accuracy
python scripts/accuracy/measure.py --work /tmp/impact-accuracy --show 20 flask
```

`go.Dockerfile` has what the Go projects need, and builds `impact` from this repository:

```sh
docker build -t impact-accuracy-go -f scripts/accuracy/go.Dockerfile scripts/accuracy
docker run --rm -v "$PWD:/repo:ro" -v impact-accuracy:/work -e CARGO_TARGET_DIR=/work/target -w /repo impact-accuracy-go sh -c \
  "cargo build --release --locked -p impact-cli && python3 scripts/accuracy/measure.py --work /work --impact /work/target/release/impact cobra gin caddy chi hugo"
```

`kotlin.Dockerfile` does the same for `clikt detekt moshi`. The Kotlin server runs the Gradle build of the projects it loads, which can take several minutes the first time.

`swift.Dockerfile` does it for `argument-parser swiftformat vapor`, and `cpp.Dockerfile` for `leveldb fmt catch2`. The script builds the Swift projects with their tests before measuring, and configures the C++ ones with CMake.

Each other project takes up to about a minute. `--show` prints missed callers and wrong `exact` results. `--seed` picks other functions. rust-analyzer runs the build scripts and procedural macros of the projects it loads.

## What counts

- The functions are a random sample of the ones `impact` indexed outside tests, benchmarks and examples. One it failed to index can't be picked, so that kind of miss doesn't show. Different `impact` versions can index different functions, so their samples can differ too.
- A caller counts as found if `impact` lists the function the reference stands in, or anything around that function.
- Imports, comments and declarations of the same name (an override, an overload) are not callers.
- Python's `__init__` is left out, because Pyright doesn't list the places that construct a class.
- Functions written inside a `macro_rules!` are left out, because rust-analyzer lists no references to them. (0.13.0 doesn't index any.)
- For Hono and Zod, methods that override or are overridden are left out (19 and 36 here), because the TypeScript server answers for all of them at once.
- For Go, methods that implement an interface's method, and those of an interface something implements, are left out (between 6 and 127 per project here), because `gopls` answers for all of them at once.
- For Kotlin, methods that override or are overridden are left out (between 119 and 125 per project here), because the Kotlin server counts a call of an override as a call of the overridden method.
- Callers of Kotlin code in Java files are left out, because `impact` doesn't read Java.
- For Swift and C++, methods that override, are overridden or implement a protocol's method are left out (between 3 and 91 per project here), for the same reason.
- For Swift and C++, a reference counts only where the function's name is written. The servers also list C++ conversions and macros, and Swift result builders: up to 3,830 references per project, most of them Catch2's `REQUIRE` and `CHECK`. `impact` finds none of those.
- For C++, a listed caller is left out if the server can't tell what its call goes to, as in a template where that depends on a type. That is 399 callers in fmt and up to 2 elsewhere. Macros that `impact` took for functions are left out too (36 in fmt, 2 in Catch2).
- Swift files outside the package and C++ files outside the build are left out, such as SwiftFormat's `Snapshots/` and four of LevelDB's tests.
- Callers in chi's `_examples/` are not checked, because `gopls` doesn't load it. Functions only built with a tag that isn't set are left out.
- Callers in axum's `examples/` and `axum-macros/tests/` are not checked, because rust-analyzer doesn't load them.

The language server isn't always right. rust-analyzer skips code for other platforms, so callers in ripgrep's Unix-only tests count as wrong here. `gopls`, `clangd` and `sourcekit-lsp` do the same with files or code for other platforms and build settings. The projects' npm dependencies aren't installed, which hides some references from the TypeScript server. All of these count against `impact`.
