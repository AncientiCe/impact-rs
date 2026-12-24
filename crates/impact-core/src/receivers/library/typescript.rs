//! TypeScript's own library, with what browsers and servers add to it.

use super::{Library, Type};

pub(super) struct TypeScript;

/// What every file has without importing it, as its type.
const GLOBAL: &str = "globalThis";

/// The classes and objects among that whose members never give anything of the project.
const CLOSED: &[&str] = &[
    "AbortController",
    "AbortSignal",
    "ArrayBuffer",
    "Blob",
    "Boolean",
    "Buffer",
    "Console",
    "Crypto",
    "CryptoKey",
    "DOMException",
    "DataView",
    "Date",
    "Error",
    "File",
    "FormData",
    "Headers",
    "Intl",
    "Math",
    "Number",
    "RangeError",
    "ReadableStream",
    "ReadableStreamDefaultReader",
    "ReferenceError",
    "RegExp",
    "Request",
    "Response",
    "SharedArrayBuffer",
    "SubtleCrypto",
    "Symbol",
    "SyntaxError",
    "TextDecoder",
    "TextEncoder",
    "Timeout",
    "TransformStream",
    "TypeError",
    "URL",
    "URLSearchParams",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "WritableStream",
    "WritableStreamDefaultWriter",
    "bigint",
    "boolean",
    "console",
    "crypto",
    "number",
    "performance",
    "process",
    "symbol",
    "undefined",
];

fn of(name: &str) -> Type {
    Type::outside(name, Vec::new())
}

fn array(element: Type) -> Type {
    Type::outside("Array", vec![element])
}

fn promise(target: Type) -> Type {
    Type::outside("Promise", vec![target])
}

fn iterator(element: Type) -> Type {
    Type::outside("Iterator", vec![element])
}

/// `[key, value]`
fn entry(key: Type, value: Type) -> Type {
    Type::Tuple(vec![("0".to_string(), key), ("1".to_string(), value)])
}

/// Something that has no members the project could have.
fn nothing() -> Type {
    of("")
}

fn is_array(path: &str) -> bool {
    matches!(
        path,
        "Array" | "ReadonlyArray" | "ArrayLike" | "RegExpMatchArray" | "RegExpExecArray"
    )
}

fn is_map(path: &str) -> bool {
    matches!(path, "Map" | "ReadonlyMap" | "WeakMap")
}

fn is_set(path: &str) -> bool {
    matches!(path, "Set" | "ReadonlySet" | "WeakSet")
}

fn is_iterator(path: &str) -> bool {
    matches!(
        path,
        "Iterator"
            | "Iterable"
            | "IterableIterator"
            | "Generator"
            | "AsyncIterator"
            | "AsyncIterable"
            | "AsyncIterableIterator"
            | "AsyncGenerator"
    )
}

/// What a file has under `name` without importing it.
fn global(name: &str, is_called: bool) -> Type {
    let is_class = CLOSED.contains(&name)
        || is_array(name)
        || is_map(name)
        || is_set(name)
        || matches!(name, "Promise" | "Object" | "JSON" | "String");
    match name {
        "fetch" if is_called => promise(of("Response")),
        "String" | "encodeURIComponent" | "decodeURIComponent" | "encodeURI" | "decodeURI"
        | "btoa" | "atob" | "escape" | "unescape"
            if is_called =>
        {
            of("string")
        }
        "Number" | "parseInt" | "parseFloat" | "BigInt" if is_called => of("number"),
        "Boolean" | "isNaN" | "isFinite" if is_called => of("boolean"),
        "setTimeout" | "setInterval" | "setImmediate" if is_called => of("Timeout"),
        "clearTimeout" | "clearInterval" | "queueMicrotask" if is_called => of("undefined"),
        "Object" if is_called => Type::Unknown,
        _ if is_class && is_called => of(name),
        _ if is_class => Type::Itself(Box::new(of(name))),
        _ => Type::Unknown,
    }
}

/// What a class or object of the library itself has: `Object.keys`.
fn of_itself(path: &str, name: &str) -> Type {
    match (path, name) {
        ("Object", "keys" | "getOwnPropertyNames") => array(of("string")),
        ("Object", "values") => array(Type::Unknown),
        ("Object", "entries") => array(entry(of("string"), Type::Unknown)),
        ("Object", "is" | "hasOwn" | "isFrozen") | ("Array", "isArray") => of("boolean"),
        ("Object", _) => Type::Unknown,
        ("JSON", "stringify") => of("string"),
        ("Array", "from" | "of") => array(Type::Unknown),
        ("Promise", _) => promise(Type::Unknown),
        ("String", _) => of("string"),
        ("process", "env") => Type::outside("Record", vec![of("string"), of("string")]),
        ("crypto", "randomUUID") => of("string"),
        ("crypto", "subtle") => of("SubtleCrypto"),
        ("Response", _) => of("Response"),
        ("Buffer", "from" | "alloc" | "concat") => of("Buffer"),
        ("AbortSignal", _) => of("AbortSignal"),
        _ if CLOSED.contains(&path) => nothing(),
        _ => Type::Unknown,
    }
}

/// The members of arrays.
fn of_array(own: &Type, element: Type, name: &str) -> Type {
    match name {
        "at" | "find" | "findLast" | "pop" | "shift" => element,
        "filter" | "slice" | "reverse" | "sort" | "concat" | "splice" | "toSorted"
        | "toReversed" | "toSpliced" | "with" | "fill" | "copyWithin" => own.clone(),
        "map" | "flatMap" | "flat" => array(Type::Unknown),
        "reduce" | "reduceRight" => Type::Unknown,
        "values" => iterator(element),
        "entries" => iterator(entry(of("number"), element)),
        "groups" => Type::outside("Record", vec![of("string"), of("string")]),
        "join" => of("string"),
        _ => nothing(),
    }
}

/// The members of what a request or response is made of.
fn of_body(own: &Type, name: &str) -> Type {
    match name {
        // It can be anything.
        "json" => promise(Type::Unknown),
        "text" => promise(of("string")),
        "arrayBuffer" => promise(of("ArrayBuffer")),
        "bytes" => promise(of("Uint8Array")),
        "blob" => promise(of("Blob")),
        "formData" => promise(of("FormData")),
        "headers" => of("Headers"),
        "body" => Type::outside("ReadableStream", vec![of("Uint8Array")]),
        "signal" => of("AbortSignal"),
        "clone" => own.clone(),
        "url" | "method" | "statusText" | "type" => of("string"),
        _ => nothing(),
    }
}

/// The members of those that hold text under names.
fn of_fields(own: &str, name: &str) -> Type {
    let value = match own {
        "FormData" => nothing(),
        _ => of("string"),
    };
    match name {
        "get" => value,
        "getAll" | "getSetCookie" => array(value),
        "keys" => iterator(of("string")),
        "values" => iterator(value),
        "entries" => iterator(entry(of("string"), value)),
        "toString" => of("string"),
        _ => nothing(),
    }
}

impl Library for TypeScript {
    fn member(&self, own: &Type, name: &str, is_called: bool) -> Type {
        let path = match own {
            Type::Itself(inner) => match &**inner {
                Type::Named { path, .. } => return of_itself(path, name),
                _ => return Type::Unknown,
            },
            Type::Named { path, .. } => path.as_str(),
            _ => return Type::Unknown,
        };
        match (path, name) {
            (GLOBAL, _) => global(name, is_called),
            ("", _) => nothing(),
            ("string" | "String", "split" | "match") => array(of("string")),
            ("string" | "String", "matchAll") => iterator(array(of("string"))),
            ("string" | "String", _) => of("string"),
            ("number" | "boolean" | "bigint" | "symbol", _) => of("string"),
            ("Record", _) => match (own.argument(1), is_called) {
                (Type::Function(_, gives), true) => *gives,
                (_, true) => Type::Unknown,
                (held, false) => held,
            },
            ("Promise" | "PromiseLike", "catch" | "finally") => own.clone(),
            ("Promise" | "PromiseLike", "then") => promise(Type::Unknown),
            ("Promise" | "PromiseLike", _) => nothing(),
            ("RegExp", "exec") => array(of("string")),
            ("RegExp" | "Date", _) => of("string"),
            ("Response" | "Request" | "Blob" | "File", _) => of_body(own, name),
            ("Headers" | "URLSearchParams" | "FormData", _) => of_fields(path, name),
            ("URL", "searchParams") => of("URLSearchParams"),
            ("URL", _) => of("string"),
            ("AbortController", "signal") => of("AbortSignal"),
            ("Error" | "TypeError" | "SyntaxError" | "RangeError" | "DOMException", "cause") => {
                Type::Unknown
            }
            (
                "Error" | "TypeError" | "SyntaxError" | "RangeError" | "DOMException",
                "message" | "stack" | "name",
            ) => of("string"),
            ("TextDecoder", "decode") | ("Buffer", "toString") => of("string"),
            ("TextEncoder", "encode") => of("Uint8Array"),
            ("SubtleCrypto", _) => promise(Type::Unknown),
            ("ReadableStream", "getReader") => {
                Type::outside("ReadableStreamDefaultReader", vec![own.argument(0)])
            }
            ("ReadableStream", "pipeThrough") => {
                Type::outside("ReadableStream", vec![Type::Unknown])
            }
            ("ReadableStreamDefaultReader", "read") => promise(Type::Tuple(vec![
                ("value".to_string(), own.argument(0)),
                ("done".to_string(), of("boolean")),
            ])),
            ("TransformStream", "readable") => of("ReadableStream"),
            ("TransformStream", "writable") => of("WritableStream"),
            ("WritableStream", "getWriter") => of("WritableStreamDefaultWriter"),
            _ if is_array(path) => of_array(own, self.element(own), name),
            _ if is_map(path) => match name {
                "get" => own.argument(1),
                "set" => own.clone(),
                "keys" => iterator(own.argument(0)),
                "values" => iterator(own.argument(1)),
                "entries" => iterator(self.element(own)),
                _ => nothing(),
            },
            _ if is_set(path) => match name {
                "add" => own.clone(),
                "keys" | "values" => iterator(own.argument(0)),
                "entries" => iterator(entry(own.argument(0), own.argument(0))),
                _ => nothing(),
            },
            _ if is_iterator(path) => {
                let step = Type::Tuple(vec![
                    ("value".to_string(), own.argument(0)),
                    ("done".to_string(), of("boolean")),
                ]);
                match name {
                    "next" | "return" if path.starts_with("Async") => promise(step),
                    "next" | "return" => step,
                    "toArray" => array(own.argument(0)),
                    _ => nothing(),
                }
            }
            _ if CLOSED.contains(&path) => nothing(),
            _ => Type::Unknown,
        }
    }

    fn element(&self, own: &Type) -> Type {
        let Type::Named { path, .. } = own else {
            return Type::Unknown;
        };
        match path.as_str() {
            "string" | "String" | "RegExpMatchArray" | "RegExpExecArray" => of("string"),
            "Uint8Array" | "Uint16Array" | "Uint32Array" | "Buffer" => of("number"),
            "Headers" | "URLSearchParams" => entry(of("string"), of("string")),
            "FormData" => entry(of("string"), nothing()),
            "ReadableStream" => own.argument(0),
            path if is_map(path) => entry(own.argument(0), own.argument(1)),
            path if is_array(path) || is_set(path) || is_iterator(path) => own.argument(0),
            _ => Type::Unknown,
        }
    }

    fn index(&self, own: &Type) -> Type {
        match own {
            Type::Named { path, .. } if path == "Record" => own.argument(1),
            Type::Named { path, .. } if is_map(path) => Type::Unknown,
            _ => self.element(own),
        }
    }

    fn target(&self, own: &Type) -> Type {
        match own {
            Type::Named { path, .. } if matches!(path.as_str(), "Promise" | "PromiseLike") => {
                self.target(&own.argument(0))
            }
            _ => own.clone(),
        }
    }

    fn handed_on(&self, own: &Type, name: &str, parameter: usize, _count: usize) -> Type {
        let Type::Named { path, .. } = own else {
            return Type::Unknown;
        };
        let element = || self.element(own);
        match (path.as_str(), name, parameter) {
            ("Promise" | "PromiseLike", "then", 0) => self.target(own),
            ("string" | "String", "replace" | "replaceAll", _) => of("string"),
            ("Headers" | "URLSearchParams", "forEach", 0 | 1) => of("string"),
            (path, "forEach", 0) if is_map(path) => own.argument(1),
            (path, "forEach", 1) if is_map(path) => own.argument(0),
            (path, "forEach", 0 | 1) if is_set(path) => element(),
            (path, "sort" | "toSorted", _) if is_array(path) => element(),
            (path, "reduce" | "reduceRight", _) if is_array(path) => match parameter {
                1 => element(),
                2 => of("number"),
                _ => Type::Unknown,
            },
            (
                path,
                "map" | "forEach" | "filter" | "some" | "every" | "find" | "findIndex" | "findLast"
                | "findLastIndex" | "flatMap",
                _,
            ) if is_array(path) || is_iterator(path) => match parameter {
                0 => element(),
                1 => of("number"),
                _ => own.clone(),
            },
            _ => Type::Unknown,
        }
    }
}
