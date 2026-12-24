//! What the variables of a function hold at one point of it.

use std::collections::HashMap;
use std::rc::Rc;

use impact_core::receivers::{Value, Written};

use crate::types::named;

/// How big a value can get before it is given up on. Variables set to each other over and
/// over would grow without end.
const MAX_SIZE: usize = 60;

/// A variable, or something reached through one like `self.client`.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    /// What it was last set to.
    set_to: Rc<Value>,
    /// What a condition around says that it is.
    seen_as: Option<Rc<Value>>,
    /// What its annotation says.
    declared: Option<Rc<Value>>,
    /// Whether it is a variable of the function, and not only something known about a name
    /// from outside it.
    is_local: bool,
}

impl Held {
    fn now(&self) -> &Rc<Value> {
        self.seen_as.as_ref().unwrap_or(&self.set_to)
    }
}

/// The variables known at one point, by name. What is reached through one is there under what
/// the code writes: `self.client`.
#[derive(Debug, Clone, Default)]
pub(crate) struct Flow {
    held: HashMap<Rc<str>, Held>,
}

impl Flow {
    /// What `name` holds, if anything is known about it here.
    pub(crate) fn get(&self, name: &str) -> Option<&Value> {
        self.held.get(name).map(|held| &**held.now())
    }

    /// Whether `name` is a variable of the function, which hides what the file has under it.
    pub(crate) fn hides(&self, name: &str) -> bool {
        self.held.get(name).is_some_and(|held| held.is_local)
    }

    /// A variable of the function that isn't set yet.
    pub(crate) fn hide(&mut self, name: &str) {
        self.forget(name);
        self.set(name, none(), true);
    }

    pub(crate) fn forget(&mut self, name: &str) {
        self.held.remove(name);
        self.forget_members(name);
    }

    fn forget_members(&mut self, name: &str) {
        if self.held.keys().any(|key| is_member(key, name)) {
            self.held.retain(|key, _| !is_member(key, name));
        }
    }

    /// A variable with an annotation, or a parameter.
    pub(crate) fn declare(&mut self, name: &str, value: Option<Value>, is_local: bool) {
        self.forget_members(name);
        let value = value.map(limited).filter(|v| *v != Value::Unknown);
        let declared = value.map(Rc::new);
        let held = Held {
            set_to: declared.clone().unwrap_or_else(|| Rc::new(Value::Unknown)),
            seen_as: None,
            declared,
            is_local,
        };
        self.held.insert(name.into(), held);
    }

    pub(crate) fn set(&mut self, name: &str, value: Value, is_local: bool) {
        self.forget_members(name);
        let declared = self.held.get(name).and_then(|held| held.declared.clone());
        let value = match (limited(value), &declared) {
            // An empty list doesn't say what it is for, and the annotation does.
            (Value::Unknown | Value::List(_), Some(declared)) => declared.clone(),
            (value, Some(declared)) => Rc::new(Value::Either(
                Box::new(value),
                Box::new((**declared).clone()),
            )),
            (value, None) => Rc::new(value),
        };
        let is_member = name.contains('.');
        if is_member && (*value == Value::Unknown || *value == none()) {
            // What the class says about it is all there is.
            self.held.remove(name);
            return;
        }
        let held = Held {
            set_to: value,
            seen_as: None,
            declared,
            is_local: is_local && !is_member,
        };
        self.held.insert(name.into(), held);
    }

    /// Takes in that `name` is of a type, as `isinstance` says.
    pub(crate) fn see(&mut self, name: &str, value: Value) {
        self.forget_members(name);
        let value = Some(Rc::new(value));
        match self.held.get_mut(name) {
            Some(held) => held.seen_as = value,
            None => {
                let held = Held {
                    set_to: Rc::new(Value::Unknown),
                    seen_as: value,
                    declared: None,
                    is_local: false,
                };
                self.held.insert(name.into(), held);
            }
        }
    }

    /// What is known where several ways through the code meet.
    pub(crate) fn meet(all: Vec<Flow>) -> Option<Flow> {
        let mut all = all.into_iter();
        let mut met = all.next()?;
        for other in all {
            met.held.retain(|name, held| {
                // Without an entry what the file or the class says is all there is.
                held.is_local || other.held.contains_key(name)
            });
            for (name, theirs) in other.held {
                match met.held.get_mut(&name) {
                    Some(ours) => ours.meet(theirs),
                    None if theirs.is_local => {
                        met.held.insert(name, theirs);
                    }
                    None => {}
                }
            }
        }
        Some(met)
    }
}

impl Held {
    fn meet(&mut self, other: Held) {
        if self.set_to == other.set_to {
            if self.seen_as != other.seen_as {
                self.seen_as = None;
            }
            return;
        }
        let both = vec![(**self.now()).clone(), (**other.now()).clone()];
        self.set_to = Rc::new(limited(one_of(both)));
        self.seen_as = None;
        if self.declared != other.declared {
            self.declared = None;
        }
    }
}

fn is_member(key: &str, name: &str) -> bool {
    key.strip_prefix(name)
        .is_some_and(|rest| rest.starts_with('.'))
}

pub(crate) fn none() -> Value {
    Value::Of(named("None", Vec::new()))
}

/// One of these, leaving out `None`, which has no members.
pub(crate) fn one_of(all: Vec<Value>) -> Value {
    let mut found: Vec<Value> = Vec::new();
    for one in all {
        let several = match one {
            Value::OneOf(several) => several,
            one => vec![one],
        };
        for one in several {
            if one != none() && !found.contains(&one) {
                found.push(one);
            }
        }
    }
    match found.len() {
        0 => none(),
        1 => found.remove(0),
        _ => Value::OneOf(found),
    }
}

/// `value`, or nothing if it has become too big to follow.
fn limited(value: Value) -> Value {
    match size(&value) > MAX_SIZE {
        true => Value::Unknown,
        false => value,
    }
}

fn size(value: &Value) -> usize {
    1 + match value {
        Value::Member(of, _)
        | Value::Call(of, _)
        | Value::Index(of, _)
        | Value::Element(of)
        | Value::Part(of, _)
        | Value::Supposed(of)
        | Value::List(of) => size(of),
        Value::Either(one, other) => size(one) + size(other),
        Value::OneOf(all) => all.iter().map(size).sum(),
        Value::Of(Written::OneOf(all)) => all.len(),
        _ => 0,
    }
}
