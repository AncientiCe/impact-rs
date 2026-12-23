use crate::REGISTRY;

/// Calls `Target::shared` on an element of a list, whose type this file never states: to
/// the linker it could be `Decoy::shared` just as well, so it resolves to both with
/// `Confidence::Heuristic`, making this the fixture's one weak (ambiguous) hop.
pub fn call_ambiguous() -> bool {
    REGISTRY[0].shared()
}
