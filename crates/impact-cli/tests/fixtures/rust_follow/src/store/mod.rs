use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Arc, Mutex};

use crate::row::{Outcome, Row, Rows};

mod reading;

pub struct Store {
    pub rows: Rows,
    pub by_name: HashMap<String, Row>,
    pub last: Option<Arc<Row>>,
    pub current: Mutex<Row>,
    pub check: fn(u32) -> Row,
}

impl Store {
    pub async fn load(&self) -> Outcome<Row> {
        Ok(Row::new(1))
    }

    pub fn each(&self, visit: impl Fn(&Row, u32)) {
        for row in &self.rows {
            visit(row, 1);
        }
    }

    pub fn with<F>(&self, change: F)
    where
        F: FnOnce(&Row),
    {
        change(&self.rows[0])
    }
}

pub struct Holder<T> {
    pub held: T,
}

impl<T> Holder<T> {
    pub fn get(&self) -> &T {
        &self.held
    }
}

/// Everything a `Row` can do.
pub struct Guard {
    row: Row,
}

impl Deref for Guard {
    type Target = Row;

    fn deref(&self) -> &Row {
        &self.row
    }
}

pub struct Cursor {
    rows: Rows,
}

impl Iterator for Cursor {
    type Item = Row;

    fn next(&mut self) -> Option<Self::Item> {
        self.rows.pop()
    }
}
