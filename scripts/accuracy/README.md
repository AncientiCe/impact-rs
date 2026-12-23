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

Swift, 200 functions per project, seed 60221, measured in Docker on 2026-12-24:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| swift-argument-parser | 0.13.0 | 61% (256/419) | 81% (77/95) | 79% (124/156) | 22% (56/259) |
| | now | 99% (496/502) | 94% (131/140) | 71% (210/296) | 40% (155/387) |
| SwiftFormat | 0.13.0 | 92% (765/830) | 50% (361/727) | 60% (378/634) | 20% (28/138) |
| | now | 99% (1930/1940) | 100% (386/386) | 82% (1358/1666) | 39% (186/471) |
| Vapor | 0.13.0 | 93% (826/884) | 95% (358/376) | 58% (98/169) | 10% (368/3605) |
| | now | 99% (905/915) | 98% (406/416) | 77% (311/404) | 10% (188/1877) |

C++, 200 functions per project (0.13.0 indexes 184 in fmt), seed 8417, measured in Docker on 2026-12-23:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| LevelDB | 0.13.0 | 82% (422/514) | 97% (237/244) | 90% (94/105) | 26% (92/357) |
| | now | 100% (716/716) | 100% (447/448) | 84% (152/182) | 25% (179/705) |
| fmt | 0.13.0 | 32% (120/379) | 49% (33/68) | 27% (37/135) | 5% (61/1327) |
| | now | 95% (302/318) | 83% (191/229) | 23% (136/590) | 5% (168/3119) |
| Catch2 | 0.13.0 | 81% (314/390) | 100% (58/58) | 67% (2/3) | 57% (262/458) |
| | now | 99% (305/309) | 96% (23/24) | 80% (239/299) | 19% (106/549) |

0.13.0 doesn't index Swift initializers or computed properties. `--of` samples those instead of functions:

| Project | Sampled | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| swift-argument-parser | 200 initializers | 95% (924/974) | 97% (456/468) | 28% (467/1654) | 22% (5/23) |
| SwiftFormat | all 68 initializers | 100% (3335/3341) | 100% (3151/3151) | 14% (184/1302) | none |
| Vapor | 200 initializers | 96% (794/830) | 97% (555/570) | 75% (166/222) | 26% (89/338) |
| swift-argument-parser | 200 properties | 97% (565/580) | 99% (201/203) | 86% (150/174) | 20% (214/1087) |
| SwiftFormat | 200 properties | 78% (2819/3613) | 99% (104/105) | 99% (2108/2121) | 20% (607/2988) |
| Vapor | 200 properties | 99% (747/751) | 96% (73/76) | 60% (93/155) | 17% (582/3397) |

The Swift and C++ changes were made on these same six projects, with other functions, so there is no project here that was only measured afterwards. swift-argument-parser and SwiftFormat have so few initializers that every sample has the same ones.

What `impact` still gets wrong there:

- It doesn't follow the type of what a Swift or C++ method is called on. `cart.add(row)` goes to every `add` that takes such arguments, as `probable` or `heuristic`.
- Swift or C++ code that the parser can't read can lose the type around it. Nearly all of SwiftFormat's missed properties are uses of one rule, `indent`, whose file is like that.
- In a template, `clangd` often can't say which function a call goes to, and lists none. Many of the wrong `exact` results in fmt are such calls.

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

Each other project takes up to about a minute. `--show` prints missed callers and wrong `exact` results. `--seed` picks other functions. `--of initializers` and `--of properties` sample those of the Swift projects. rust-analyzer runs the build scripts and procedural macros of the projects it loads.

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
- For Swift and C++, members that override, are overridden or implement a protocol's member are left out (between 0 and 81 per project here), for the same reason.
- For Swift and C++, missing a reference doesn't count where the function's name isn't written. The servers also list C++ conversions, macros and variables like `Slice text("abc")`, and Swift result builders: up to 3,576 references per project, most of them Catch2's `REQUIRE` and `CHECK`. `impact` finds some of those, which counts as right.
- For C++, references and listed callers are left out if the server can't tell what they go to, as in a template where that depends on a type. That is 1,677 in fmt and between 15 and 193 elsewhere. Macros that `impact` took for functions are left out too (12 in fmt, 8 in Catch2).
- Swift files outside the package and C++ files outside the build are left out, such as SwiftFormat's `Snapshots/` and four of LevelDB's tests. So is Vapor's OpenAPI module, which its default build leaves empty.
- Callers in chi's `_examples/` are not checked, because `gopls` doesn't load it. Functions only built with a tag that isn't set are left out.
- Callers in axum's `examples/` and `axum-macros/tests/` are not checked, because rust-analyzer doesn't load them.

The language server isn't always right. rust-analyzer skips code for other platforms, so callers in ripgrep's Unix-only tests count as wrong here. `gopls`, `clangd` and `sourcekit-lsp` do the same with files or code for other platforms and build settings. The projects' npm dependencies aren't installed, which hides some references from the TypeScript server. All of these count against `impact`.
