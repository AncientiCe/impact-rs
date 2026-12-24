use std::fmt;

#[derive(Debug, Clone, Default)]
pub struct Row {
    pub id: u32,
}

impl Row {
    pub fn new(id: u32) -> Self {
        Self { id }
    }

    pub fn scan(&self) -> bool {
        self.id > 0
    }

    pub fn next(self) -> Result<Row, Broken> {
        Ok(self)
    }
}

/// Has a `scan` as well, which nothing in `uses` calls.
pub struct Other;

impl Other {
    pub fn scan(&self) -> bool {
        false
    }

    pub fn len(&self) -> usize {
        0
    }
}

#[derive(Debug)]
pub struct Broken;

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("broken")
    }
}

pub type Rows = Vec<Row>;
pub type Outcome<T> = std::result::Result<T, Broken>;
