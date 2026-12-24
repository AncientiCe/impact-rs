//! Rust's own library. Types of other crates have no declarations here either, so what is said
//! about them is only what holds for every type.

use super::{Library, Type};

pub(super) struct Rust;

/// The type of what has nothing of the project in it, whatever is done with it.
const PLAIN: &str = "";

fn plain() -> Type {
    Type::outside(PLAIN, Vec::new())
}

fn made(name: &str, of: impl IntoIterator<Item = Type>) -> Type {
    Type::outside(name, of.into_iter().collect())
}

/// What a type stands for in what is said about it here.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It has everything that what it holds has.
    Pointer,
    /// A cell that hands out such pointers.
    Cell,
    Option,
    Result,
    /// What locking gives: a pointer that may be wrapped, depending on whose lock it is.
    Locked,
    List,
    Map,
    /// An entry of a map, made with the map's key and value.
    Entry,
    Iterator,
    Future,
    Task,
    Poll,
    Tuple,
    /// A type without type arguments that the language itself or its library has.
    Plain,
    Other,
}

fn kind(of: &Type) -> Kind {
    let Type::Named {
        path,
        is_declared: false,
        ..
    } = of
    else {
        return Kind::Other;
    };
    match path.as_str() {
        "Box" | "Rc" | "Arc" | "Cow" | "Pin" | "Ref" | "RefMut" | "MutexGuard"
        | "RwLockReadGuard" | "RwLockWriteGuard" | "OwnedMutexGuard" | "LazyLock" | "LazyCell"
        | "Lazy" | "ManuallyDrop" | "AssertUnwindSafe" | "Deref" | "DerefMut" | "AsRef"
        | "AsMut" | "Borrow" => Kind::Pointer,
        "RefCell" | "Mutex" | "RwLock" | "Cell" | "OnceCell" | "OnceLock" => Kind::Cell,
        "Option" => Kind::Option,
        "Result" => Kind::Result,
        "Locked" => Kind::Locked,
        "Array" | "Vec" | "VecDeque" | "HashSet" | "BTreeSet" | "BinaryHeap" | "LinkedList"
        | "IndexSet" | "SmallVec" => Kind::List,
        "HashMap" | "BTreeMap" | "IndexMap" => Kind::Map,
        "Entry" => Kind::Entry,
        "Iterator"
        | "IntoIterator"
        | "DoubleEndedIterator"
        | "ExactSizeIterator"
        | "Peekable"
        | "Stream"
        | "Range" => Kind::Iterator,
        "Future" | "IntoFuture" | "BoxFuture" | "LocalBoxFuture" => Kind::Future,
        "JoinHandle" | "ScopedJoinHandle" => Kind::Task,
        "Poll" => Kind::Poll,
        "tuple" => Kind::Tuple,
        PLAIN | "()" | "str" | "String" | "char" | "bool" | "OsStr" | "OsString" | "Path"
        | "PathBuf" | "CStr" | "CString" | "Duration" | "Instant" | "SystemTime" | "u8" | "u16"
        | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize"
        | "f32" | "f64" => Kind::Plain,
        _ => Kind::Other,
    }
}

/// How many type arguments it has.
fn count(of: &Type) -> usize {
    match of {
        Type::Named { arguments, .. } => arguments.len(),
        _ => 0,
    }
}

/// How much of the project can be in something before it isn't followed any further.
const MAX_HELD: usize = 6;

/// Something from outside the project made with all of `of`: it has no name here, only what
/// of the project is in it. `None` if that isn't known.
fn holding<'t>(of: impl IntoIterator<Item = &'t Type>) -> Option<Type> {
    let mut held = Vec::new();
    for of in of {
        hold(of, &mut held)?;
    }
    (held.len() <= MAX_HELD).then(|| made(PLAIN, held))
}

fn hold(of: &Type, held: &mut Vec<Type>) -> Option<()> {
    match of {
        Type::Unknown | Type::Parameter(_) => None,
        Type::Named {
            is_declared: true, ..
        } => {
            if !held.contains(of) {
                held.push(of.clone());
            }
            Some(())
        }
        Type::Named {
            path, arguments, ..
        } => {
            let is_made_later = arguments.is_empty()
                && !matches!(kind(of), Kind::Plain | Kind::Tuple | Kind::Other);
            // Made without saying of what, as `Vec::new()`, or declared inside a function.
            if is_made_later || path.ends_with(" here") {
                return None;
            }
            if path == PLAIN {
                held.extend(
                    arguments
                        .iter()
                        .filter(|of| kind(of) == Kind::Other)
                        .cloned(),
                );
                return Some(());
            }
            arguments.iter().try_for_each(|of| hold(of, held))
        }
        Type::OneOf(all) | Type::All(all) => all.iter().try_for_each(|of| hold(of, held)),
        Type::Tuple(parts) => parts.iter().try_for_each(|(_, of)| hold(of, held)),
        Type::Itself(of) | Type::Pointer(of) | Type::Function(_, of) => hold(of, held),
    }
}

/// Whether nothing of the project is in it.
fn is_plain(of: &Type) -> bool {
    let is_outside = |of: &Type| {
        matches!(
            of,
            Type::Named {
                is_declared: false,
                ..
            }
        )
    };
    match holding([of]) {
        Some(Type::Named { arguments, .. }) => arguments.iter().all(is_outside),
        _ => false,
    }
}

/// Whether a function gives something whose type the code around it decides.
fn is_open(name: &str) -> bool {
    matches!(
        name,
        "into"
            | "try_into"
            | "collect"
            | "sum"
            | "product"
            | "downcast"
            | "downcast_ref"
            | "downcast_mut"
            | "deserialize"
            | "json"
            | "extract"
            | "channel"
            | "unbounded_channel"
            | "bounded"
            | "unbounded"
    )
}

/// Whether what a function gives is what the one it is given gives.
fn is_led(name: &str) -> bool {
    matches!(
        name,
        "map"
            | "map_or"
            | "map_or_else"
            | "map_while"
            | "and_then"
            | "then"
            | "then_some"
            | "fold"
            | "try_fold"
            | "scan"
            | "filter_map"
            | "find_map"
            | "flat_map"
    )
}

/// Whether it is only something a type of the project can do.
fn is_trait(of: &Type) -> bool {
    matches!(of, Type::Named { path, .. } if matches!(
        path.as_str(),
        "Clone" | "Copy" | "Debug" | "Default" | "Display" | "Eq" | "Hash" | "Ord" | "PartialEq"
            | "PartialOrd" | "Send" | "Sized" | "Sync" | "Unpin"
    ))
}

impl Rust {
    /// What is in something from outside the project, or comes out of it.
    fn inside(of: &Type) -> Type {
        match of {
            Type::Named {
                is_declared: false, ..
            } => holding([of]).unwrap_or(Type::Unknown),
            _ => Type::Unknown,
        }
    }

    /// What the function or the variant `name` of the type `of` itself gives.
    fn associated(of: &Type, name: &str, gives: &Type) -> Type {
        let Type::Named {
            path,
            is_declared: false,
            arguments,
        } = of
        else {
            return Type::Unknown;
        };
        let is_variant = name.starts_with(char::is_uppercase);
        let is_made = matches!(name, "new" | "default" | "with_capacity" | "from" | "pin");
        match kind(of) {
            Kind::Pointer if name == "clone" => gives.clone(),
            Kind::Pointer | Kind::Cell | Kind::Poll if is_made || is_variant => {
                let made_of = made(path, [gives.clone()]);
                match name {
                    "pin" => made("Pin", [made_of]),
                    "default" => of.clone(),
                    _ => made_of,
                }
            }
            Kind::Other if (is_made || is_variant) && arguments.is_empty() => {
                match holding([gives]) {
                    Some(Type::Named { arguments, .. }) => made(path, arguments),
                    _ => of.clone(),
                }
            }
            _ if is_made || is_variant => of.clone(),
            _ if is_open(name) => Type::Unknown,
            // `TcpListener::bind(..)` likely leads to a `TcpListener`.
            Kind::Other => match holding([of, gives]) {
                Some(Type::Named { mut arguments, .. }) => {
                    arguments.push(of.clone());
                    made(PLAIN, arguments)
                }
                _ => Type::Unknown,
            },
            _ => holding([of, gives]).unwrap_or(Type::Unknown),
        }
    }

    fn of_option(name: &str, held: Type) -> Type {
        match name {
            "?" | "unwrap" | "expect" | "unwrap_or" | "unwrap_or_else" | "unwrap_or_default"
            | "insert" | "get_or_insert" | "get_or_insert_with" | "unwrap_unchecked" | "Some.0" => {
                held
            }
            "as_ref" | "as_mut" | "cloned" | "copied" | "filter" | "or" | "or_else" | "take"
            | "replace" | "inspect" | "xor" | "take_if" => made("Option", [held]),
            "as_deref" | "as_deref_mut" => {
                let target = Self.target(&held);
                made("Option", [target])
            }
            "ok_or" | "ok_or_else" => made("Result", [held, Type::Unknown]),
            "iter" | "iter_mut" | "into_iter" => made("Iterator", [held]),
            "flatten" => held,
            "transpose" => match kind(&held) {
                Kind::Result => made(
                    "Result",
                    [made("Option", [held.argument(0)]), held.argument(1)],
                ),
                _ => Type::Unknown,
            },
            "is_some" | "is_none" | "is_some_and" | "is_none_or" => plain(),
            _ => Type::Unknown,
        }
    }

    fn of_result(name: &str, held: Type, error: Type) -> Type {
        match name {
            "?" | "unwrap" | "expect" | "unwrap_or" | "unwrap_or_else" | "unwrap_or_default"
            | "into_ok" | "Ok.0" => held,
            "unwrap_err" | "expect_err" | "into_err" | "Err.0" => error,
            "ok" => made("Option", [held]),
            "err" => made("Option", [error]),
            "as_ref" | "as_mut" | "cloned" | "copied" | "inspect" | "inspect_err" => {
                made("Result", [held, error])
            }
            "map_err" | "or_else" | "or" => made("Result", [held, Type::Unknown]),
            "iter" | "iter_mut" | "into_iter" => made("Iterator", [held]),
            "is_ok" | "is_err" | "is_ok_and" | "is_err_and" => plain(),
            _ => Type::Unknown,
        }
    }

    fn of_map(name: &str, of: &Type) -> Type {
        let (key, value) = (of.argument(0), of.argument(1));
        match name {
            "get" | "get_mut" | "insert" | "remove" => made("Option", [value]),
            "get_key_value" | "remove_entry" | "first_key_value" | "last_key_value"
            | "pop_first" | "pop_last" => made("Option", [made("tuple", [key, value])]),
            "keys" | "into_keys" => made("Iterator", [key]),
            "values" | "values_mut" | "into_values" => made("Iterator", [value]),
            "iter" | "iter_mut" | "into_iter" | "drain" | "range" | "range_mut" => {
                made("Iterator", [made("tuple", [key, value])])
            }
            "entry" => made("Entry", [key, value]),
            "len" | "is_empty" | "contains_key" => plain(),
            _ => Type::Unknown,
        }
    }

    /// What lists and iterators over `element` give.
    fn of_elements(name: &str, of: &Type, element: Type) -> Type {
        match name {
            "iter" | "iter_mut" | "into_iter" | "drain" | "rev" | "skip" | "take" | "step_by"
            | "chain" | "cloned" | "copied" | "peekable" | "fuse" | "cycle" | "filter"
            | "skip_while" | "take_while" | "inspect" | "by_ref" | "union" | "intersection"
            | "difference" | "splice" | "extract_if" | "into_sorted_vec" => {
                made("Iterator", [element])
            }
            "next" | "next_back" | "last" | "first" | "nth" | "nth_back" | "pop" | "pop_front"
            | "pop_back" | "front" | "back" | "peek" | "peek_mut" | "find" | "min" | "max"
            | "min_by" | "max_by" | "min_by_key" | "max_by_key" | "reduce" | "last_mut"
            | "first_mut" | "front_mut" | "back_mut" | "next_if" | "rfind" => {
                made("Option", [element])
            }
            "get" | "get_mut" | "take_first" | "replace" => made("Option", [element]),
            "remove" | "swap_remove" if kind(of) == Kind::List => element,
            "enumerate" => made("Iterator", [made("tuple", [plain(), element])]),
            "windows" | "chunks" | "chunks_mut" | "chunks_exact" | "split" | "rsplit"
            | "chunk_by" => made("Iterator", [made("Array", [element])]),
            "split_first" | "split_last" => {
                let rest = made("Array", [element.clone()]);
                made("Option", [made("tuple", [element, rest])])
            }
            "split_at" | "split_at_mut" => {
                let part = made("Array", [element]);
                made("tuple", [part.clone(), part])
            }
            "partition" => {
                let part = made("Vec", [element]);
                made("tuple", [part.clone(), part])
            }
            "as_slice" | "as_mut_slice" | "to_vec" | "into_vec" | "split_off" | "as_ref"
            | "as_mut" | "to_owned" | "into_boxed_slice" => made("Vec", [element]),
            "flatten" | "concat" => match kind(&element) {
                Kind::Option | Kind::Result => made("Iterator", [element.argument(0)]),
                _ => made("Iterator", [Self.element(&element)]),
            },
            "unzip" => match kind(&element) {
                Kind::Tuple => {
                    let part = |at| made("Vec", [element.argument(at)]);
                    made("tuple", [part(0), part(1)])
                }
                _ => Type::Unknown,
            },
            "len" | "is_empty" | "count" | "contains" | "any" | "all" | "position" => plain(),
            _ => Type::Unknown,
        }
    }
}

impl Library for Rust {
    fn member(&self, of: &Type, name: &str, is_called: bool) -> Type {
        if let Type::Named {
            path, is_declared, ..
        } = of
        {
            // What every type has that isn't anything else than itself: through a `Pin`, or what
            // `pin_project` adds, which has the same fields.
            let is_itself = matches!(name, "as_mut" | "by_ref" | "project" | "project_ref");
            if *is_declared && is_called && is_itself {
                return of.clone();
            }
            if path == "Into" && name == "into" {
                return of.argument(0);
            }
        }
        let known = match kind(of) {
            Kind::Option => Self::of_option(name, of.argument(0)),
            Kind::Result => Self::of_result(name, of.argument(0), of.argument(1)),
            Kind::Locked => match name {
                "unwrap" | "expect" | "await" | "?" | "Ok.0" | "Some.0" | "unwrap_or_else" => {
                    made("MutexGuard", [of.argument(0)])
                }
                "ok" => made("Option", [of.argument(0)]),
                _ => Type::Unknown,
            },
            Kind::Pointer => match name {
                "as_ref" | "as_mut" | "get_mut" | "into_inner" | "into_owned" | "get_ref"
                | "to_mut" => of.argument(0),
                "try_unwrap" => made("Result", [of.argument(0), of.clone()]),
                _ => Type::Unknown,
            },
            Kind::Cell => match name {
                "borrow" | "borrow_mut" | "get_mut" | "get_or_init" => {
                    made("RefMut", [of.argument(0)])
                }
                "lock" | "read" | "write" | "try_lock" | "try_borrow" | "try_borrow_mut"
                | "try_read" | "try_write" => made("Locked", [of.argument(0)]),
                "into_inner" | "take" | "replace" => of.argument(0),
                "get" if matches!(of, Type::Named { path, .. } if path.starts_with("Once")) => {
                    made("Option", [of.argument(0)])
                }
                "get" => of.argument(0),
                _ => Type::Unknown,
            },
            Kind::Map => Self::of_map(name, of),
            Kind::Entry => match name {
                "or_insert" | "or_insert_with" | "or_default" | "or_insert_with_key" => {
                    of.argument(1)
                }
                "and_modify" => of.clone(),
                "key" => of.argument(0),
                "get" | "get_mut" | "into_mut" | "insert" | "remove" => of.argument(1),
                "Occupied.0" | "Vacant.0" => of.clone(),
                _ => Type::Unknown,
            },
            Kind::List | Kind::Iterator => Self::of_elements(name, of, self.element(of)),
            Kind::Future => match name {
                "await" => of.argument(0),
                _ => Type::Unknown,
            },
            Kind::Task => match name {
                "await" | "join" => made("Result", [of.argument(0), plain()]),
                _ => Type::Unknown,
            },
            Kind::Poll => match name {
                "Ready.0" => of.argument(0),
                "is_ready" | "is_pending" => plain(),
                _ => Type::Unknown,
            },
            Kind::Tuple => match name.parse::<usize>() {
                Ok(at) => of.argument(at),
                Err(_) => Type::Unknown,
            },
            Kind::Plain => match name {
                "to_string" | "to_owned" => made("String", []),
                "lines" | "chars" | "split" | "bytes" | "components" | "split_whitespace"
                | "char_indices" | "splitn" | "rsplit"
                    if is_plain(of) =>
                {
                    made("Iterator", [plain()])
                }
                "parse" => made("Result", [Type::Unknown, Type::Unknown]),
                _ => Type::Unknown,
            },
            Kind::Other => match name {
                "to_string" => made("String", []),
                _ => Type::Unknown,
            },
        };
        match known {
            Type::Unknown if !is_called && matches!(kind(of), Kind::Plain | Kind::Other) => {
                // What a variant of the project's own enum carries isn't in something nameless.
                let case = name.split_once('.').map(|(case, _)| case);
                match case {
                    Some(case) if !matches!(case, "Some" | "Ok" | "Err" | "Ready") => Type::Unknown,
                    _ if is_trait(of) => Type::Unknown,
                    _ => Self::inside(of),
                }
            }
            known => known,
        }
    }

    fn element(&self, of: &Type) -> Type {
        match kind(of) {
            Kind::List | Kind::Iterator | Kind::Option | Kind::Result => of.argument(0),
            Kind::Map => made("tuple", [of.argument(0), of.argument(1)]),
            Kind::Plain | Kind::Other => Self::inside(of),
            _ => Type::Unknown,
        }
    }

    fn index(&self, of: &Type) -> Type {
        match kind(of) {
            Kind::Map => of.argument(1),
            Kind::List | Kind::Plain | Kind::Other => self.element(of),
            _ => Type::Unknown,
        }
    }

    fn target(&self, of: &Type) -> Type {
        match kind(of) {
            Kind::Pointer | Kind::Locked => of.argument(0),
            Kind::Plain => match of {
                Type::Named { arguments, .. } if !arguments.is_empty() => {
                    Type::one_of(arguments.iter().cloned())
                }
                _ => of.clone(),
            },
            _ => of.clone(),
        }
    }

    fn handed_on(&self, of: &Type, name: &str, parameter: usize, _count: usize) -> Type {
        match kind(of) {
            Kind::Option => of.argument(0),
            Kind::Result => match name {
                "map_err" | "unwrap_or_else" | "or_else" | "inspect_err" | "is_err_and" => {
                    of.argument(1)
                }
                "map_or_else" => Type::Unknown,
                _ => of.argument(0),
            },
            Kind::Map if name == "retain" => of.argument(parameter),
            Kind::Entry if name == "and_modify" => of.argument(1),
            Kind::List | Kind::Iterator | Kind::Map => match name {
                "fold" | "try_fold" | "scan" if parameter == 0 => Type::Unknown,
                "windows" | "chunks" => Type::Unknown,
                _ => self.element(of),
            },
            Kind::Plain | Kind::Other => Self::inside(of),
            _ => Type::Unknown,
        }
    }

    fn given(&self, of: &Type, name: &str, gives: &Type) -> Type {
        if let Type::Itself(made) = of {
            return Self::associated(made, name, gives);
        }
        let kind_of = kind(of);
        let first = || match kind(gives) {
            Kind::Tuple => gives.argument(0),
            _ => gives.clone(),
        };
        let last = || match gives {
            Type::Named { arguments, .. } if kind(gives) == Kind::Tuple => {
                arguments.last().cloned().unwrap_or(Type::Unknown)
            }
            _ => gives.clone(),
        };
        let known = match (kind_of, name) {
            (Kind::Poll, "map") => made("Poll", [gives.clone()]),
            (Kind::Option, "map" | "zip") => made("Option", [gives.clone()]),
            (Kind::Option | Kind::Result, "and_then" | "map_or" | "map_or_else") => last(),
            (Kind::Option, "or_else" | "or") | (Kind::Option, "unwrap_or" | "unwrap_or_else") => {
                gives.clone()
            }
            (Kind::Result, "map") => made("Result", [gives.clone(), of.argument(1)]),
            (Kind::Result, "unwrap_or" | "unwrap_or_else") => gives.clone(),
            (Kind::List | Kind::Iterator | Kind::Map, "map") if kind_of != Kind::Map => {
                made("Iterator", [gives.clone()])
            }
            (Kind::List | Kind::Iterator, "filter_map" | "flat_map" | "map_while") => {
                made("Iterator", [self.element(gives)])
            }
            (Kind::Iterator, "find_map") => gives.clone(),
            (Kind::Iterator, "fold" | "try_fold") => first(),
            (Kind::Iterator, "zip") => {
                let pair = [self.element(of), self.element(gives)];
                made("Iterator", [made("tuple", pair)])
            }
            (Kind::Plain, "then" | "then_some") => made("Option", [gives.clone()]),
            _ => Type::Unknown,
        };
        let is_outside = matches!(
            of,
            Type::Named {
                is_declared: false,
                ..
            }
        );
        match known {
            // Only what was put in can come out.
            Type::Unknown if is_outside && !is_open(name) => match gives {
                Type::Unknown if is_led(name) => Type::Unknown,
                Type::Unknown => Self::inside(of),
                gives if kind(gives) == Kind::Tuple => {
                    let known = |at: &usize| gives.argument(*at) != Type::Unknown;
                    let all = (0..count(gives)).filter(known).map(|at| gives.argument(at));
                    let all: Vec<Type> = std::iter::once(of.clone()).chain(all).collect();
                    holding(&all).unwrap_or(Type::Unknown)
                }
                gives => holding([of, gives]).unwrap_or(Type::Unknown),
            },
            known => known,
        }
    }

    fn passes_on(&self) -> bool {
        true
    }

    fn has_own(&self, of: &Type, name: &str) -> bool {
        match kind(of) {
            Kind::Pointer | Kind::Locked => matches!(name, "clone" | "to_string"),
            Kind::Plain => matches!(of, Type::Named { arguments, .. } if arguments.is_empty()),
            // A project's type can be made to stand for another one, which `target` knows.
            _ => !matches!(
                of,
                Type::Named {
                    is_declared: true,
                    ..
                }
            ),
        }
    }
}
