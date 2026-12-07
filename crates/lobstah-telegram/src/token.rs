//! The token: read once from a file, held in a type that cannot print itself.

use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const READ_LIMIT: u64 = 1024;
const MIN_SECRET: usize = 35;

/// The bot token. It has no `Debug`, no `Display` and no `Clone`. These doc tests prove it at compile time.
///
/// ```compile_fail
/// fn needs<T: std::fmt::Debug>() {}
/// needs::<lobstah_telegram::Token>();
/// ```
///
/// ```compile_fail
/// fn needs<T: std::fmt::Display>() {}
/// needs::<lobstah_telegram::Token>();
/// ```
///
/// ```compile_fail
/// fn needs<T: Clone>() {}
/// needs::<lobstah_telegram::Token>();
/// ```
pub struct Token(String);

/// Why a token file is refused. It holds the path and the octal mode, never the content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenError {
    Missing(PathBuf),
    Symlink(PathBuf),
    NotRegular(PathBuf),
    NotOwned(PathBuf),
    Mode { path: PathBuf, mode: u32 },
    Unreadable(PathBuf),
    Empty(PathBuf),
    Malformed(PathBuf),
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(p) => write!(f, "token file {} does not exist", p.display()),
            Self::Symlink(p) => write!(f, "token file {} is a symlink", p.display()),
            Self::NotRegular(p) => write!(f, "token file {} is not a regular file", p.display()),
            Self::NotOwned(p) => write!(f, "token file {} is not owned by you", p.display()),
            Self::Mode { path, mode } => {
                write!(f, "token file {} has mode {mode:04o}, it must be 0600", path.display())
            }
            Self::Unreadable(p) => write!(f, "token file {} cannot be read", p.display()),
            Self::Empty(p) => write!(f, "token file {} is empty", p.display()),
            Self::Malformed(p) => write!(f, "token file {} does not hold a bot token", p.display()),
        }
    }
}

impl std::error::Error for TokenError {}

/// The shape `<digits>:<35 or more URL-safe characters>`.
fn shaped(text: &str) -> bool {
    let Some((id, secret)) = text.split_once(':') else { return false };
    !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && secret.len() >= MIN_SECRET
        && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Token {
    /// The one crate-private way to read the text. The URL builder and the leak check use it.
    pub(crate) fn with_text<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        f(&self.0)
    }

    /// Checks typed text like a file's content. A bad value is an error that never prints it.
    ///
    /// # Errors
    ///
    /// Fails when the text is empty or not shaped like a bot token.
    pub fn from_typed(raw: &str) -> Result<Self, TokenError> {
        Self::parse(raw, Path::new("(typed token)"))
    }

    /// Checks the text. A bad value is an error that does not print it.
    fn parse(raw: &str, path: &Path) -> Result<Self, TokenError> {
        let text = raw.trim_end_matches(['\n', '\r']);
        if text.is_empty() {
            return Err(TokenError::Empty(path.to_path_buf()));
        }
        if shaped(text) { Ok(Self(text.to_owned())) } else { Err(TokenError::Malformed(path.to_path_buf())) }
    }
}

fn check_meta(meta: &Metadata, path: &Path, uid: u32) -> Result<(), TokenError> {
    if !meta.is_file() {
        return Err(TokenError::NotRegular(path.to_path_buf()));
    }
    if meta.uid() != uid {
        return Err(TokenError::NotOwned(path.to_path_buf()));
    }
    let mode = meta.mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(TokenError::Mode { path: path.to_path_buf(), mode });
    }
    Ok(())
}

/// Checks the file before and after the open, then reads and checks the token. `uid` is the user's id.
///
/// # Errors
///
/// Fails when the file is missing, a symlink, not a regular file, not owned by `uid`, has group or other
/// bits, cannot be read, is empty, or does not hold a token of the right shape.
pub fn load_token(path: &Path, uid: u32) -> Result<Token, TokenError> {
    let unreadable = || TokenError::Unreadable(path.to_path_buf());
    let meta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { TokenError::Missing(path.to_path_buf()) } else { unreadable() }
    })?;
    if meta.file_type().is_symlink() {
        return Err(TokenError::Symlink(path.to_path_buf()));
    }
    check_meta(&meta, path, uid)?;
    let file = File::open(path).map_err(|_| unreadable())?;
    check_meta(&file.metadata().map_err(|_| unreadable())?, path, uid)?;
    let mut raw = Vec::new(); // no-mut: read_to_end needs &mut
    file.take(READ_LIMIT).read_to_end(&mut raw).map_err(|_| unreadable())?;
    let text = String::from_utf8(raw).map_err(|_| TokenError::Malformed(path.to_path_buf()))?;
    Token::parse(&text, path)
}
