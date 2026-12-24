# Measuring accuracy

`measure.py` compares the callers `impact` finds with the references a language server finds, on open-source projects pinned to one commit each (`projects.json`).

## Results

Python, TypeScript and Rust, 200 functions per project that both versions index, seed 30977, measured on Windows on 2026-12-24:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| httpx | 0.14.0 | 97% (521/538) | 98% (415/422) | 85% (62/73) | 7% (44/622) |
| | 0.15.0 | 100% (537/539) | 98% (527/536) | 12% (5/40) | 5% (4/74) |
| Flask | 0.14.0 | 98% (499/507) | 100% (444/444) | 29% (29/100) | 5% (26/517) |
| | 0.15.0 | 100% (507/507) | 100% (495/496) | 4% (8/210) | 10% (4/42) |
| Hono | 0.14.0 | 95% (1140/1196) | 98% (853/868) | 79% (50/63) | 10% (167/1664) |
| | 0.15.0 | 97% (1160/1195) | 99% (994/1007) | 38% (6/16) | 32% (78/240) |
| Zod | 0.14.0 | 91% (1072/1178) | 99% (578/581) | 98% (256/261) | 7% (224/3229) |
| | 0.15.0 | 93% (1100/1179) | 100% (835/838) | 98% (244/249) | 10% (7/67) |
| ripgrep | 0.14.0 | 99% (396/402) | 99% (267/269) | 81% (48/59) | 8% (81/1033) |
| | 0.15.0 | 99% (397/402) | 99% (396/401) | 0% (1/395) | 0% (0/18) |
| axum | 0.14.0 | 99% (666/671) | 100% (227/228) | 85% (34/40) | 14% (405/2887) |
| | 0.15.0 | 99% (667/671) | 99% (646/650) | 6% (13/206) | 2% (8/416) |

"Callers found" counts every confidence tier. "Right" is the share of the callers listed in a tier that the language server confirms.

0.15.0 follows the types of what a method is called on, in these languages too. No caller that 0.14.0 finds in these samples is missing from it. Over the six projects it finds 4,368 of 4,493 callers instead of 4,294 of 4,492, lists 3,893 right callers as `exact` instead of 2,784, and lists 1,595 wrong ones as `probable` or `heuristic` instead of 9,122. A smaller share of its `probable` callers is right, because the clear ones are now `exact`. What is left are mostly calls through a trait or base class, listed as calls of each function that implements it, which a language server doesn't do.

The changes were made on these same six projects, with other functions.

Go, 200 functions per project (chi has 133), seed 90125, measured in Docker on 2026-12-23. "Now" here and in the next table is the code released as 0.14.0. In 0.15.0 these projects keep every call listed there, and gain uses of fields and what is behind a Kotlin guard:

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

Swift, 200 functions per project that both versions index, seed 64087, measured in Docker on 2026-12-24. 0.15.0 follows the types of what a method is called on and of what it is given:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| swift-argument-parser | 0.14.0 | 99% (486/492) | 95% (121/128) | 87% (215/248) | 50% (150/301) |
| | 0.15.0 | 100% (492/492) | 98% (415/423) | 68% (69/102) | 31% (8/26) |
| SwiftFormat | 0.14.0 | 100% (2362/2372) | 100% (548/550) | 85% (1545/1812) | 50% (269/543) |
| | 0.15.0 | 99% (2356/2372) | 100% (1419/1421) | 97% (926/958) | 38% (11/29) |
| Vapor | 0.14.0 | 98% (626/640) | 100% (59/59) | 60% (228/382) | 15% (339/2321) |
| | 0.15.0 | 100% (639/640) | 95% (564/596) | 40% (61/151) | 8% (14/182) |

C++, 200 functions per project, the same seed and day:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| LevelDB | 0.14.0 | 100% (673/673) | 100% (358/359) | 91% (134/147) | 27% (211/796) |
| | 0.15.0 | 100% (673/673) | 100% (672/675) | 100% (25/25) | 100% (6/6) |
| fmt | 0.14.0 | 92% (309/337) | 87% (162/186) | 37% (150/404) | 6% (142/2391) |
| | 0.15.0 | 92% (309/337) | 89% (290/326) | 16% (149/910) | 16% (13/81) |
| Catch2 | 0.14.0 | 98% (320/328) | 96% (24/25) | 87% (329/377) | 13% (61/475) |
| | 0.15.0 | 98% (320/328) | 96% (26/27) | 89% (386/436) | 8% (2/26) |

Over the six projects, both versions find 99% of the callers (4,776 and 4,789 of 4,842). 0.15.0 lists 3,386 right callers as `exact` instead of 1,272, and 1,262 wrong ones as `probable` or `heuristic` instead of 6,424.

`--of` samples Swift initializers or computed properties instead of functions (seed 71993):

| Project | Sampled | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|---|
| swift-argument-parser | 200 initializers | 0.14.0 | 95% (924/974) | 97% (456/468) | 28% (467/1654) | 22% (5/23) |
| | | 0.15.0 | 99% (963/974) | 97% (579/597) | 26% (388/1491) | 0% (0/34) |
| SwiftFormat | all 68 initializers | 0.14.0 | 100% (3335/3341) | 100% (3151/3151) | 14% (184/1302) | none |
| | | 0.15.0 | 100% (3336/3341) | 100% (3242/3242) | 31% (94/308) | none |
| Vapor | 200 initializers | 0.14.0 | 96% (886/921) | 98% (641/655) | 80% (156/196) | 23% (93/407) |
| | | 0.15.0 | 99% (909/921) | 98% (861/877) | 57% (38/67) | 12% (14/114) |
| swift-argument-parser | 200 properties | 0.14.0 | 97% (564/579) | 98% (176/179) | 79% (151/191) | 21% (237/1108) |
| | | 0.15.0 | 97% (564/579) | 99% (442/447) | 45% (68/152) | 16% (54/348) |
| SwiftFormat | 200 properties | 0.14.0 | 97% (3017/3125) | 99% (89/90) | 99% (2257/2269) | 17% (671/4066) |
| | | 0.15.0 | 96% (3011/3125) | 100% (2884/2885) | 95% (88/93) | 9% (39/453) |
| Vapor | 200 properties | 0.14.0 | 100% (846/850) | 92% (87/95) | 46% (116/251) | 24% (643/2716) |
| | | 0.15.0 | 100% (846/850) | 96% (775/810) | 11% (24/222) | 10% (47/487) |

0.13.0 found between 32% and 93% of the callers of functions in these projects, measured on other samples, and didn't index Swift initializers or computed properties.

The Swift and C++ changes were made on these same six projects, with other functions, so there is no project here that was only measured afterwards. swift-argument-parser and SwiftFormat have so few initializers that every sample has the same ones.

What `impact` still gets wrong there:

- An overload can't be chosen where the type of an argument isn't known, or where overloads differ in something that isn't compared, like a parameter that is `inout`. Then the call goes to each that can take it, as `probable`.
- Swift or C++ code that the parser can't read can lose the type around it, and the names it declares.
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

Each other project takes up to about a minute. `--show` prints missed callers and the wrong results of each kind. `--seed` picks other functions. `--also-in` takes a second `impact` binary and samples only what both index, to compare the two. `--of initializers` and `--of properties` sample those of the Swift projects. rust-analyzer runs the build scripts and procedural macros of the projects it loads.

## What counts

- The functions are a random sample of the ones `impact` indexed outside tests, benchmarks and examples. One it failed to index can't be picked, so that kind of miss doesn't show. Different `impact` versions can index different functions, so their samples can differ too.
- A caller counts as found if `impact` lists the function the reference stands in, or anything around that function.
- Imports, comments and declarations of the same name (an override, an overload) are not callers.
- Python's `__init__` is left out, because Pyright doesn't list the places that construct a class.
- Functions written inside a `macro_rules!` are left out, because rust-analyzer lists no references to them. (0.13.0 doesn't index any.)
- For Hono and Zod, methods that override or are overridden are left out (about 20 and 30 here), because the TypeScript server answers for all of them at once.
- For Go, methods that implement an interface's method, and those of an interface something implements, are left out (between 6 and 127 per project here), because `gopls` answers for all of them at once.
- For Kotlin, methods that override or are overridden are left out (between 119 and 125 per project here), because the Kotlin server counts a call of an override as a call of the overridden method.
- Callers of Kotlin code in Java files are left out, because `impact` doesn't read Java.
- For Swift and C++, members that override, are overridden or implement a protocol's member are left out (between 0 and 80 per project here), for the same reason.
- For Swift and C++, missing a reference doesn't count where the function's name isn't written. The servers also list C++ conversions, macros and variables like `Slice text("abc")`, and Swift result builders: up to 4,061 references per project, most of them Catch2's `REQUIRE` and `CHECK`. `impact` finds some of those, which counts as right.
- For C++, references and listed callers are left out if the server can't tell what they go to, as in a template where that depends on a type. That is 1,535 in fmt, 234 in Catch2 and 7 in LevelDB. Macros that `impact` took for functions are left out too (8 in fmt, 7 in Catch2).
- Swift files outside the package and C++ files outside the build are left out, such as SwiftFormat's `Snapshots/` and four of LevelDB's tests. So is Vapor's OpenAPI module, which its default build leaves empty.
- Callers in chi's `_examples/` are not checked, because `gopls` doesn't load it. Functions only built with a tag that isn't set are left out.
- Callers in Hono's `adapters/` and `build/`, and in the packages next to Zod's own, are not checked. They import `hono` or `zod` by name, which the TypeScript server can't open without their npm dependencies.
- Callers in axum's `examples/` and `axum-macros/tests/` are not checked, because rust-analyzer doesn't load them.

The language server isn't always right. rust-analyzer skips code for other platforms, so callers in ripgrep's Unix-only tests count as wrong here. `gopls`, `clangd` and `sourcekit-lsp` do the same with files or code for other platforms and build settings. The projects' npm dependencies aren't installed, which hides some references from the TypeScript server. The script also stops that server from fetching type packages by itself, because they arrived while it answered and gave Zod other results from one run to the next. All of these count against `impact`.
