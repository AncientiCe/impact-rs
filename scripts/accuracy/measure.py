#!/usr/bin/env python3
"""Compares the callers `impact` finds with the references a language server finds.

See README.md in this directory for what it needs, what it counts and what it leaves out.
"""

import argparse
import ast
import collections
import json
import os
import pathlib
import queue
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
TIERS = ("Exact", "Probable", "Heuristic")
SERVERS = {
    "pyright": ["pyright-langserver", "--stdio"],
    "typescript": ["typescript-language-server", "--stdio"],
    "rust-analyzer": ["rust-analyzer"],
    "gopls": ["gopls"],
    "kotlin-lsp": ["kotlin-lsp", "--stdio"],
}
LANGUAGES = {
    ".py": "python",
    ".rs": "rust",
    ".go": "go",
    ".kt": "kotlin",
    ".ts": "typescript",
    ".tsx": "typescriptreact",
    ".js": "javascript",
    ".mjs": "javascript",
    ".jsx": "javascriptreact",
}
# Functions are sampled from shipped code. Their callers may be anywhere, tests included.
NOT_SHIPPED = re.compile(r"test|spec|bench|example|fixture|__")

Symbol = collections.namedtuple("Symbol", "id path file line end_line kind")


def name_of(path):
    """A function's own name: `from` in `body::Body::from[From<String>]`."""
    return re.sub(r"(?<=.)\[.*\]$", "", path.split("::")[-1])


def path_of(uri):
    """The path a `file://` address names. Servers write a drive as `/c%3A/` or `/C:/`."""
    path = urllib.parse.unquote(urllib.parse.urlparse(uri).path)
    if os.name == "nt":
        path = path.lstrip("/")
    return pathlib.Path(path).resolve()


class LanguageServer:
    """A language server spoken to over stdio, one request at a time."""

    def __init__(self, name, root, work):
        command = shutil.which(SERVERS[name][0])
        if command is None:
            sys.exit(f"{SERVERS[name][0]} is not on PATH. See README.md.")
        self.root = root
        self.next_id = 0
        self.opened = set()
        self.process = subprocess.Popen(
            [command, *SERVERS[name][1:]],
            cwd=root,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
        # Read on a thread of its own. Otherwise the server can block on writing to us while
        # we block on writing to it.
        self.messages = queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()
        self.is_rust = name == "rust-analyzer"
        options = {}
        if self.is_rust:
            options = {
                "checkOnSave": False,
                "cargo": {"features": "all", "targetDir": str(work / "rust-analyzer")},
            }
        self.quiescent = False
        self.imported = False
        self.busy = set()
        self.request(
            "initialize",
            {
                "processId": os.getpid(),
                "rootUri": root.as_uri(),
                "workspaceFolders": [{"uri": root.as_uri(), "name": root.name}],
                "capabilities": {
                    "workspace": {"configuration": True, "workspaceFolders": True},
                    "window": {"workDoneProgress": name == "kotlin-lsp"},
                    "experimental": {"serverStatusNotification": True},
                },
                "initializationOptions": options,
            },
        )
        self.send({"method": "initialized", "params": {}})
        while self.is_rust and not self.quiescent:
            self.handle(self.receive())
        while name == "kotlin-lsp" and (self.busy or not self.imported):
            self.handle(self.receive())

    def send(self, message):
        body = json.dumps({"jsonrpc": "2.0", **message}).encode()
        self.process.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.process.stdin.flush()

    def read(self):
        output = self.process.stdout
        while True:
            length = None
            while line := output.readline().strip():
                name, _, value = line.partition(b":")
                if name.lower() == b"content-length":
                    length = int(value)
            if length is None:
                self.messages.put(None)
                return
            self.messages.put(json.loads(output.read(length)))

    def receive(self):
        message = self.messages.get()
        if message is None:
            sys.exit("The language server stopped, or ran out of time (see --timeout).")
        return message

    def handle(self, message):
        """Answers what the server asks of its editor, and notes when it has loaded."""
        if message.get("method") == "experimental/serverStatus":
            self.quiescent = message["params"]["quiescent"]
        if message.get("method") == "$/progress":
            token, value = message["params"]["token"], message["params"]["value"]
            if value["kind"] == "begin":
                self.busy.add(token)
            elif value["kind"] == "end":
                self.busy.discard(token)
        if message.get("method") == "intellij/workspaceImportState":
            state = message["params"]
            if any(folder["status"] == "FAILED" for folder in state["folders"]):
                sys.exit("The language server could not import the project's build.")
            self.imported = state["phase"] == "FINISHED"
        if "method" in message and "id" in message:
            result = None
            if message["method"] == "workspace/configuration":
                result = [None] * len(message["params"]["items"])
            self.send({"id": message["id"], "result": result})

    def request(self, method, params):
        self.next_id += 1
        self.send({"id": self.next_id, "method": method, "params": params})
        while True:
            message = self.receive()
            if "method" not in message and message.get("id") == self.next_id:
                if "error" in message:
                    raise RuntimeError(f"{method}: {message['error']}")
                return message["result"]
            self.handle(message)

    def open(self, file):
        if file in self.opened:
            return
        self.opened.add(file)
        path = self.root / file
        document = {
            "uri": path.as_uri(),
            "languageId": LANGUAGES[path.suffix],
            "version": 1,
            "text": path.read_text(encoding="utf-8", errors="replace"),
        }
        self.send({"method": "textDocument/didOpen", "params": {"textDocument": document}})

    def ask(self, method, file, line, column, **more):
        self.open(file)
        document = {"uri": (self.root / file).as_uri()}
        position = {"line": line, "character": column}
        return self.request(method, {"textDocument": document, "position": position, **more})

    def is_interchangeable(self, file, line, column):
        """Whether a method implements an interface's, or is one that others implement."""
        return bool(self.ask("textDocument/implementation", file, line, column))

    def references(self, file, line, column):
        """Every (file, 1-based line) in the project that refers to what is at a position."""
        found = self.ask(
            "textDocument/references", file, line, column, context={"includeDeclaration": False}
        )
        references = []
        for reference in found or []:
            path = path_of(reference["uri"])
            if path.is_relative_to(self.root):
                line = reference["range"]["start"]["line"] + 1
                references.append((path.relative_to(self.root).as_posix(), line))
        return references

    def close(self):
        # On Windows npm's commands are wrappers, which die without their server.
        if os.name == "nt":
            command = ["taskkill", "/F", "/T", "/PID", str(self.process.pid)]
            subprocess.run(command, capture_output=True, check=False)
        else:
            self.process.kill()


class Project:
    """A checked-out project and what `impact` indexed in it."""

    def __init__(self, root, database):
        self.root = root
        self.sources = {}
        self.decorated = {}
        self.by_file = collections.defaultdict(list)
        self.symbols = {}
        connection = sqlite3.connect(database)
        rows = connection.execute(
            "SELECT id, qualified_path, file, line, end_line, kind, is_test FROM nodes"
        )
        self.functions = []
        for *fields, is_test in rows:
            symbol = Symbol(*fields)
            if not symbol.file:
                continue
            symbol = self.with_decorators(symbol)
            self.symbols[symbol.id] = symbol
            self.by_file[symbol.file].append(symbol)
            if symbol.kind == '"Function"' and not is_test:
                self.functions.append(symbol)
        self.callers = collections.defaultdict(dict)
        # Import edges say a file loads another, not that anything in it is used. A method
        # implementing an interface's doesn't call it either.
        for source, target, confidence in connection.execute(
            "SELECT from_id, to_id, confidence FROM edges WHERE kind NOT IN ('\"Imports\"', '\"Implements\"')"
        ):
            if source != target and source in self.symbols:
                # Two calls can tie the same caller with different certainty.
                tiers = (confidence.strip('"'), self.callers[target].get(source, TIERS[-1]))
                self.callers[target][source] = min(tiers, key=TIERS.index)
        connection.close()

    def lines(self, file):
        if file not in self.sources:
            text = (self.root / file).read_text(encoding="utf-8", errors="replace")
            self.sources[file] = text.split("\n")
        return self.sources[file]

    def with_decorators(self, symbol):
        """Python's decorators belong to the function or class under them."""
        if not symbol.file.endswith(".py"):
            return symbol
        if symbol.file not in self.decorated:
            tree = ast.parse("\n".join(self.lines(symbol.file)))
            self.decorated[symbol.file] = {
                node.lineno: min(decorator.lineno for decorator in node.decorator_list)
                for node in ast.walk(tree)
                if getattr(node, "decorator_list", None)
            }
        return symbol._replace(line=self.decorated[symbol.file].get(symbol.line, symbol.line))

    def declaration(self, symbol):
        """The 0-based line and UTF-16 column of a function's own name."""
        name = name_of(symbol.path)
        lines = self.lines(symbol.file)
        first = symbol.line - 1
        if symbol.file.endswith(".py"):
            own = re.compile(rf"\s*(async\s+)?def\s+{re.escape(name)}\b")
            while first < len(lines) and not own.match(lines[first]):
                first += 1
        for number in range(first, min(first + 15, symbol.end_line, len(lines))):
            line = lines[number]
            if line.lstrip().startswith(("//", "#", "@", "*", "/*")):
                continue
            # Kotlin may name a type or a parameter in front: `fun Config.config(`.
            call = r"\s*\(" if symbol.file.endswith(".kt") else ""
            if match := re.search(rf"(?<![\w$]){re.escape(name)}(?![\w$]){call}", line):
                return number, len(line[: match.start()].encode("utf-16-le")) // 2
        return None

    def is_in_macro(self, symbol):
        """Whether a function is written in a `macro_rules!`.

        rust-analyzer finds where a call to one goes, but lists no references to it.
        """
        if not symbol.file.endswith(".rs"):
            return False
        lines = self.lines(symbol.file)
        for number in range(symbol.line - 1, -1, -1):
            if match := re.match(r"(\s*)macro_rules!", lines[number]):
                closing = match[1] + "}"
                return not any(line.rstrip() == closing for line in lines[number : symbol.line - 1])
        return False

    def is_import(self, file, line):
        """Whether a line is part of an import, or of a re-export, however many lines long."""
        if file.endswith(".go"):
            return False  # Go imports packages, never what is in them.
        lines = self.lines(file)
        if file.endswith((".kt", ".kts")):
            return lines[line - 1].lstrip().startswith("import ")
        for number in range(line - 1, max(-1, line - 60), -1):
            text = lines[number].strip()
            if re.match(
                r"(pub(\(\w+\))? )?use |import\b|from \S+ import|export (type )?[{*]|__all__", text
            ):
                return True
            if number == line - 1:
                if not re.match(r"^[\w\s,{}:*]+[,}]?;?( from .*)?$", text):
                    return False
            elif re.search(r"[;)]\s*$|^\}|^$", text):
                return False
        return False

    def is_override(self, function, position):
        """Whether a Kotlin function, whose name is at `position`, overrides another."""
        line, column = position
        written = self.lines(function.file)[function.line - 1 : line + 1]
        written[-1] = written[-1][:column]
        return bool(re.search(r"\boverride\b[\w\s]*\bfun\b", "\n".join(written)))

    def is_declaration(self, name, file, line):
        """Whether a line declares a function of this name, such as an override.

        Language servers list those as references. Nothing there uses the function.
        """
        if file.endswith(".go"):
            return any(
                symbol.line == line and name_of(symbol.path) == name
                for symbol in self.by_file.get(file, [])
            )
        text = self.lines(file)[line - 1]
        name = re.escape(name)
        if file.endswith((".kt", ".kts")):
            # `test("x") {` is a call there.
            own = re.search(rf"\bfun\s+(<.*?>\s*)?([\w<>?, ]+\.)*{name}\s*\(", text)
            # `fun close(cart: Cart) = close(cart.id)` also calls another one.
            return bool(own) and not re.search(rf"(?<!\w){name}\s*\(", text[own.end() :])
        modifiers = (
            r"(?:(?:public|private|protected|abstract|override|static|async|readonly|get|set"
            r"|export|declare|function|default|def|fn|pub)\s+)+"
        )
        if re.match(rf"\s*{modifiers}\*?\s*{name}\??\s*[(<:=]", text):
            return True
        if not re.match(rf"\s*{name}\??\s*[(<]", text) or "=>" in text:
            return False
        opens_body = re.search(r"\{\s*$", text) and not re.search(r"\(\{\s*$", text)
        is_signature = re.search(r"\)\s*:\s*[^()]+;$", text)
        return bool(opens_body or is_signature)

    def around(self, file, line):
        """The symbols a line stands in, innermost first, or else the file itself."""
        module = []
        found = []
        for symbol in self.by_file.get(file, []):
            if symbol.kind == '"Module"':
                module.append(symbol)
            elif symbol.line <= line <= max(symbol.line, symbol.end_line):
                found.append(symbol)
        return sorted(found, key=lambda s: s.end_line - s.line) or module


class Score:
    def __init__(self):
        self.functions = 0
        self.families = 0
        self.unanswered = 0
        self.in_java = set()
        self.callers = 0
        self.found = 0
        self.right = collections.Counter()
        self.listed = collections.Counter()
        self.misses = []
        self.wrong = []

    def add(self, project, function, references, not_loaded):
        name = name_of(function.path)
        listed = project.callers[function.id]
        uses = []
        for file, line in references:
            if file.endswith(".java"):
                self.in_java.add((function.id, file, line))  # `impact` doesn't read Java.
                continue
            # `*` continues a block comment, but starts an assignment in Go: `*list = more()`.
            marks = "//" if file.endswith(".go") else ("//", "*", "/*")
            comment = project.lines(file)[line - 1].lstrip().startswith(marks)
            if (
                not comment
                and not project.is_import(file, line)
                and not project.is_declaration(name, file, line)
            ):
                uses.append((file, line))

        real = {}
        for file, line in uses:
            around = project.around(file, line)
            if any(symbol.id == function.id for symbol in around):
                continue  # It calls itself.
            caller = around[0].id if around else file
            hit = any(symbol.id in listed for symbol in around)
            real[caller] = real.get(caller, False) or hit
            if not hit:
                self.misses.append(f"{function.path} <- {file}:{line}")
        self.functions += 1
        self.callers += len(real)
        self.found += sum(real.values())

        for caller, tier in listed.items():
            symbol = project.symbols[caller]
            if symbol.file.startswith(tuple(not_loaded)):
                continue
            is_real = any(
                file == symbol.file
                and (symbol.kind == '"Module"' or symbol.line <= line <= symbol.end_line)
                for file, line in uses
            )
            self.listed[tier] += 1
            self.right[tier] += is_real
            if not is_real and tier == "Exact":
                self.wrong.append(f"{function.path} <= {symbol.path} ({symbol.file}:{symbol.line})")


def percent(part, whole):
    return f"{100 * part / whole:.0f}% ({part}/{whole})" if whole else "none"


def checkout(root, url, commit):
    if not (root / ".git").exists():
        root.mkdir(parents=True, exist_ok=True)
        subprocess.run(["git", "init", "--quiet"], cwd=root, check=True)
    head = subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=root, capture_output=True, text=True, check=False
    )
    if head.stdout.strip() == commit:
        return
    for command in (["fetch", "--quiet", "--depth", "1", url, commit], ["checkout", "--quiet", commit]):
        subprocess.run(["git", *command], cwd=root, check=True)


def measure(name, settings, args):
    root = args.work / "projects" / name
    index = args.work / "index" / name
    checkout(root, settings["url"], settings["commit"])
    shutil.rmtree(index, ignore_errors=True)
    subprocess.run(
        [args.impact, "index", str(root), "--cache-dir", str(index)],
        check=True,
        stdout=subprocess.DEVNULL,
        env={**os.environ, "IMPACT_NO_ANALYTICS": "1", "IMPACT_NO_UPDATE_CHECK": "1"},
    )
    project = Project(root, index / "cache.sqlite")

    candidates = sorted(project.functions, key=lambda s: (s.file, s.line, s.path))
    random.Random(args.seed).shuffle(candidates)
    server = LanguageServer(settings["server"], root, args.work)
    limit = threading.Timer(args.timeout, server.close)
    limit.start()
    score = Score()
    try:
        if settings["server"] == "typescript":
            # It only looks for references in the packages of files it has open.
            for file in sorted(project.by_file):
                server.open(file)
        for function in candidates:
            if score.functions == args.sample:
                break
            short = name_of(function.path)
            # Pyright lists no reference to `__init__` where a class is constructed.
            if (
                NOT_SHIPPED.search(function.file)
                or short == "__init__"
                or not re.fullmatch(r"[A-Za-z_]\w*", short)
                or project.is_in_macro(function)
                or (settings["server"] == "gopls" and not function.file.endswith(".go"))
                or (settings["server"] == "kotlin-lsp" and not function.file.endswith(".kt"))
            ):
                continue
            position = project.declaration(function)
            if position is None:
                continue
            if settings["server"] == "kotlin-lsp" and (
                project.is_override(function, position)
                or server.is_interchangeable(function.file, *position)
            ):
                # It counts calls of an override as calls of the overridden method.
                score.families += 1
                continue
            try:
                declaration = project.lines(function.file)[function.line - 1]
                is_method = not re.match(r"func\s+\w", declaration)
                if settings["server"] == "gopls" and is_method:
                    if server.is_interchangeable(function.file, *position):
                        score.families += 1
                        continue
                references = server.references(function.file, *position)
            except RuntimeError as error:
                if settings["server"] != "gopls" or "no package metadata" not in str(error):
                    raise
                score.unanswered += 1  # Only built with a tag that isn't set.
                continue
            if settings["server"] == "typescript" and any(
                project.is_declaration(short, file, line)
                and not (file == function.file and function.line <= line <= function.end_line)
                for file, line in references
            ):
                # It answers for every method overriding the same one at once.
                score.families += 1
                continue
            score.add(project, function, references, settings.get("not_loaded", []))
    finally:
        limit.cancel()
        server.close()

    cells = [name, str(score.functions), percent(score.found, score.callers)]
    cells += [percent(score.right[tier], score.listed[tier]) for tier in TIERS]
    print("| " + " | ".join(cells) + " |", flush=True)
    if score.families:
        print(f"{name}: skipped {score.families} overriding or implementing methods", file=sys.stderr)
    if score.in_java:
        print(f"{name}: skipped {len(score.in_java)} references in Java files", file=sys.stderr)
    if score.unanswered:
        print(f"{name}: skipped {score.unanswered} functions not in the build", file=sys.stderr)
    for title, found in (("missed", score.misses), ("wrong exact", score.wrong)):
        for line in random.Random(0).sample(found, min(args.show, len(found))):
            print(f"  {title}: {line}", file=sys.stderr)


def main():
    projects = json.loads((HERE / "projects.json").read_text(encoding="utf-8"))
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("projects", nargs="*", metavar="project", help=", ".join(projects))
    parser.add_argument("--work", type=pathlib.Path, required=True, help="where to clone and index")
    parser.add_argument("--impact", default="impact", help="the impact binary to measure")
    parser.add_argument("--sample", type=int, default=200, help="functions per project")
    parser.add_argument("--seed", type=int, default=2026, help="picks which functions")
    parser.add_argument("--show", type=int, default=0, help="print this many errors of each kind")
    parser.add_argument("--timeout", type=int, default=900, help="seconds per language server")
    args = parser.parse_args()
    args.work = args.work.resolve()
    if unknown := set(args.projects) - set(projects):
        parser.error(f"unknown project: {', '.join(sorted(unknown))}")

    print("| Project | Functions | Callers found | `exact` right | `probable` right | `heuristic` right |")
    print("|---|---|---|---|---|---|", flush=True)
    for name in args.projects or projects:
        measure(name, projects[name], args)


if __name__ == "__main__":
    main()
