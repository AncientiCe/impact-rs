//! Python's own library. An iterator, and what a generator function gives, stands for the
//! sequence of what it goes through: a `@contextmanager` function's is then what `with` gets.

use super::{Library, Type};

pub(super) struct Python;

impl Library for Python {
    fn member(&self, of: &Type, name: &str, is_called: bool) -> Type {
        let Some((path, kind)) = outside(of) else {
            return match (of, name) {
                // Most that `with` takes hand on themselves.
                (
                    Type::Named {
                        is_declared: false, ..
                    },
                    "__enter__" | "__aenter__",
                ) => of.clone(),
                _ => Type::Unknown,
            };
        };
        match (kind, name) {
            (Kind::Plain, "__enter__" | "__aenter__") => of.clone(),
            (Kind::Plain, "split" | "rsplit" | "splitlines" | "partition" | "readlines")
                if is_called =>
            {
                list(plain())
            }
            (Kind::Plain, _) => plain(),
            (Kind::Map, "get" | "pop" | "setdefault") if is_called => of.argument(1),
            (Kind::Map, "keys") if is_called => list(of.argument(0)),
            (Kind::Map, "values") if is_called => list(of.argument(1)),
            (Kind::Map, "items") if is_called => list(pair(of)),
            (Kind::Map, "popitem") if is_called => pair(of),
            (Kind::Sequence, "pop" | "popleft" | "__next__" | "__anext__" | "send" | "asend")
                if is_called =>
            {
                of.argument(0)
            }
            (Kind::Sequence, "__enter__" | "__aenter__") if is_called => of.argument(0),
            (
                Kind::Map | Kind::Sequence,
                "copy" | "union" | "intersection" | "difference" | "symmetric_difference",
            ) if is_called => of.clone(),
            (Kind::Map | Kind::Sequence, "index" | "count" | "append" | "extend" | "update")
                if is_called =>
            {
                plain()
            }
            (Kind::Holder, "get" | "get_nowait" | "result" | "exception" | "__enter__") => {
                match (path, name) {
                    ("Future" | "Task", "exception") => plain(),
                    _ => of.argument(0),
                }
            }
            _ => Type::Unknown,
        }
    }

    fn element(&self, of: &Type) -> Type {
        match outside(of) {
            Some((_, Kind::Map | Kind::Sequence)) => of.argument(0),
            Some((_, Kind::Plain)) => plain(),
            _ => Type::Unknown,
        }
    }

    fn index(&self, of: &Type) -> Type {
        match outside(of) {
            Some((_, Kind::Map)) => of.argument(1),
            _ => self.element(of),
        }
    }

    fn target(&self, of: &Type) -> Type {
        match outside(of) {
            Some((_, Kind::Sequence)) => of.argument(0),
            _ => of.clone(),
        }
    }

    /// The adapter writes what `sorted`, `map` and the like hand a `lambda` by itself.
    fn handed_on(&self, _of: &Type, _name: &str, _parameter: usize, _count: usize) -> Type {
        Type::Unknown
    }
}

#[derive(Clone, Copy)]
enum Kind {
    /// Nothing from the project ever comes out of it.
    Plain,
    Map,
    Sequence,
    /// Holds one thing of its first type.
    Holder,
}

fn outside(of: &Type) -> Option<(&str, Kind)> {
    let Type::Named {
        path,
        is_declared: false,
        ..
    } = of
    else {
        return None;
    };
    let kind = match path.as_str() {
        "" | "str" | "bytes" | "bytearray" | "memoryview" | "int" | "float" | "complex"
        | "bool" | "None" | "slice" | "range" | "Path" | "PurePath" | "datetime" | "date"
        | "time" | "timedelta" | "timezone" | "Decimal" | "UUID" | "IO" | "TextIO" | "BinaryIO"
        | "StringIO" | "BytesIO" | "Pattern" | "Match" | "Logger" | "Lock" | "RLock" | "Event"
        | "Semaphore" | "Thread" | "SSLContext" => Kind::Plain,
        "dict"
        | "defaultdict"
        | "OrderedDict"
        | "Mapping"
        | "MutableMapping"
        | "WeakKeyDictionary"
        | "WeakValueDictionary" => Kind::Map,
        // What a literal is, whatever its brackets.
        "Array" | "list" | "set" | "frozenset" | "tuple" | "deque" | "Sequence"
        | "MutableSequence" | "MutableSet" | "Collection" | "Container" | "Iterable"
        | "Iterator" | "Generator" | "Reversible" | "KeysView" | "ValuesView" | "AsyncIterable"
        | "AsyncIterator" | "AsyncGenerator" => Kind::Sequence,
        "ContextManager"
        | "AbstractContextManager"
        | "AsyncContextManager"
        | "AbstractAsyncContextManager" => Kind::Sequence,
        "ContextVar" | "Queue" | "LifoQueue" | "PriorityQueue" | "SimpleQueue" | "Future"
        | "Task" => Kind::Holder,
        _ => return None,
    };
    Some((path, kind))
}

fn plain() -> Type {
    Type::outside("", Vec::new())
}

fn list(of: Type) -> Type {
    Type::outside("list", vec![of])
}

fn pair(of: &Type) -> Type {
    let parts = [of.argument(0), of.argument(1)];
    Type::Tuple(parts.map(|part| (String::new(), part)).to_vec())
}
