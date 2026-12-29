//! Compile errors with a source position.

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pos {
    pub file: u32,
    pub line: u32,
    pub col: u32,
}

impl Pos {
    /// File and line packed into one number for runtime error messages.
    pub fn at(self) -> u32 {
        self.file * 1_000_000 + self.line
    }
}

#[derive(Debug)]
pub struct Error {
    pub pos: Pos,
    pub msg: String,
}

pub type Res<T> = Result<T, Error>;

pub fn err<T>(pos: Pos, msg: impl Into<String>) -> Res<T> {
    Err(Error { pos, msg: msg.into() })
}
