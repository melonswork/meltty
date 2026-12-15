//! The password store on a thread of its own.
//!
//! Store calls can wait for the system: the Keychain asking whether
//! meltty may read a password, the Secret Service's unlock prompt, D-Bus
//! round trips. Run on the event loop's thread they would stop every
//! window from drawing meanwhile. So the picker asks for what it needs
//! ([`Request`]), the store's thread runs it and the answer ([`Reply`])
//! comes back to the event loop, which hands it to the picker that asked
//! (by its ticket). One request runs at a time, in the order asked.
//!
//! Passwords travel as [`Secret`]s, wiped wherever they are dropped: also
//! a reply for a picker that closed meanwhile.

use std::fmt;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;

use super::{PasswordStore, Secret, StoreError};

/// Which picker a request comes from, and its reply goes to.
pub type Ticket = u64;

/// Where replies go: the event loop, in the application.
pub type Sink = Arc<dyn Fn(Ticket, Reply) + Send + Sync>;

/// What a picker asks of the store, run in one go on the store's thread.
pub enum Request {
    /// The account names.
    Accounts,
    /// `account`'s password, to type it (then Enter if `enter`).
    Password {
        /// The account.
        account: String,
        /// Press Enter after it.
        enter: bool,
    },
    /// Store a password for `account`, then list the accounts again.
    Save {
        /// The account's name, possibly new.
        account: String,
        /// The password; `None` keeps the one `renamed_from` has.
        password: Option<Secret>,
        /// The account's old name when it is renamed: deleted once the
        /// new one is saved.
        renamed_from: Option<String>,
    },
    /// Delete `account`, then list the accounts again.
    Delete {
        /// The account.
        account: String,
    },
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the password.
        match self {
            Request::Accounts => f.write_str("Accounts"),
            Request::Password { account, enter } => f
                .debug_struct("Password")
                .field("account", account)
                .field("enter", enter)
                .finish(),
            Request::Save {
                account,
                renamed_from,
                ..
            } => f
                .debug_struct("Save")
                .field("account", account)
                .field("renamed_from", renamed_from)
                .finish_non_exhaustive(),
            Request::Delete { account } => {
                f.debug_struct("Delete").field("account", account).finish()
            }
        }
    }
}

/// The accounts listed, or why not.
pub type Accounts = Result<Vec<String>, StoreError>;

/// What the store made of a [`Request`].
pub enum Reply {
    /// [`Request::Accounts`].
    Accounts(Accounts),
    /// [`Request::Password`].
    Password {
        /// The account.
        account: String,
        /// Press Enter after it.
        enter: bool,
        /// Its password.
        result: Result<Secret, StoreError>,
    },
    /// [`Request::Save`]: what to say (a rename whose old name could not
    /// be deleted says so) and the accounts listed again, or why it was
    /// not saved.
    Saved {
        /// The account saved.
        account: String,
        /// The message and the accounts.
        result: Result<(String, Accounts), StoreError>,
    },
    /// [`Request::Delete`]: the accounts listed again, or why it was not
    /// deleted.
    Deleted {
        /// The account deleted.
        account: String,
        /// The accounts.
        result: Result<Accounts, StoreError>,
    },
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the password.
        match self {
            Reply::Accounts(accounts) => f.debug_tuple("Accounts").field(accounts).finish(),
            Reply::Password {
                account, result, ..
            } => f
                .debug_struct("Password")
                .field("account", account)
                .field("ok", &result.is_ok())
                .finish_non_exhaustive(),
            Reply::Saved { account, result } => f
                .debug_struct("Saved")
                .field("account", account)
                .field("ok", &result.is_ok())
                .finish(),
            Reply::Deleted { account, result } => f
                .debug_struct("Deleted")
                .field("account", account)
                .field("ok", &result.is_ok())
                .finish(),
        }
    }
}

impl Request {
    /// Run it against `store` (on the store's thread; in tests directly).
    pub fn run(self, store: &mut dyn PasswordStore) -> Reply {
        match self {
            Request::Accounts => Reply::Accounts(store.accounts()),
            Request::Password { account, enter } => {
                let result = store.password(&account);
                Reply::Password {
                    account,
                    enter,
                    result,
                }
            }
            Request::Save {
                account,
                password,
                renamed_from,
            } => {
                let result = save(store, &account, password, renamed_from.as_deref());
                Reply::Saved { account, result }
            }
            Request::Delete { account } => {
                let result = store.delete(&account).map(|()| store.accounts());
                Reply::Deleted { account, result }
            }
        }
    }

    /// The reply when the store could not run it at all.
    pub fn fail(self, error: StoreError) -> Reply {
        match self {
            Request::Accounts => Reply::Accounts(Err(error)),
            Request::Password { account, enter } => Reply::Password {
                account,
                enter,
                result: Err(error),
            },
            Request::Save { account, .. } => Reply::Saved {
                account,
                result: Err(error),
            },
            Request::Delete { account } => Reply::Deleted {
                account,
                result: Err(error),
            },
        }
    }
}

/// Save `password` (else the one `renamed_from` has) for `account`, then
/// delete `renamed_from` and list the accounts.
fn save(
    store: &mut dyn PasswordStore,
    account: &str,
    password: Option<Secret>,
    renamed_from: Option<&str>,
) -> Result<(String, Accounts), StoreError> {
    let password = match (password, renamed_from) {
        (Some(password), _) => password,
        (None, Some(old)) => store.password(old)?,
        (None, None) => return Err(StoreError("Type the password".into())),
    };
    store.save(account, &password)?;
    let mut message = format!("Saved {account}");
    if let Some(old) = renamed_from
        && let Err(e) = store.delete(old)
    {
        message = e.0;
    }
    Ok((message, store.accounts()))
}

/// A request and whom to answer.
struct Job {
    ticket: Ticket,
    request: Request,
}

/// The store's thread: runs requests one after another and sends each
/// reply to the sink.
pub struct StoreWorker {
    name: &'static str,
    jobs: Sender<Job>,
    sink: Sink,
}

impl fmt::Debug for StoreWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoreWorker")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl StoreWorker {
    /// Move `store` to a thread of its own, answering to `sink`.
    pub fn spawn(mut store: Box<dyn PasswordStore>, sink: Sink) -> StoreWorker {
        let name = store.name();
        let (jobs, rx) = mpsc::channel::<Job>();
        let answer = Arc::clone(&sink);
        let spawned = thread::Builder::new()
            .name("meltty-passwords".into())
            .spawn(move || {
                for job in rx {
                    let reply = job.request.run(&mut *store);
                    answer(job.ticket, reply);
                }
            });
        if let Err(e) = spawned {
            // The receiver is gone with the closure: every request fails.
            log::error!("password store: cannot start its thread: {e}");
        }
        StoreWorker { name, jobs, sink }
    }

    /// What the store is called in messages.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Run `request` for picker `ticket`; the reply comes to the sink.
    /// Never waits.
    pub fn ask(&self, ticket: Ticket, request: Request) {
        if let Err(mpsc::SendError(job)) = self.jobs.send(Job { ticket, request }) {
            let error = StoreError(format!("the {} is not available", self.name));
            (self.sink)(job.ticket, job.request.fail(error));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use super::*;
    use crate::passwords::MemoryStore;

    /// A store whose calls wait until the test lets them go.
    struct Gate {
        store: MemoryStore,
        open: Receiver<()>,
    }

    impl PasswordStore for Gate {
        fn name(&self) -> &'static str {
            "gate"
        }

        fn accounts(&mut self) -> Result<Vec<String>, StoreError> {
            let _ = self.open.recv();
            self.store.accounts()
        }

        fn password(&mut self, account: &str) -> Result<Secret, StoreError> {
            let _ = self.open.recv();
            self.store.password(account)
        }

        fn save(&mut self, account: &str, password: &str) -> Result<(), StoreError> {
            self.store.save(account, password)
        }

        fn delete(&mut self, account: &str) -> Result<(), StoreError> {
            self.store.delete(account)
        }
    }

    fn sink() -> (Sink, Receiver<(Ticket, Reply)>) {
        let (tx, rx) = mpsc::channel();
        let tx = parking_lot::Mutex::new(tx);
        let sink: Sink = Arc::new(move |ticket, reply| {
            let _ = tx.lock().send((ticket, reply));
        });
        (sink, rx)
    }

    #[test]
    fn asking_never_waits_for_the_store() {
        let (open, gate) = mpsc::channel();
        let store = Gate {
            store: MemoryStore::from_spec("memory:web").unwrap(),
            open: gate,
        };
        let (sink, replies) = sink();
        let worker = StoreWorker::spawn(Box::new(store), sink);
        assert_eq!(worker.name(), "gate");
        // The store waits (as for a prompt): asking returns at once.
        worker.ask(1, Request::Accounts);
        let password = Request::Password {
            account: "web".into(),
            enter: true,
        };
        worker.ask(2, password);
        assert!(replies.recv_timeout(Duration::from_millis(50)).is_err());
        open.send(()).unwrap();
        let (ticket, reply) = replies.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(ticket, 1);
        assert!(matches!(reply, Reply::Accounts(Ok(a)) if a == ["web"]));
        open.send(()).unwrap();
        let (ticket, reply) = replies.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(ticket, 2);
        let Reply::Password { result, enter, .. } = reply else {
            panic!("not a password: {reply:?}");
        };
        assert!(enter);
        assert_eq!(result.unwrap().as_str(), "secret-web");
    }

    #[test]
    fn saving_renames_and_deleting_list_again() {
        let mut store = MemoryStore::from_spec("memory:old").unwrap();
        let rename = Request::Save {
            account: "new".into(),
            password: None,
            renamed_from: Some("old".into()),
        };
        let Reply::Saved { result, .. } = rename.run(&mut store) else {
            panic!("not saved");
        };
        let (message, accounts) = result.unwrap();
        assert_eq!(message, "Saved new");
        assert_eq!(accounts.unwrap(), ["new"]);
        assert_eq!(store.password("new").unwrap().as_str(), "secret-old");
        let delete = Request::Delete {
            account: "new".into(),
        };
        let Reply::Deleted { result, .. } = delete.run(&mut store) else {
            panic!("not deleted");
        };
        assert!(result.unwrap().unwrap().is_empty());
        // A store that fails says why.
        store.set_failing(Some("locked"));
        let reply = Request::Accounts.run(&mut store);
        assert!(matches!(reply, Reply::Accounts(Err(e)) if e.0 == "locked"));
    }

    #[test]
    fn replies_never_show_passwords() {
        let reply = Reply::Password {
            account: "web".into(),
            enter: false,
            result: Ok(Secret::new("hunter2".into())),
        };
        let request = Request::Save {
            account: "web".into(),
            password: Some(Secret::new("hunter2".into())),
            renamed_from: None,
        };
        let shown = format!("{reply:?} {request:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }
}
