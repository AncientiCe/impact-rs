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

Go, Kotlin, Swift and C++ have not been measured.

## Running it

It needs Python 3.10 or newer, Git, and these on `PATH`:

- `impact`, or the path to a binary passed as `--impact`
- for httpx and Flask: `npm install -g pyright` (measured with 1.1.414)
- for Hono and Zod: `npm install -g typescript@5 typescript-language-server` (5.9.3 and 6.1.0)
- for ripgrep and axum: `rust-analyzer` (0.3.3162) and a Rust toolchain

```sh
python scripts/accuracy/measure.py --work /tmp/impact-accuracy
python scripts/accuracy/measure.py --work /tmp/impact-accuracy --show 20 flask
```

Each project takes up to about a minute. `--show` prints missed callers and wrong `exact` results. `--seed` picks other functions. rust-analyzer runs the build scripts and procedural macros of the projects it loads.

## What counts

- The functions are a random sample of the ones `impact` indexed outside tests, benchmarks and examples. One it failed to index can't be picked, so that kind of miss doesn't show. Different `impact` versions can index different functions, so their samples can differ too.
- A caller counts as found if `impact` lists the function the reference stands in, or anything around that function.
- Imports, comments and declarations of the same name (an override, an overload) are not callers.
- Python's `__init__` is left out, because Pyright doesn't list the places that construct a class.
- Functions written inside a `macro_rules!` are left out, because rust-analyzer lists no references to them. (0.13.0 doesn't index any.)
- For Hono and Zod, methods that override or are overridden are left out (19 and 36 here), because the TypeScript server answers for all of them at once.
- Callers in axum's `examples/` and `axum-macros/tests/` are not checked, because rust-analyzer doesn't load them.

The language server isn't always right. rust-analyzer skips code for other platforms, so callers in ripgrep's Unix-only tests count as wrong here. The projects' npm dependencies aren't installed, which hides some references from the TypeScript server. All of these count against `impact`.
