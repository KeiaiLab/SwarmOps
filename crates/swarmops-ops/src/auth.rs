//! The user's logins: what `auth login`, `auth status` and `auth logout` do, on the one
//! user-level file that keeps a token per host ([`file()`]); the credential a call to a git
//! remote goes with (`lookup`), which is where a login's token is used; and the answer
//! `auth git-credential` gives a git that asks for one (`helper`); and a forge remote's token,
//! by reference to a variable or a file (`reference`), which a login never stands in for.

mod file;
mod helper;
mod lookup;
mod reference;

pub use file::{AUTH_FILE_ENV, Provider, Source, can_keep, file, login, logout, status};
pub use helper::{HelperAnswer, MAX_REQUEST_BYTES, git_credential};
pub(crate) use lookup::{credential, process_env};
pub use reference::{Token, TokenRef};
pub(crate) use reference::{check_token_file_path, token_unset};
