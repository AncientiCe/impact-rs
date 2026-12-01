pub(super) struct Engine;

impl Engine {
    pub(super) fn new() -> Self {
        Engine
    }

    pub(super) fn search(&self, text: &str) -> String {
        text.to_string()
    }
}
