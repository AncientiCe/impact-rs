pub struct Body;

impl Body {
    pub fn empty() -> Self {
        Body
    }

    pub fn matches(&self, other: &str) -> bool {
        other.is_empty()
    }
}

pub fn count(text: &str) -> usize {
    text.trim().matches('a').count()
}
