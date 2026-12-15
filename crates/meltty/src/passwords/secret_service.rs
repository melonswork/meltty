//! The Secret Service (GNOME Keyring, KWallet, KeePassXC) as the password
//! store on Linux: items in the default collection with the attributes
//! `application=meltty` and `account=NAME`.
//!
//! Each call connects to the session bus anew. Unlocking a locked
//! collection shows the service's own prompt, and the call waits for it.

use std::collections::HashMap;

use secret_service::EncryptionType;
use secret_service::blocking::{Collection, SecretService as Service};

use super::{MAX_ACCOUNTS, PasswordStore, SERVICE, Secret, StoreError, clean_accounts};

/// The attribute naming the account.
const ACCOUNT: &str = "account";

/// The attribute naming the program.
const APPLICATION: &str = "application";

/// The user's Secret Service.
#[derive(Debug)]
pub struct SecretService;

fn error(what: &str, e: secret_service::Error) -> StoreError {
    StoreError(format!("Secret Service: {what}: {e}"))
}

/// Run `f` on the unlocked default collection.
fn with_collection<R>(
    what: &str,
    f: impl FnOnce(&Collection<'_>) -> Result<R, secret_service::Error>,
) -> Result<R, StoreError> {
    let service = Service::connect(EncryptionType::Dh).map_err(|e| error(what, e))?;
    let collection = service
        .get_default_collection()
        .map_err(|e| error(what, e))?;
    collection.ensure_unlocked().map_err(|e| error(what, e))?;
    f(&collection).map_err(|e| error(what, e))
}

impl PasswordStore for SecretService {
    fn name(&self) -> &'static str {
        "Secret Service"
    }

    fn accounts(&mut self) -> Result<Vec<String>, StoreError> {
        let names = with_collection("listing the accounts", |collection| {
            let items = collection.search_items(HashMap::from([(APPLICATION, SERVICE)]))?;
            let mut names = Vec::new();
            for item in items.iter().take(MAX_ACCOUNTS) {
                if let Some(name) = item.get_attributes()?.remove(ACCOUNT) {
                    names.push(name);
                }
            }
            Ok(names)
        })?;
        Ok(clean_accounts(names))
    }

    fn password(&mut self, account: &str) -> Result<Secret, StoreError> {
        let bytes = with_collection("reading the password", |collection| {
            let items = collection
                .search_items(HashMap::from([(APPLICATION, SERVICE), (ACCOUNT, account)]))?;
            match items.first() {
                Some(item) => {
                    item.ensure_unlocked()?;
                    item.get_secret().map(Some)
                }
                None => Ok(None),
            }
        })?;
        match bytes {
            Some(bytes) => super::password_text(bytes),
            None => Err(StoreError(format!(
                "{account} is not in the Secret Service"
            ))),
        }
    }

    fn save(&mut self, account: &str, password: &str) -> Result<(), StoreError> {
        with_collection("saving the password", |collection| {
            let label = format!("meltty: {account}");
            let attributes = HashMap::from([(APPLICATION, SERVICE), (ACCOUNT, account)]);
            collection.create_item(&label, attributes, password.as_bytes(), true, "text/plain")?;
            Ok(())
        })
    }

    fn delete(&mut self, account: &str) -> Result<(), StoreError> {
        with_collection("deleting the password", |collection| {
            let items = collection
                .search_items(HashMap::from([(APPLICATION, SERVICE), (ACCOUNT, account)]))?;
            for item in &items {
                item.delete()?;
            }
            Ok(())
        })
    }
}
