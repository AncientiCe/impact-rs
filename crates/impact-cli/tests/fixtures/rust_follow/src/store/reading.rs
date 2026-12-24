use super::Store;
use crate::row::Row;

impl Store {
    pub fn first(&self) -> Option<&Row> {
        self.rows.first()
    }

    pub fn owned(&self) -> bool {
        self.first().is_some()
    }
}
