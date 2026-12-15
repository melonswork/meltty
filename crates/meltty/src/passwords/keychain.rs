//! The macOS Keychain as the password store: generic passwords with the
//! service `meltty` and the account name as the account.
//!
//! The first time a build of meltty reads a password, macOS may ask
//! whether it may (the call waits for the answer). Listing reads only the
//! account names.

use security_framework::base::Error;
use security_framework::item::{ItemClass, ItemSearchOptions, Limit, SearchResult};
use security_framework::passwords;

use super::{MAX_ACCOUNTS, PasswordStore, SERVICE, Secret, StoreError, clean_accounts};

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// The user's Keychain.
#[derive(Debug)]
pub struct Keychain;

fn error(what: &str, e: Error) -> StoreError {
    StoreError(format!("Keychain: {what}: {e}"))
}

impl PasswordStore for Keychain {
    fn name(&self) -> &'static str {
        "Keychain"
    }

    fn accounts(&mut self) -> Result<Vec<String>, StoreError> {
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(SERVICE)
            .load_attributes(true)
            .limit(Limit::Max(MAX_ACCOUNTS as i64))
            .search();
        let found = match found {
            Ok(found) => found,
            Err(e) if e.code() == NOT_FOUND => return Ok(Vec::new()),
            Err(e) => return Err(error("listing the accounts", e)),
        };
        let names = found
            .iter()
            .filter_map(SearchResult::simplify_dict)
            .filter_map(|mut attributes| attributes.remove("acct"));
        Ok(clean_accounts(names))
    }

    fn password(&mut self, account: &str) -> Result<Secret, StoreError> {
        match passwords::get_generic_password(SERVICE, account) {
            Ok(bytes) => super::password_text(bytes),
            Err(e) => Err(error("reading the password", e)),
        }
    }

    fn save(&mut self, account: &str, password: &str) -> Result<(), StoreError> {
        passwords::set_generic_password(SERVICE, account, password.as_bytes())
            .map_err(|e| error("saving the password", e))
    }

    fn delete(&mut self, account: &str) -> Result<(), StoreError> {
        match passwords::delete_generic_password(SERVICE, account) {
            Err(e) if e.code() != NOT_FOUND => Err(error("deleting the password", e)),
            _ => Ok(()),
        }
    }
}
