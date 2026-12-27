//! What a database asks of whoever stores its rows.

/// The tables. A row is a whole number as key, and bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Table {
    /// Full blocks: the series, and the time of the block's last reading.
    Block,
    /// What is not in a block yet: a row for each source.
    Open,
    /// The summaries of a day: the series, the step and the day.
    Summary,
    /// One row: which days are closed, and what was deleted.
    Meta,
}

/// Rows in the order of their keys. The first write after a commit opens
/// a transaction, and a store that is dropped with one open keeps
/// nothing of it.
pub trait Store {
    /// What can go wrong.
    type Error;

    /// Puts a row, also over one that is there.
    ///
    /// # Errors
    ///
    /// If the row cannot be written.
    fn put(&mut self, table: Table, key: i64, value: &[u8]) -> Result<(), Self::Error>;

    /// Deletes the rows from `from` to `to`, both taken in, and says how
    /// many there were.
    ///
    /// # Errors
    ///
    /// If they cannot be deleted.
    fn delete(&mut self, table: Table, from: i64, to: i64) -> Result<usize, Self::Error>;

    /// Gives the rows from `from` to `to`, both taken in, in the order of
    /// their keys, until `each` says `false`. The writes of the open
    /// transaction are seen.
    ///
    /// # Errors
    ///
    /// If the rows cannot be read.
    fn scan(
        &self,
        table: Table,
        from: i64,
        to: i64,
        each: &mut dyn FnMut(i64, &[u8]) -> bool,
    ) -> Result<(), Self::Error>;

    /// Ends the transaction. What it wrote is durable when this returns.
    ///
    /// # Errors
    ///
    /// If it cannot be made durable.
    fn commit(&mut self) -> Result<(), Self::Error>;
}
