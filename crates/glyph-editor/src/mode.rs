#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Mode {
    #[default]
    Normal,
    /// Normal mode where motions extend each range instead of moving it.
    Select,
    Insert,
}
