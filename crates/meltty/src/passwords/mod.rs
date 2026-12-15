//! The password manager's store: accounts and their passwords in the
//! system's secret store, behind [`PasswordStore`].
//!
//! - macOS: Keychain generic passwords with the service `meltty`
//!   ([`keychain`]).
//! - Linux: the Secret Service (GNOME Keyring, KWallet, KeePassXC) with
//!   the attribute `application=meltty` ([`secret_service`]).
//! - Tests and scripted runs: [`MemoryStore`], chosen with
//!   [`TEST_STORE_ENV`] in debug builds, so they never touch the user's
//!   real store (an unsigned build reading the Keychain asks for access).
//!
//! Passwords are [`Secret`]s, wiped when dropped, and never logged.

#[cfg(target_os = "macos")]
mod keychain;
mod memory;
pub mod picker;
#[cfg(target_os = "linux")]
mod secret_service;
pub mod worker;

use std::fmt;

use zeroize::Zeroizing;

pub use memory::MemoryStore;

/// A password: wiped when dropped.
pub type Secret = Zeroizing<String>;

/// Environment variable choosing the in-memory store, for tests and
/// scripted runs only: `memory` (empty) or `memory:ACCOUNT,ACCOUNT…`
/// (with the password `secret-ACCOUNT` each). Nothing is kept after
/// meltty quits. Release builds ignore it (see [`test_store_spec`]).
pub const TEST_STORE_ENV: &str = "MELTTY_TEST_PASSWORD_STORE";

/// Name of the Keychain service and value of the Secret Service
/// `application` attribute of meltty's entries.
pub const SERVICE: &str = "meltty";

/// Longest account name, in bytes.
pub const MAX_ACCOUNT: usize = 256;

/// Longest password, in bytes.
pub const MAX_PASSWORD: usize = 1024;

/// Most accounts listed.
pub const MAX_ACCOUNTS: usize = 1000;

/// A store failed: what to show the user (never a password).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError(pub String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

/// Where the password manager keeps accounts and passwords. Calls may
/// block while the system asks the user for access, so they run on a
/// thread of their own (see [`worker`]).
pub trait PasswordStore: Send {
    /// What the store is called in messages ("Keychain").
    fn name(&self) -> &'static str;

    /// The account names, as stored (see [`clean_accounts`]).
    fn accounts(&mut self) -> Result<Vec<String>, StoreError>;

    /// The password of `account`.
    fn password(&mut self, account: &str) -> Result<Secret, StoreError>;

    /// Store `password` for `account`, replacing the one it had.
    fn save(&mut self, account: &str, password: &str) -> Result<(), StoreError>;

    /// Forget `account` (nothing happens if it is not there).
    fn delete(&mut self, account: &str) -> Result<(), StoreError>;
}

/// The store to use: the test store when [`TEST_STORE_ENV`] is set in a
/// debug build, none in scripted runs (`background`) without it, else the
/// system's.
pub fn open_store(background: bool) -> Box<dyn PasswordStore> {
    let spec = std::env::var(TEST_STORE_ENV).ok();
    match test_store_spec(spec, cfg!(debug_assertions)) {
        Some(spec) => match MemoryStore::from_spec(&spec) {
            Some(store) => Box::new(store),
            None => Box::new(Unavailable(format!(
                "{TEST_STORE_ENV} must be `memory` or `memory:ACCOUNT,…`"
            ))),
        },
        None if background => Box::new(Unavailable(format!(
            "no store in scripted runs ({TEST_STORE_ENV})"
        ))),
        None => system_store(),
    }
}

/// The test store [`TEST_STORE_ENV`] asks for (its value `spec`), in a
/// `debug` build only: a release build always uses the system's store,
/// whatever the environment says, as a store whose passwords anyone can
/// guess must never stand in for it unnoticed.
fn test_store_spec(spec: Option<String>, debug: bool) -> Option<String> {
    let spec = spec.filter(|s| !s.is_empty())?;
    if !debug {
        log::warn!("{TEST_STORE_ENV} is ignored: it is for tests, in debug builds");
        return None;
    }
    Some(spec)
}

#[cfg(target_os = "macos")]
fn system_store() -> Box<dyn PasswordStore> {
    Box::new(keychain::Keychain)
}

#[cfg(target_os = "linux")]
fn system_store() -> Box<dyn PasswordStore> {
    Box::new(secret_service::SecretService)
}

/// A store that cannot be used, and why.
#[derive(Debug)]
pub struct Unavailable(pub String);

impl PasswordStore for Unavailable {
    fn name(&self) -> &'static str {
        "no store"
    }

    fn accounts(&mut self) -> Result<Vec<String>, StoreError> {
        Err(StoreError(self.0.clone()))
    }

    fn password(&mut self, _: &str) -> Result<Secret, StoreError> {
        Err(StoreError(self.0.clone()))
    }

    fn save(&mut self, _: &str, _: &str) -> Result<(), StoreError> {
        Err(StoreError(self.0.clone()))
    }

    fn delete(&mut self, _: &str) -> Result<(), StoreError> {
        Err(StoreError(self.0.clone()))
    }
}

/// Whether `name` can be an account: not blank, at most [`MAX_ACCOUNT`]
/// bytes, no control characters (it is drawn as text).
pub fn valid_account(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= MAX_ACCOUNT && !name.chars().any(char::is_control)
}

/// Whether `password` can be sent as typed text: not empty, at most
/// [`MAX_PASSWORD`] bytes and no control characters (a newline would
/// press Enter halfway, an Esc start a sequence).
pub fn valid_password(password: &str) -> bool {
    !password.is_empty()
        && password.len() <= MAX_PASSWORD
        && !password.chars().any(char::is_control)
}

/// Accounts as listed: valid names only (other programs can add
/// entries), sorted without regard to case, without duplicates, at most
/// [`MAX_ACCOUNTS`].
pub fn clean_accounts(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut names: Vec<String> = names
        .into_iter()
        .filter(|n| valid_account(n))
        .take(MAX_ACCOUNTS * 2)
        .collect();
    names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
    names.dedup();
    names.truncate(MAX_ACCOUNTS);
    names
}

/// A password read from a store as bytes: text, at most
/// [`MAX_PASSWORD`] bytes. The bytes are wiped either way.
pub fn password_text(bytes: Vec<u8>) -> Result<Secret, StoreError> {
    let bytes = Zeroizing::new(bytes);
    if bytes.len() > MAX_PASSWORD {
        return Err(StoreError("the password is too long".into()));
    }
    match std::str::from_utf8(&bytes) {
        Ok(text) => Ok(Zeroizing::new(text.to_owned())),
        Err(_) => Err(StoreError("the password is not text".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names_are_checked() {
        assert!(valid_account("alice@example.com"));
        assert!(valid_account("root on db-1"));
        assert!(!valid_account(""));
        assert!(!valid_account("  "));
        assert!(!valid_account("a\nb"));
        assert!(!valid_account("\u{1b}[31m"));
        assert!(valid_account(&"x".repeat(MAX_ACCOUNT)));
        assert!(!valid_account(&"x".repeat(MAX_ACCOUNT + 1)));
    }

    #[test]
    fn passwords_must_be_typeable() {
        assert!(valid_password("hunter2"));
        assert!(valid_password("pässwörd with spaces"));
        assert!(!valid_password(""));
        assert!(!valid_password("one\rtwo"));
        assert!(!valid_password("tab\there"));
        assert!(!valid_password(&"x".repeat(MAX_PASSWORD + 1)));
    }

    #[test]
    fn listed_accounts_are_sorted_and_cleaned() {
        let names = ["bob", "Alice", "", "a\u{7}", "alice", "bob"].map(String::from);
        assert_eq!(clean_accounts(names), ["Alice", "alice", "bob"]);
        let many = (0..MAX_ACCOUNTS + 10).map(|i| format!("{i:05}"));
        assert_eq!(clean_accounts(many).len(), MAX_ACCOUNTS);
    }

    #[test]
    fn stored_bytes_must_be_text() {
        assert_eq!(*password_text(b"secret".to_vec()).unwrap(), "secret");
        assert!(password_text(vec![0xff, 0xfe]).is_err());
        assert!(password_text(vec![b'x'; MAX_PASSWORD + 1]).is_err());
    }

    #[test]
    fn only_debug_builds_take_the_test_store() {
        let spec = || Some("memory:a".to_owned());
        assert_eq!(test_store_spec(spec(), true), spec());
        assert_eq!(test_store_spec(spec(), false), None);
        assert_eq!(test_store_spec(Some(String::new()), true), None);
        assert_eq!(test_store_spec(None, true), None);
    }

    #[test]
    fn unavailable_stores_say_why() {
        let mut store = Unavailable("no store here".into());
        assert_eq!(store.accounts(), Err(StoreError("no store here".into())));
        assert!(store.password("a").is_err());
        assert!(store.save("a", "b").is_err());
        assert!(store.delete("a").is_err());
    }
}
