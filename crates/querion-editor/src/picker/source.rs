/// Where a kind's items come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Given once, ranked by the query.
    Static,
    /// Appended in chunks, ranked by the query.
    Streamed,
}
