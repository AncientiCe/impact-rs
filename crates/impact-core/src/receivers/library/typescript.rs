//! TypeScript's own library.

use super::{Library, Type};

pub(super) struct TypeScript;

impl Library for TypeScript {
    fn member(&self, _of: &Type, _name: &str, _is_called: bool) -> Type {
        Type::Unknown
    }

    fn element(&self, _of: &Type) -> Type {
        Type::Unknown
    }

    fn index(&self, of: &Type) -> Type {
        self.element(of)
    }

    fn target(&self, of: &Type) -> Type {
        of.clone()
    }

    fn handed_on(&self, _of: &Type, _name: &str, _parameter: usize, _count: usize) -> Type {
        Type::Unknown
    }
}
