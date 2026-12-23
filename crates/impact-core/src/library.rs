//! What `typed` has to know about Kotlin's own library: which of its functions hand their
//! receiver, an element of it or a lambda's result on, since that is how one of the
//! project's own types gets through them (`carts.first { it.isOpen() }.close()`).

use crate::typed::Type;

/// Types nothing else extends, with what they extend themselves.
const FINAL: &[(&str, &[&str])] = &[
    ("Boolean", &["Comparable"]),
    ("Byte", &["Comparable", "Number", "Int"]),
    ("Char", &["Comparable"]),
    ("Double", &["Comparable", "Number"]),
    ("Float", &["Comparable", "Number"]),
    // A literal of it also is any of the other whole numbers.
    ("Int", &["Comparable", "Number", "Byte", "Long", "Short"]),
    ("Long", &["Comparable", "Number"]),
    ("Regex", &[]),
    ("Short", &["Comparable", "Number", "Int"]),
    ("String", &["CharSequence", "Comparable"]),
    ("Unit", &[]),
];

const COLLECTIONS: &[&str] = &[
    "Array",
    "ArrayList",
    "Collection",
    "Iterable",
    "LinkedHashSet",
    "HashSet",
    "List",
    "MutableCollection",
    "MutableIterable",
    "MutableList",
    "MutableSet",
    "Sequence",
    "Set",
];

const MAPS: &[&str] = &["HashMap", "LinkedHashMap", "Map", "MutableMap"];

pub(crate) fn is_final(name: &str) -> bool {
    FINAL.iter().any(|(n, _)| *n == name)
}

/// Whether the library's type `name` is accepted where it asks for `wanted`, if that can be
/// told.
pub(crate) fn fits(name: &str, wanted: &str) -> Option<bool> {
    if name == wanted {
        return Some(true);
    }
    if wanted == "_" || name == "_of" || wanted == "_of" {
        return None;
    }
    if let Some((_, extended)) = FINAL.iter().find(|(n, _)| *n == name) {
        return Some(extended.contains(&wanted));
    }
    let is_collection = |n: &str| COLLECTIONS.contains(&n);
    let is_map = |n: &str| MAPS.contains(&n);
    if is_final(wanted)
        || (is_map(name) && is_collection(wanted))
        || (is_collection(name) && is_map(wanted))
    {
        return Some(false);
    }
    if is_collection(name) && matches!(wanted, "Iterable" | "Collection") {
        return Some(!matches!(name, "Array" | "Sequence"));
    }
    if is_collection(name) && is_collection(wanted) {
        return match (name, wanted) {
            ("MutableList" | "ArrayList", "List" | "MutableList" | "MutableCollection")
            | (
                "MutableSet" | "HashSet" | "LinkedHashSet",
                "Set" | "MutableSet" | "MutableCollection",
            ) => Some(true),
            ("Iterable" | "Collection" | "MutableCollection" | "MutableIterable", _) => None,
            _ => Some(false),
        };
    }
    None
}

/// Whether a function makes a collection of the things it is given.
pub(crate) fn collects(name: &str) -> bool {
    matches!(
        name,
        "arrayListOf"
            | "arrayOf"
            | "hashSetOf"
            | "linkedSetOf"
            | "listOf"
            | "listOfNotNull"
            | "mutableListOf"
            | "mutableSetOf"
            | "sequenceOf"
            | "setOf"
    )
}

fn map_parts(of: &Type) -> Option<(&Type, &Type)> {
    match of {
        Type::Outside(name, arguments) if MAPS.contains(&name.as_str()) => match &arguments[..] {
            [key, value] => Some((key, value)),
            _ => None,
        },
        _ => None,
    }
}

/// What a loop over `of` gives.
pub(crate) fn element(of: &Type) -> Type {
    if let Some((key, value)) = map_parts(of) {
        return Type::outside("Entry", vec![key.clone(), value.clone()]);
    }
    match of {
        Type::Outside(name, arguments) => match (&arguments[..], name.as_str()) {
            ([_, element], "_of") => element.clone(),
            ([only], _) => only.clone(),
            ([], _) => Type::outside("_", Vec::new()),
            _ => Type::Unknown,
        },
        _ => Type::Unknown,
    }
}

/// `of` as it was before `Typed::as_library_type`.
fn itself(of: &Type) -> Type {
    match of {
        Type::Outside(name, arguments) if name == "_of" => arguments[0].clone(),
        _ => of.clone(),
    }
}

pub(crate) fn component(of: &Type, index: u32) -> Type {
    match of {
        Type::Outside(name, arguments) if matches!(name.as_str(), "Pair" | "Triple" | "Entry") => {
            arguments
                .get(index as usize)
                .cloned()
                .unwrap_or(Type::Unknown)
        }
        Type::Outside(name, arguments)
            if COLLECTIONS.contains(&name.as_str()) && arguments.len() == 1 =>
        {
            arguments[0].clone()
        }
        Type::Outside(name, _) if name == "IndexedValue" && index == 0 => {
            Type::outside("Int", Vec::new())
        }
        Type::Outside(name, _) if name == "IndexedValue" => element(of),
        _ if !of.may_hold_project_type() => Type::outside("_", Vec::new()),
        _ => Type::Unknown,
    }
}

/// The property `name` of something from outside the project.
pub(crate) fn property(of: &Type, name: &str) -> Type {
    if let Some((key, value)) = map_parts(of) {
        return match name {
            "keys" => list(key.clone()),
            "values" => list(value.clone()),
            "entries" => list(element(of)),
            _ => Type::outside("Int", Vec::new()),
        };
    }
    match (of, name) {
        (Type::Outside(entry, arguments), "key" | "first") if entry != "_" => {
            arguments.first().cloned().unwrap_or(Type::Unknown)
        }
        (Type::Outside(entry, arguments), "value" | "second") if entry != "_" => {
            arguments.last().cloned().unwrap_or(Type::Unknown)
        }
        (_, "size" | "length" | "lastIndex") => Type::outside("Int", Vec::new()),
        (_, "indices") => list(Type::outside("Int", Vec::new())),
        _ if !of.may_hold_project_type() => Type::outside("_", Vec::new()),
        _ => Type::Unknown,
    }
}

fn list(of: Type) -> Type {
    Type::outside("List", vec![of])
}

/// What a function of the library gives the lambda it takes: a receiver and parameters.
/// `given` is the call's first other argument.
pub(crate) fn lambda(
    name: &str,
    receiver: Option<&Type>,
    given: Option<&Type>,
) -> Option<(Option<Type>, Vec<Type>)> {
    let int = || Type::outside("Int", Vec::new());
    match (name, receiver) {
        ("apply" | "run", Some(on)) => return Some((Some(itself(on)), Vec::new())),
        ("with", None) => return Some((given.cloned(), Vec::new())),
        ("let" | "also" | "takeIf" | "takeUnless" | "use", Some(on)) => {
            return Some((None, vec![itself(on)]))
        }
        ("run" | "lazy" | "synchronized" | "runCatching" | "require" | "check", None)
        | ("ifEmpty" | "ifBlank" | "getOrPut" | "getOrElse", Some(_)) => {
            return Some((None, vec![Type::Unknown]))
        }
        ("repeat" | "List" | "Array" | "MutableList", None) => return Some((None, vec![int()])),
        ("buildString", None) => {
            return Some((Some(Type::outside("StringBuilder", Vec::new())), Vec::new()))
        }
        ("buildList" | "buildSet" | "buildMap", None) => {
            return Some((Some(Type::outside("_", Vec::new())), Vec::new()))
        }
        _ => {}
    }
    let on = receiver?;
    if !matches!(on, Type::Outside(..)) {
        return None;
    }
    let each = element(on);
    let parameters = match name {
        "forEachIndexed" | "mapIndexed" | "mapIndexedNotNull" | "filterIndexed"
        | "flatMapIndexed" | "onEachIndexed" => vec![int(), each],
        "fold" => vec![given.cloned().unwrap_or(Type::Unknown), each],
        "foldRight" => vec![each, given.cloned().unwrap_or(Type::Unknown)],
        "reduce" | "zipWithNext" | "sortedWith" | "sortWith" => vec![each.clone(), each],
        "zip" => vec![each, given.map_or(Type::Unknown, element)],
        "chunked" | "windowed" => vec![list(each)],
        "all"
        | "any"
        | "associate"
        | "associateBy"
        | "associateByTo"
        | "associateWith"
        | "count"
        | "distinctBy"
        | "dropLastWhile"
        | "dropWhile"
        | "filter"
        | "filterNot"
        | "filterNotTo"
        | "filterTo"
        | "find"
        | "findLast"
        | "first"
        | "firstNotNullOf"
        | "firstNotNullOfOrNull"
        | "firstOrNull"
        | "flatMap"
        | "flatMapTo"
        | "forEach"
        | "groupBy"
        | "groupByTo"
        | "indexOfFirst"
        | "indexOfLast"
        | "joinToString"
        | "last"
        | "lastOrNull"
        | "map"
        | "mapNotNull"
        | "mapNotNullTo"
        | "mapTo"
        | "maxBy"
        | "maxByOrNull"
        | "maxOf"
        | "maxOfOrNull"
        | "minBy"
        | "minByOrNull"
        | "minOf"
        | "minOfOrNull"
        | "none"
        | "onEach"
        | "partition"
        | "removeAll"
        | "removeIf"
        | "retainAll"
        | "single"
        | "singleOrNull"
        | "sortBy"
        | "sortByDescending"
        | "sortedBy"
        | "sortedByDescending"
        | "sumBy"
        | "sumOf"
        | "takeLastWhile"
        | "takeWhile" => {
            // Java's own `Map.forEach` and Kotlin's are told apart by how many there are.
            vec![each]
        }
        "mapKeys" | "mapValues" => vec![each],
        "filterKeys" => vec![map_parts(on)?.0.clone()],
        "filterValues" => vec![map_parts(on)?.1.clone()],
        _ => return None,
    };
    Some((None, parameters))
}

/// What a function of the library gives back. `given` are the types of the call's
/// arguments, `lambda` is the type its lambda gives back.
pub(crate) fn result(
    name: &str,
    receiver: Option<&Type>,
    types: &[Type],
    given: &[Type],
    lambda: Option<&Type>,
) -> Type {
    let from_lambda = || lambda.cloned().unwrap_or(Type::Unknown);
    let first = || given.first().cloned().unwrap_or(Type::Unknown);
    if let Some(on) = receiver {
        if let Some(found) = result_on(name, on, given, lambda) {
            return found;
        }
        let holds = |t: &Type| t.may_hold_project_type();
        let is_open = holds(on)
            || types.iter().any(holds)
            || given.iter().any(holds)
            || lambda.is_some_and(holds);
        return match is_open {
            true => Type::Unknown,
            false => Type::outside("_", Vec::new()),
        };
    }
    match name {
        "run" | "with" | "synchronized" => from_lambda(),
        "lazy" => Type::outside("Lazy", vec![from_lambda()]),
        "requireNotNull" | "checkNotNull" => first(),
        "error" | "TODO" => Type::outside("Nothing", Vec::new()),
        "require" | "check" | "println" | "print" | "repeat" => Type::outside("Unit", Vec::new()),
        "buildString" => Type::outside("String", Vec::new()),
        "arrayOf" | "listOf" | "listOfNotNull" | "mutableListOf" | "arrayListOf" | "sequenceOf"
        | "emptyList" | "emptyArray" | "emptySequence" | "setOf" | "mutableSetOf" | "emptySet"
        | "hashSetOf" | "linkedSetOf" | "ArrayList" | "HashSet" | "LinkedHashSet" => {
            let kind = match name {
                "arrayOf" | "emptyArray" => "Array",
                "sequenceOf" | "emptySequence" => "Sequence",
                "setOf" | "emptySet" => "Set",
                "mutableSetOf" | "hashSetOf" | "linkedSetOf" | "HashSet" | "LinkedHashSet" => {
                    "MutableSet"
                }
                "listOf" | "listOfNotNull" | "emptyList" => "List",
                _ => "MutableList",
            };
            let held = types.first().cloned().unwrap_or_else(first);
            Type::outside(kind, vec![held])
        }
        "List" | "MutableList" | "Array" => Type::outside(name, vec![from_lambda()]),
        "mapOf" | "mutableMapOf" | "hashMapOf" | "linkedMapOf" | "emptyMap" | "HashMap"
        | "LinkedHashMap" | "sortedMapOf" => {
            let held = match (types, given.first()) {
                ([key, value], _) => vec![key.clone(), value.clone()],
                (_, Some(Type::Outside(pair, arguments))) if pair == "Pair" => arguments.clone(),
                _ => vec![Type::Unknown, Type::Unknown],
            };
            Type::outside("Map", held)
        }
        "Pair" | "Triple" => Type::outside(name, given.to_vec()),
        "maxOf" | "minOf" => first(),
        _ => {
            let holds = |t: &Type| t.may_hold_project_type();
            let is_open =
                types.iter().any(holds) || given.iter().any(holds) || lambda.is_some_and(holds);
            match is_open {
                true => Type::Unknown,
                false => Type::outside("_", types.to_vec()),
            }
        }
    }
}

fn result_on(name: &str, on: &Type, given: &[Type], lambda: Option<&Type>) -> Option<Type> {
    let from_lambda = || lambda.cloned().unwrap_or(Type::Unknown);
    match name {
        "let" | "run" | "use" => return Some(from_lambda()),
        "also" | "apply" | "takeIf" | "takeUnless" => return Some(itself(on)),
        "to" => {
            let other = given.first().cloned().unwrap_or(Type::Unknown);
            return Some(Type::outside("Pair", vec![itself(on), other]));
        }
        "toString" | "joinToString" => return Some(Type::outside("String", Vec::new())),
        "hashCode" | "compareTo" | "count" | "indexOf" | "indexOfFirst" => {
            return Some(Type::outside("Int", Vec::new()))
        }
        "equals" | "all" | "any" | "none" | "contains" | "containsKey" | "isEmpty"
        | "isNotEmpty" => return Some(Type::outside("Boolean", Vec::new())),
        _ => {}
    }
    let Type::Outside(kind, arguments) = on else {
        return None;
    };
    if let Some((key, value)) = map_parts(on) {
        let found = match name {
            "get" | "getValue" | "getOrPut" | "getOrDefault" | "getOrElse" | "remove" | "put" => {
                value.clone()
            }
            "filter" | "filterNot" | "filterKeys" | "filterValues" | "toMap" | "toMutableMap"
            | "plus" | "minus" | "orEmpty" | "onEach" | "toSortedMap" => on.clone(),
            "mapValues" => Type::outside("Map", vec![key.clone(), from_lambda()]),
            "mapKeys" => Type::outside("Map", vec![from_lambda(), value.clone()]),
            "toList" => list(Type::outside("Pair", vec![key.clone(), value.clone()])),
            _ => return collected(name, &element(on), "List", lambda, given),
        };
        return Some(found);
    }
    if arguments.is_empty() {
        return None;
    }
    let kind = match kind.as_str() {
        "Sequence" | "Flow" => kind.as_str(),
        _ => "List",
    };
    collected(name, &element(on), kind, lambda, given)
}

/// What a collection's function gives back, from what its elements are.
fn collected(
    name: &str,
    each: &Type,
    kind: &str,
    lambda: Option<&Type>,
    given: &[Type],
) -> Option<Type> {
    let from_lambda = || lambda.cloned().unwrap_or(Type::Unknown);
    let of = |held: Type| Some(Type::outside(kind, vec![held]));
    match name {
        "elementAt" | "elementAtOrNull" | "find" | "findLast" | "first" | "firstOrNull" | "get"
        | "getOrNull" | "getOrElse" | "last" | "lastOrNull" | "max" | "maxBy" | "maxByOrNull"
        | "maxOrNull" | "min" | "minBy" | "minByOrNull" | "minOrNull" | "next" | "peek"
        | "poll" | "pop" | "random" | "randomOrNull" | "reduce" | "removeAt" | "removeFirst"
        | "removeFirstOrNull" | "removeLast" | "removeLastOrNull" | "set" | "single"
        | "singleOrNull" => Some(each.clone()),
        "asReversed" | "distinct" | "distinctBy" | "drop" | "dropLast" | "dropLastWhile"
        | "dropWhile" | "filter" | "filterIndexed" | "filterNot" | "filterNotNull" | "ifEmpty"
        | "intersect" | "minus" | "onEach" | "orEmpty" | "plus" | "reversed" | "shuffled"
        | "slice" | "sorted" | "sortedBy" | "sortedByDescending" | "sortedDescending"
        | "sortedWith" | "subList" | "subtract" | "take" | "takeLast" | "takeLastWhile"
        | "takeWhile" | "union" | "iterator" | "listIterator" => of(each.clone()),
        "asSequence" => Some(Type::outside("Sequence", vec![each.clone()])),
        "asIterable" | "asList" | "toList" => Some(list(each.clone())),
        "toMutableList" => Some(Type::outside("MutableList", vec![each.clone()])),
        "toSet" => Some(Type::outside("Set", vec![each.clone()])),
        "toMutableSet" => Some(Type::outside("MutableSet", vec![each.clone()])),
        "toTypedArray" => Some(Type::outside("Array", vec![each.clone()])),
        "map" | "mapIndexed" | "mapIndexedNotNull" | "mapNotNull" => of(from_lambda()),
        "flatMap" | "flatMapIndexed" => of(element(&from_lambda())),
        "flatten" => of(element(each)),
        "withIndex" => of(Type::outside("IndexedValue", vec![each.clone()])),
        "zip" if lambda.is_none() => {
            let other = given.first().map_or(Type::Unknown, element);
            of(Type::outside("Pair", vec![each.clone(), other]))
        }
        "zip" | "chunked" | "windowed" if lambda.is_some() => of(from_lambda()),
        "chunked" | "windowed" => of(list(each.clone())),
        "partition" => Some(Type::outside(
            "Pair",
            vec![list(each.clone()), list(each.clone())],
        )),
        "firstNotNullOf"
        | "firstNotNullOfOrNull"
        | "maxOf"
        | "minOf"
        | "maxOfOrNull"
        | "minOfOrNull" => Some(from_lambda()),
        "fold" => given.first().cloned(),
        "groupBy" => Some(Type::outside(
            "Map",
            vec![from_lambda(), list(each.clone())],
        )),
        "associateBy" => Some(Type::outside("Map", vec![from_lambda(), each.clone()])),
        "associateWith" => Some(Type::outside("Map", vec![each.clone(), from_lambda()])),
        "associate" | "toMap" => {
            let pair = if name == "toMap" {
                each.clone()
            } else {
                from_lambda()
            };
            match pair {
                Type::Outside(_, arguments) if arguments.len() == 2 => {
                    Some(Type::outside("Map", arguments))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Whether the library has a function of this name for so many of its types that a call to
/// it on something unknown says little about the project's own.
pub(crate) fn declares(name: &str) -> bool {
    let each = Type::outside("_", Vec::new());
    matches!(
        name,
        "add"
            | "addAll"
            | "append"
            | "clear"
            | "close"
            | "copy"
            | "create"
            | "delete"
            | "format"
            | "invoke"
            | "matches"
            | "of"
            | "parse"
            | "put"
            | "putAll"
            | "read"
            | "remove"
            | "replace"
            | "split"
            | "start"
            | "stop"
            | "write"
    ) || result_on(name, &list(each), &[], None).is_some()
}
