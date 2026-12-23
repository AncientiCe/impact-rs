use crate::target;

/// Calls `Target::shared` on an element of a list, whose type this file never states: to
/// the linker it could be `Decoy::shared` just as well, so it resolves to both with
/// `Confidence::Heuristic`.
pub fn call_ambiguous() -> bool {
    crate::REGISTRY[0].shared()
}

/// Calls `target::unique_target`, whose short name has exactly one candidate anywhere in
/// the project — resolves with `Confidence::Exact`.
pub fn call_precise() -> bool {
    target::unique_target()
}
