//! What a language's own library does with the types it is given, for the languages with
//! imports (see `followed`). One module for each language.

use super::Type;

mod python;
mod rust;
mod typescript;

/// `Type::Unknown` always means that nothing is known, so that a call on what comes out can
/// still be one of the project's.
pub(crate) trait Library {
    /// What the member `name` of a value of this type is, or gives when it is called. The
    /// project declares no such member.
    fn member(&self, of: &Type, name: &str, is_called: bool) -> Type;

    /// What a loop over it goes through.
    fn element(&self, of: &Type) -> Type;

    /// `of[0]`
    fn index(&self, of: &Type) -> Type;

    /// What it points to, or itself if it is no pointer.
    fn target(&self, of: &Type) -> Type;

    /// What the function `name` of `of` hands the closure it is given, which names `count`
    /// parameters, as this one of them.
    fn handed_on(&self, of: &Type, name: &str, parameter: usize, count: usize) -> Type;
}

/// The library of a language, if types are followed through its imports.
pub(crate) fn of_language(language: &str) -> Option<&'static dyn Library> {
    match language {
        "python" => Some(&python::Python),
        "rust" => Some(&rust::Rust),
        "typescript" => Some(&typescript::TypeScript),
        _ => None,
    }
}
