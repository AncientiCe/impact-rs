//! Whether what a call gives can be what a parameter takes, which tells overloads apart that
//! take as many things.

use serde::{Deserialize, Serialize};

use super::{is_same, last_segment, places, Fact, Receivers, Says, Scope, Type, Value, Written};
use crate::graph::ParameterShape;
use crate::visible::Given;

/// What a call gives a function, as far as it says something about the function.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Handed {
    /// In the order of `Use::given`.
    pub arguments: Vec<Argument>,
    /// The types around the call, the nearest first.
    pub types: Vec<String>,
    /// Whether the language makes something of the type that is wanted out of what one of its
    /// constructors takes, and turns numbers into others, without the code saying so.
    pub is_converting: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Argument {
    Value(Value),
    /// One that several types can be written as, with the type it has if nothing is wanted:
    /// `"name"` can be a `Tag` in Swift, and `0` a pointer in C++.
    Literal(String),
    /// `[row, other]`, with the first of them.
    List(Box<Argument>),
    /// `.sold` or `.sold(row)`, a member of what is wanted.
    Case {
        name: String,
        is_called: bool,
    },
    Closure {
        /// How many parameters it names.
        count: usize,
        /// Whether it awaits something.
        is_async: bool,
    },
    /// `\.cart.total`, the names behind the type it starts from.
    Path(Vec<String>),
}

/// An `Argument` with its type found.
pub(crate) enum Known {
    Of(Type),
    Literal(String),
    List(Box<Known>),
    Case(String, bool),
    Closure(usize, bool),
    Path(Vec<String>),
}

/// How well an argument suits a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Suit {
    No,
    /// It can't be told.
    Unknown,
    /// By making something new of it.
    Made,
    /// As one of the things the parameter's type stands for.
    Converted,
    /// As it is, by a parameter that takes anything.
    Taken,
    Exactly,
}

/// What the language does by itself to what it is given.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Making {
    Never,
    Once,
    /// It has already made something, which it doesn't do twice.
    Done,
}

/// The null pointer of C++.
const NULL: &str = "nullptr";

impl<'g> Receivers<'g> {
    pub(crate) fn known(&self, argument: &Argument, module: &str, types: &[String]) -> Known {
        match argument {
            Argument::Value(value) => Known::Of(self.follow(value, module, types)),
            Argument::Literal(name) => Known::Literal(name.clone()),
            Argument::List(first) => Known::List(Box::new(self.known(first, module, types))),
            Argument::Case { name, is_called } => Known::Case(name.clone(), *is_called),
            Argument::Closure { count, is_async } => Known::Closure(*count, *is_async),
            Argument::Path(names) => Known::Path(names.clone()),
        }
    }

    /// How `given` suits a parameter of a function that `fact` is about.
    pub(crate) fn suit(
        &self,
        given: &Known,
        fact: &Fact,
        (shape, written): &(ParameterShape, Written),
        is_converting: bool,
    ) -> Suit {
        if *written == Written::Any {
            return match given {
                Known::Of(Type::Unknown) => Suit::Unknown,
                _ => Suit::Taken,
            };
        }
        self.steps.set(0);
        let scope = Scope {
            module: &fact.module,
            types: &fact.types,
            own: None,
            holder: None,
        };
        let wanted = match self.written(written, scope, 0) {
            // Each of several is one of these.
            Type::Named {
                path, arguments, ..
            } if shape.is_variadic && path == "Array" => {
                arguments.into_iter().next().unwrap_or(Type::Unknown)
            }
            wanted => wanted,
        };
        let making = match is_converting {
            true => Making::Once,
            false => Making::Never,
        };
        let suit = self.known_suits(given, &wanted, making);
        match given {
            // One that awaits can only be given to a function that lets it.
            Known::Closure(_, true) if shape.is_function && !shape.is_async => Suit::No,
            Known::Closure(_, false) if shape.is_async => suit.min(Suit::Made),
            _ => suit,
        }
    }

    fn known_suits(&self, given: &Known, wanted: &Type, making: Making) -> Suit {
        match (given, wanted) {
            (Known::Of(of), _) => self.suits(of, wanted, making),
            (_, Type::Unknown) => Suit::Unknown,
            (_, Type::OneOf(all)) => {
                agreed(all.iter().map(|one| self.known_suits(given, one, making)))
            }
            (_, Type::All(all)) => {
                let suits = all.iter().map(|one| self.known_suits(given, one, making));
                suits.min().unwrap_or(Suit::Unknown).min(Suit::Converted)
            }
            (Known::Literal(name), _) => self.literal_suits(name, wanted, making),
            (Known::List(first), Type::Named { path, .. })
                if matches!(path.as_str(), "Array" | "ArraySlice" | "Set") =>
            {
                let suit = self.known_suits(first, &wanted.argument(0), making);
                match path.as_str() {
                    "Array" => suit,
                    _ => suit.min(Suit::Made),
                }
            }
            (Known::List(_), _) => self.literal_suits("Array", wanted, making),
            (Known::Case(name, is_called), Type::Named { .. }) => {
                self.case_suits(name, *is_called, wanted)
            }
            (Known::Case(..), _) => Suit::Unknown,
            (Known::Path(names), Type::Named { path, .. }) if path.ends_with("KeyPath") => {
                let held = names.iter().fold(wanted.argument(0), |of, name| {
                    self.member(&of, name, None, 0)
                });
                self.suits(&held, &wanted.argument(1), Making::Never)
            }
            (Known::Path(_), _) => Suit::Unknown,
            (Known::Closure(count, _), Type::Function(takes, _)) => match &takes[..] {
                _ if takes.len() == *count => Suit::Converted,
                [Type::Tuple(parts)] if parts.len() == *count => Suit::Converted,
                [Type::Unknown] if *count > 1 => Suit::Unknown,
                _ => Suit::No,
            },
            (Known::Closure(..), _) if is_definite(wanted) => Suit::No,
            (Known::Closure(..), _) => Suit::Unknown,
        }
    }

    fn case_suits(&self, name: &str, is_called: bool, wanted: &Type) -> Suit {
        if name == "init" {
            return Suit::Unknown;
        }
        let members = self.members(wanted, name);
        let is_such = members
            .iter()
            .any(|(fact, _)| matches!(fact.says, Says::Gives(..)) == is_called);
        match is_such {
            true => Suit::Converted,
            false if is_declared(wanted) => Suit::No,
            false => Suit::Unknown,
        }
    }

    fn literal_suits(&self, name: &str, wanted: &Type, making: Making) -> Suit {
        let usual = Type::outside(if name == "0" { "int" } else { name }, Vec::new());
        match wanted {
            Type::Pointer(_) if matches!(name, "0" | NULL) => return Suit::Converted,
            Type::Named { path, .. } if name == NULL => {
                return match is_number(path) {
                    true => Suit::No,
                    false => Suit::Unknown,
                };
            }
            _ => {}
        }
        let suits = self.suits(&usual, wanted, making);
        let Type::Named { path, .. } = wanted else {
            return suits;
        };
        if suits != Suit::No || making != Making::Never {
            return suits;
        }
        let (protocol, others): (_, &[&str]) = match name {
            "String" => ("String", &["Substring", "Character"]),
            "Int" => (
                "Integer",
                &[
                    "Int8", "Int16", "Int32", "Int64", "UInt", "UInt8", "UInt16", "UInt32",
                    "UInt64", "Double", "Float",
                ],
            ),
            "Double" => ("Float", &["Float"]),
            "Bool" => ("Boolean", &[]),
            other => (other, &["Set"]),
        };
        if others.contains(&path.as_str()) {
            return Suit::Converted;
        }
        let protocol = format!("ExpressibleBy{protocol}");
        let is_so = |t: &Type| matches!(t, Type::Named { path, .. } if path.starts_with(&protocol));
        match self.with_extended(wanted).iter().any(is_so) {
            true => Suit::Converted,
            false => Suit::No,
        }
    }

    fn suits(&self, given: &Type, wanted: &Type, making: Making) -> Suit {
        match (given, wanted) {
            // `Cart.self`
            (Type::Itself(_), _) if making == Making::Never && is_definite(wanted) => Suit::No,
            (Type::Unknown | Type::Itself(_) | Type::Parameter(_), _)
            | (_, Type::Unknown | Type::Itself(_) | Type::Parameter(_)) => Suit::Unknown,
            (Type::OneOf(all), _) => agreed(all.iter().map(|one| self.suits(one, wanted, making))),
            (_, Type::OneOf(all)) => agreed(all.iter().map(|one| self.suits(given, one, making))),
            (_, Type::All(all)) => {
                let suits = all.iter().map(|one| self.suits(given, one, making));
                suits.min().unwrap_or(Suit::Unknown).min(Suit::Converted)
            }
            (Type::All(all), _) => {
                let mut suits = all.iter().map(|one| self.suits(one, wanted, making));
                match suits.any(|suit| suit > Suit::Unknown) {
                    true => Suit::Converted,
                    false => Suit::Unknown,
                }
            }
            (Type::Tuple(given), Type::Tuple(wanted)) if given.len() == wanted.len() => {
                let parts = given.iter().zip(wanted);
                let suits =
                    parts.map(|((_, given), (_, wanted))| self.suits(given, wanted, making));
                suits.min().unwrap_or(Suit::Exactly)
            }
            (Type::Tuple(_), Type::Tuple(_)) => Suit::No,
            (Type::Tuple(_) | Type::Function(..), _)
                if making == Making::Never && is_definite(wanted) =>
            {
                Suit::No
            }
            (Type::Tuple(_) | Type::Function(..), _) | (_, Type::Tuple(_) | Type::Function(..)) => {
                Suit::Unknown
            }
            (Type::Pointer(given), Type::Pointer(wanted)) => {
                match self.suits(given, wanted, Making::Never) {
                    Suit::Exactly => Suit::Exactly,
                    _ if is_named(wanted, "void") => Suit::Converted,
                    Suit::No if !(is_definite(given) && is_definite(wanted)) => Suit::Unknown,
                    suit => suit,
                }
            }
            (Type::Pointer(of), Type::Named { path, .. }) => match path.as_str() {
                "bool" => Suit::Converted,
                "string" if is_named(of, "char") => Suit::Made,
                _ if is_plain(path) => Suit::No,
                _ if is_declared(wanted) => self.made_of(given, wanted, making),
                _ => Suit::Unknown,
            },
            (Type::Named { path, .. }, Type::Pointer(_)) => match path.as_str() {
                _ if is_plain(path) => Suit::No,
                "unique_ptr" | "shared_ptr" | "vector" => Suit::No,
                _ if is_declared(given) => self.turned_into(given, wanted, making),
                _ => Suit::Unknown,
            },
            (Type::Named { .. }, Type::Named { .. }) => self.named_suits(given, wanted, making),
        }
    }

    fn named_suits(&self, given: &Type, wanted: &Type, making: Making) -> Suit {
        let (Some(own), Some(other)) = (path(given), path(wanted)) else {
            return Suit::Unknown;
        };
        if own.is_empty() || other.is_empty() {
            return Suit::Unknown;
        }
        let is_it = |one: &Type| {
            let is_declared = is_declared(one) == is_declared(wanted);
            is_declared && path(one).is_some_and(|one| is_same(one, other))
        };
        if is_it(given) {
            return self.made_of_the_same(given, wanted, making);
        }
        if self.with_extended(given).iter().skip(1).any(is_it) {
            return Suit::Converted;
        }
        match (making, is_declared(wanted)) {
            (Making::Never, _) if is_definite(given) && is_definite(wanted) => Suit::No,
            (Making::Never, _) => Suit::Unknown,
            (_, true) => self.made_of(given, wanted, making),
            _ if is_number(own) && is_number(other) => Suit::Converted,
            _ if is_plain(own) && is_plain(other) => Suit::No,
            _ if is_declared(given) && is_plain(other) => self.turned_into(given, wanted, making),
            _ => Suit::Unknown,
        }
    }

    /// For two of one type, by what they are made of: an `[Int]` is no `[Row]`.
    fn made_of_the_same(&self, given: &Type, wanted: &Type, making: Making) -> Suit {
        let (Type::Named { arguments: own, .. }, Type::Named { arguments, .. }) = (given, wanted)
        else {
            return Suit::Unknown;
        };
        if own.len() != arguments.len() {
            return Suit::Exactly;
        }
        let suits = own.iter().zip(arguments).map(|(own, wanted)| {
            let is_changing = making != Making::Never;
            match self.suits(own, wanted, Making::Never) {
                Suit::Converted if is_changing => Suit::No,
                Suit::No if !(is_definite(own) && is_definite(wanted)) => Suit::Unknown,
                suit => suit,
            }
        });
        suits.min().unwrap_or(Suit::Exactly)
    }

    /// Whether a constructor of `wanted` takes what is given, in a language that calls it
    /// without being told to.
    fn made_of(&self, given: &Type, wanted: &Type, making: Making) -> Suit {
        if making != Making::Once {
            return Suit::No;
        }
        let one = [Given::Argument("_".to_string())];
        let constructors = self.members(wanted, "init");
        let suits = constructors.iter().filter_map(|(fact, holder)| {
            let Says::Gives(takes, _) = &fact.says else {
                return None;
            };
            let at = *places(takes, &one)?.first()?;
            let scope = Scope {
                module: &fact.module,
                types: &fact.types,
                own: Some(wanted),
                holder: Some(holder),
            };
            let taken = self.written(&takes.get(at)?.1, scope, 0);
            Some(self.suits(given, &taken, Making::Done))
        });
        match suits.max().unwrap_or(Suit::No) {
            Suit::No if !is_definite(given) => Suit::Unknown,
            Suit::No if self.extends_outside(path(wanted).unwrap_or_default()) => Suit::Unknown,
            Suit::No => self.turned_into(given, wanted, making),
            Suit::Unknown => Suit::Unknown,
            _ => Suit::Made,
        }
    }

    /// Whether what is given says how to turn it into what is wanted: `operator bool()`.
    fn turned_into(&self, given: &Type, wanted: &Type, making: Making) -> Suit {
        if making != Making::Once {
            return Suit::No;
        }
        let Some(own) = path(given).filter(|_| is_declared(given)) else {
            return Suit::No;
        };
        // An enum is a number as well.
        if self.facts_of(own).is_empty() || self.extends_outside(own) {
            return Suit::Unknown;
        }
        let conversions = self.members(given, CONVERSION);
        let suits = conversions.iter().filter_map(|(fact, holder)| {
            let Says::Gives(_, value) = &fact.says else {
                return None;
            };
            let scope = Scope {
                module: &fact.module,
                types: &fact.types,
                own: Some(given),
                holder: Some(holder),
            };
            Some(self.suits(&self.value(value, scope, 0), wanted, Making::Done))
        });
        match suits.max() {
            None | Some(Suit::No) => Suit::No,
            Some(Suit::Unknown) => Suit::Unknown,
            _ => Suit::Made,
        }
    }
}

/// The name of a `Fact` about what something can be turned into without being told to.
pub const CONVERSION: &str = "operator type";

fn path(of: &Type) -> Option<&str> {
    match of {
        Type::Named { path, .. } => Some(path),
        _ => None,
    }
}

fn is_declared(of: &Type) -> bool {
    matches!(
        of,
        Type::Named {
            is_declared: true,
            ..
        }
    )
}

fn is_named(of: &Type, name: &str) -> bool {
    path(of).is_some_and(|path| last_segment(path) == name)
}

/// Whether all that is to know about what it can stand for is known.
fn is_definite(of: &Type) -> bool {
    match of {
        Type::Named { path, .. } => is_declared(of) || is_plain(path),
        Type::Pointer(of) => is_definite(of),
        _ => false,
    }
}

/// Whether it is a type of the language's own library that is no other name for another and
/// not made of anything that is.
fn is_plain(path: &str) -> bool {
    let is_swift = matches!(
        path,
        "String"
            | "Substring"
            | "Character"
            | "Int"
            | "Int8"
            | "Int16"
            | "Int32"
            | "Int64"
            | "UInt"
            | "UInt8"
            | "UInt16"
            | "UInt32"
            | "UInt64"
            | "Double"
            | "Float"
            | "Bool"
            | "Array"
            | "ArraySlice"
            | "Dictionary"
            | "Set"
            | "Range"
            | "ClosedRange"
            | "Date"
            | "URL"
    );
    is_swift || path == "string" || is_number(path)
}

/// Whether it is one of the numbers of C++, which turn into each other.
fn is_number(path: &str) -> bool {
    let first = path.split(' ').next().unwrap_or(path);
    matches!(
        first,
        "bool"
            | "char"
            | "short"
            | "int"
            | "long"
            | "signed"
            | "unsigned"
            | "float"
            | "double"
            | "size_t"
            | "ptrdiff_t"
            | "int8_t"
            | "int16_t"
            | "int32_t"
            | "int64_t"
            | "uint8_t"
            | "uint16_t"
            | "uint32_t"
            | "uint64_t"
    )
}

/// What holds for each of several.
fn agreed(suits: impl Iterator<Item = Suit>) -> Suit {
    let suits: Vec<Suit> = suits.collect();
    match &suits[..] {
        [first, rest @ ..] if rest.iter().all(|suit| suit == first) => *first,
        _ => Suit::Unknown,
    }
}
