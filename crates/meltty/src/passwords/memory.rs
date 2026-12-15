//! A password store in memory: for tests and scripted runs (see
//! [`super::TEST_STORE_ENV`]). Nothing outlives the process.

use std::collections::BTreeMap;

use zeroize::Zeroizing;

use super::{PasswordStore, Secret, StoreError, clean_accounts, valid_account};

/// Accounts and passwords in a map; the passwords are wiped when
/// replaced, deleted or dropped.
#[derive(Debug, Default)]
pub struct MemoryStore {
    entries: BTreeMap<String, Secret>,
    /// Fail every call with this (tests of error paths).
    failing: Option<String>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> MemoryStore {
        MemoryStore::default()
    }

    /// The store [`super::TEST_STORE_ENV`] describes: `memory`, or
    /// `memory:ACCOUNT,ACCOUNT…` with the password `secret-ACCOUNT` each.
    pub fn from_spec(spec: &str) -> Option<MemoryStore> {
        let mut store = MemoryStore::new();
        let accounts = match spec.split_once(':') {
            None if spec == "memory" => "",
            Some(("memory", accounts)) => accounts,
            _ => return None,
        };
        for account in accounts.split(',').map(str::trim) {
            if valid_account(account) {
                let password = Zeroizing::new(format!("secret-{account}"));
                store.entries.insert(account.to_owned(), password);
            }
        }
        Some(store)
    }

    /// Make every call fail with `message` (`None`: work again).
    pub fn set_failing(&mut self, message: Option<&str>) {
        self.failing = message.map(str::to_owned);
    }

    fn check(&self) -> Result<(), StoreError> {
        match &self.failing {
            Some(message) => Err(StoreError(message.clone())),
            None => Ok(()),
        }
    }
}

impl PasswordStore for MemoryStore {
    fn name(&self) -> &'static str {
        "test store"
    }

    fn accounts(&mut self) -> Result<Vec<String>, StoreError> {
        self.check()?;
        Ok(clean_accounts(self.entries.keys().cloned()))
    }

    fn password(&mut self, account: &str) -> Result<Secret, StoreError> {
        self.check()?;
        match self.entries.get(account) {
            Some(password) => Ok(password.clone()),
            None => Err(StoreError(format!("{account} is not in the store"))),
        }
    }

    fn save(&mut self, account: &str, password: &str) -> Result<(), StoreError> {
        self.check()?;
        self.entries
            .insert(account.to_owned(), Zeroizing::new(password.to_owned()));
        Ok(())
    }

    fn delete(&mut self, account: &str) -> Result<(), StoreError> {
        self.check()?;
        self.entries.remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_replaces_and_forgets() {
        let mut store = MemoryStore::new();
        assert_eq!(store.accounts().unwrap(), Vec::<String>::new());
        store.save("bob", "one").unwrap();
        store.save("alice", "two").unwrap();
        store.save("bob", "three").unwrap();
        assert_eq!(store.accounts().unwrap(), ["alice", "bob"]);
        assert_eq!(*store.password("bob").unwrap(), "three");
        store.delete("bob").unwrap();
        store.delete("nobody").unwrap();
        assert_eq!(store.accounts().unwrap(), ["alice"]);
        assert!(store.password("bob").is_err());
    }

    #[test]
    fn specs_seed_accounts() {
        assert!(MemoryStore::from_spec("memory").unwrap().entries.is_empty());
        let mut store = MemoryStore::from_spec("memory:db, web ,,\u{7}").unwrap();
        assert_eq!(store.accounts().unwrap(), ["db", "web"]);
        assert_eq!(*store.password("web").unwrap(), "secret-web");
        assert!(MemoryStore::from_spec("keychain").is_none());
        assert!(MemoryStore::from_spec("memoryx:a").is_none());
    }

    #[test]
    fn failing_stores_fail_every_call() {
        let mut store = MemoryStore::from_spec("memory:a").unwrap();
        store.set_failing(Some("locked"));
        assert_eq!(store.accounts(), Err(StoreError("locked".into())));
        assert!(store.save("b", "c").is_err());
        store.set_failing(None);
        assert_eq!(store.accounts().unwrap(), ["a"]);
    }
}
