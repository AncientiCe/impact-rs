# Measuring accuracy

`measure.py` compares the callers `impact` finds with the references a language server finds, on open-source projects pinned to one commit each (`projects.json`).

## Results

Python, TypeScript and Rust, 200 functions per project, seed 73409, measured on Windows on 2026-12-24:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| httpx | both | 97% (477/494) | 97% (426/439) | 35% (7/20) | 6% (44/775) |
| Flask | both | 98% (489/499) | 100% (417/418) | 19% (44/235) | 4% (28/639) |
| Hono | both | 94% (2457/2617) | 100% (2119/2123) | 32% (17/53) | 15% (323/2215) |
| Zod | both | 96% (1526/1583) | 94% (1203/1281) | 34% (17/50) | 8% (284/3756) |
| ripgrep | 0.13.0 | 98% (390/398) | 99% (207/210) | 89% (51/57) | 10% (132/1331) |
| | 0.14.0 | 98% (322/328) | 96% (255/267) | 68% (26/38) | 5% (41/882) |
| axum | 0.13.0 | 99% (729/735) | 99% (550/553) | 91% (30/33) | 8% (149/1889) |
| | 0.14.0 | 99% (324/328) | 97% (219/225) | 92% (33/36) | 3% (72/2295) |

"Callers found" counts every confidence tier. "Right" is the share of the callers listed in a tier that the language server confirms.

0.13.0 and 0.14.0 index the Python and TypeScript projects the same. They index different functions in the Rust ones, so their samples differ. On all the functions there (which include the ones the changes were made on), ripgrep has the same mistakes in both versions and axum has fewer in 0.14.0:

| Project | Version | Functions | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|---|
| ripgrep | 0.13.0 | 2241 | 99% (5069/5139) | 97% (3136/3222) | 79% (379/479) | 11% (1554/14123) |
| | 0.14.0 | 2245 | 99% (5069/5139) | 97% (3189/3275) | 79% (362/461) | 11% (1518/13891) |
| axum | 0.13.0 | 1123 | 98% (2295/2337) | 97% (1347/1391) | 58% (135/234) | 6% (813/14740) |
| | 0.14.0 | 1140 | 99% (2311/2340) | 99% (1357/1374) | 57% (139/246) | 5% (815/15239) |

Most of the wrong `exact` results in three samples are callers the language server doesn't see: 68 of Zod's 78 are in packages that import `zod` by name, which needs its npm dependencies installed, 11 of httpx's 13 call its `main`, which it imports inside a `try`, and 11 of ripgrep's 12 are Unix-only tests, measured on Windows.

Go, 200 functions per project (chi has 133), seed 90125, measured in Docker on 2026-12-23. "Now" here and below is the code released as 0.14.0:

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

Swift, 200 functions per project, seed 71993, measured in Docker on 2026-12-24. "Unreleased" is the code after 0.14.0, which follows the types of what a method is called on and of what it is given:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| swift-argument-parser | 0.14.0 | 98% (521/529) | 95% (134/141) | 71% (232/326) | 50% (155/313) |
| | unreleased | 98% (521/529) | 98% (423/433) | 62% (92/148) | 33% (6/18) |
| SwiftFormat | 0.14.0 | 99% (1203/1216) | 100% (473/473) | 68% (539/788) | 68% (191/280) |
| | unreleased | 99% (1201/1216) | 100% (1077/1077) | 75% (119/159) | 56% (5/9) |
| Vapor | 0.14.0 | 99% (925/930) | 99% (89/90) | 72% (267/369) | 20% (569/2861) |
| | unreleased | 100% (927/930) | 97% (866/892) | 30% (52/173) | 3% (9/268) |

C++, 200 functions per project, the same seed and day:

| Project | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|
| LevelDB | 0.14.0 | 100% (728/728) | 100% (357/357) | 77% (118/153) | 37% (299/812) |
| | unreleased | 100% (728/728) | 100% (762/765) | 100% (3/3) | 33% (3/9) |
| fmt | 0.14.0 | 93% (299/320) | 77% (134/175) | 21% (105/495) | 6% (241/3826) |
| | unreleased | 93% (298/320) | 80% (216/270) | 18% (73/409) | 6% (182/2807) |
| Catch2 | 0.14.0 | 98% (378/384) | 100% (29/29) | 81% (345/425) | 27% (82/300) |
| | unreleased | 98% (378/384) | 100% (30/30) | 86% (417/486) | 30% (9/30) |

Over the six projects, both versions find 99% of the callers (4,054 and 4,053 of 4,107). The unreleased one lists 3,374 right callers as `exact` instead of 1,216, and 3,549 wrong ones as `probable` or `heuristic` instead of 7,805. In some projects a smaller share of its `probable` callers is right, because the clear ones are now `exact`.

`--of` samples Swift initializers or computed properties instead of functions:

| Project | Sampled | Version | Callers found | `exact` right | `probable` right | `heuristic` right |
|---|---|---|---|---|---|---|
| swift-argument-parser | 200 initializers | 0.14.0 | 95% (924/974) | 97% (456/468) | 28% (467/1654) | 22% (5/23) |
| | | unreleased | 99% (963/974) | 97% (579/597) | 26% (388/1491) | 0% (0/34) |
| SwiftFormat | all 68 initializers | 0.14.0 | 100% (3335/3341) | 100% (3151/3151) | 14% (184/1302) | none |
| | | unreleased | 100% (3336/3341) | 100% (3242/3242) | 31% (94/308) | none |
| Vapor | 200 initializers | 0.14.0 | 96% (886/921) | 98% (641/655) | 80% (156/196) | 23% (93/407) |
| | | unreleased | 99% (909/921) | 98% (861/877) | 57% (38/67) | 12% (14/114) |
| swift-argument-parser | 200 properties | 0.14.0 | 97% (564/579) | 98% (176/179) | 79% (151/191) | 21% (237/1108) |
| | | unreleased | 97% (564/579) | 99% (442/447) | 45% (68/152) | 16% (54/348) |
| SwiftFormat | 200 properties | 0.14.0 | 97% (3017/3125) | 99% (89/90) | 99% (2257/2269) | 17% (671/4066) |
| | | unreleased | 96% (3011/3125) | 100% (2884/2885) | 95% (88/93) | 9% (39/453) |
| Vapor | 200 properties | 0.14.0 | 100% (846/850) | 92% (87/95) | 46% (116/251) | 24% (643/2716) |
| | | unreleased | 100% (846/850) | 96% (775/810) | 11% (24/222) | 10% (47/487) |

0.13.0 found between 32% and 93% of the callers of functions in these projects, measured on other samples, and didn't index Swift initializers or computed properties.

The Swift and C++ changes were made on these same six projects, with other functions, so there is no project here that was only measured afterwards. swift-argument-parser and SwiftFormat have so few initializers that every sample has the same ones.

What `impact` still gets wrong there:

- An overload can't be chosen where the type of an argument isn't known, or where overloads differ in something that isn't compared, like `const`, `&&` or `async`. Then the call goes to each that can take it, as `probable`.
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

Each other project takes up to about a minute. `--show` prints missed callers and the wrong results of each kind. `--seed` picks other functions. `--of initializers` and `--of properties` sample those of the Swift projects. rust-analyzer runs the build scripts and procedural macros of the projects it loads.

## What counts

- The functions are a random sample of the ones `impact` indexed outside tests, benchmarks and examples. One it failed to index can't be picked, so that kind of miss doesn't show. Different `impact` versions can index different functions, so their samples can differ too.
- A caller counts as found if `impact` lists the function the reference stands in, or anything around that function.
- Imports, comments and declarations of the same name (an override, an overload) are not callers.
- Python's `__init__` is left out, because Pyright doesn't list the places that construct a class.
- Functions written inside a `macro_rules!` are left out, because rust-analyzer lists no references to them. (0.13.0 doesn't index any.)
- For Hono and Zod, methods that override or are overridden are left out (16 and 31 here), because the TypeScript server answers for all of them at once.
- For Go, methods that implement an interface's method, and those of an interface something implements, are left out (between 6 and 127 per project here), because `gopls` answers for all of them at once.
- For Kotlin, methods that override or are overridden are left out (between 119 and 125 per project here), because the Kotlin server counts a call of an override as a call of the overridden method.
- Callers of Kotlin code in Java files are left out, because `impact` doesn't read Java.
- For Swift and C++, members that override, are overridden or implement a protocol's member are left out (between 0 and 80 per project here), for the same reason.
- For Swift and C++, missing a reference doesn't count where the function's name isn't written. The servers also list C++ conversions, macros and variables like `Slice text("abc")`, and Swift result builders: up to 4,061 references per project, most of them Catch2's `REQUIRE` and `CHECK`. `impact` finds some of those, which counts as right.
- For C++, references and listed callers are left out if the server can't tell what they go to, as in a template where that depends on a type. That is 1,535 in fmt, 234 in Catch2 and 7 in LevelDB. Macros that `impact` took for functions are left out too (8 in fmt, 7 in Catch2).
- Swift files outside the package and C++ files outside the build are left out, such as SwiftFormat's `Snapshots/` and four of LevelDB's tests. So is Vapor's OpenAPI module, which its default build leaves empty.
- Callers in chi's `_examples/` are not checked, because `gopls` doesn't load it. Functions only built with a tag that isn't set are left out.
- Callers in axum's `examples/` and `axum-macros/tests/` are not checked, because rust-analyzer doesn't load them.

The language server isn't always right. rust-analyzer skips code for other platforms, so callers in ripgrep's Unix-only tests count as wrong here. `gopls`, `clangd` and `sourcekit-lsp` do the same with files or code for other platforms and build settings. The projects' npm dependencies aren't installed, which hides some references from the TypeScript server. The script also stops that server from fetching type packages by itself, because they arrived while it answered and gave Zod other results from one run to the next. All of these count against `impact`.
