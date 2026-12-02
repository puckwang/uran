//! 共用錯誤型別：訊息即是給使用者看的說明。

use std::fmt;

#[derive(Debug, PartialEq, Eq)]
pub struct Error(pub String);

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// 帶上下文的 I/O 錯誤。
    pub fn io(context: impl fmt::Display, err: std::io::Error) -> Self {
        Self(format!("{context}: {err}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}
