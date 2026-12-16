//! The password manager overlay (`password_manager`) without the window:
//! the accounts of a password store filtered by what is typed, a form to
//! add or edit one and a question before deleting one. Keys go in, a
//! [`PickerKey`] comes out; [`PasswordPicker::view`] is what to draw.
//!
//! The picker never calls the store: it asks ([`PickerKey::Ask`]) and
//! waits for the [`Reply`] (see [`super::worker`]), keeping only the keys
//! that close it meanwhile.
//!
//! Passwords typed into the form are [`Secret`]s and are drawn as
//! bullets; the picker never formats one into a message or `Debug`.

use std::fmt;

use meltty_input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use zeroize::Zeroizing;

use super::worker::{Accounts, Reply, Request};
use super::{MAX_ACCOUNT, MAX_PASSWORD, Secret, valid_account, valid_password};
use crate::paint::overlay::ListView;

/// Rows moved by page up and page down.
const PAGE: usize = 5;

/// Drawn after the text being typed.
const CARET: char = '▏';

/// What the picker made of a key.
pub enum PickerKey {
    /// Something changed: draw again.
    Redraw,
    /// Nothing to do, but the key belongs to the picker.
    Swallowed,
    /// Close the picker.
    Close,
    /// Close the picker and type this password into the pane, then
    /// Enter if `enter`.
    Send {
        /// The password.
        password: Secret,
        /// Press Enter after it.
        enter: bool,
    },
    /// Not a picker key: keybindings may use it, the program must not
    /// get it.
    Bindings,
    /// Have the store run this; hand the reply to
    /// [`PasswordPicker::reply`]. Draw again: the picker waits.
    Ask(Request),
}

impl fmt::Debug for PickerKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PickerKey::Redraw => f.write_str("Redraw"),
            PickerKey::Swallowed => f.write_str("Swallowed"),
            PickerKey::Close => f.write_str("Close"),
            PickerKey::Send { enter, .. } => write!(f, "Send {{ enter: {enter} }}"),
            PickerKey::Bindings => f.write_str("Bindings"),
            PickerKey::Ask(request) => f.debug_tuple("Ask").field(request).finish(),
        }
    }
}

/// The form's fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Account,
    Password,
}

/// Adding (`editing: None`) or editing an account.
struct Form {
    editing: Option<String>,
    account: String,
    password: Secret,
    field: Field,
}

/// What the picker shows.
enum Mode {
    /// The accounts.
    List,
    /// Adding or editing one.
    Form(Form),
    /// Asking before deleting one; `keep` is chosen.
    Delete { account: String, keep: bool },
}

/// The password manager's state.
pub struct PasswordPicker {
    /// The store's name, for titles.
    store: &'static str,
    /// Every account, sorted.
    accounts: Vec<String>,
    /// What was typed to filter them.
    filter: String,
    /// Indexes into `accounts` of those matching `filter`.
    shown: Vec<usize>,
    /// The chosen one, an index into `shown`.
    selected: usize,
    mode: Mode,
    /// A result or an error, shown until the next key.
    message: Option<String>,
    /// The store is running a request: wait for its reply.
    waiting: bool,
}

impl fmt::Debug for PasswordPicker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mode = match &self.mode {
            Mode::List => "list",
            Mode::Form(_) => "form",
            Mode::Delete { .. } => "delete",
        };
        f.debug_struct("PasswordPicker")
            .field("store", &self.store)
            .field("accounts", &self.accounts.len())
            .field("mode", &mode)
            .field("waiting", &self.waiting)
            .finish_non_exhaustive()
    }
}

/// An empty password field with room for the longest password, so
/// typing never moves it and leaves an unwiped copy behind.
fn empty_password() -> Secret {
    Zeroizing::new(String::with_capacity(MAX_PASSWORD))
}

/// `text` without control characters, appended to `field` as long as it
/// stays within `max` bytes.
fn append(field: &mut String, text: &str, max: usize) -> bool {
    let mut changed = false;
    for c in text.chars().filter(|c| !c.is_control()) {
        if field.len() + c.len_utf8() > max {
            break;
        }
        field.push(c);
        changed = true;
    }
    changed
}

impl PasswordPicker {
    /// A picker over the accounts of the store called `store`, and the
    /// request that lists them.
    pub fn open(store: &'static str) -> (PasswordPicker, Request) {
        let picker = PasswordPicker {
            store,
            accounts: Vec::new(),
            filter: String::new(),
            shown: Vec::new(),
            selected: 0,
            mode: Mode::List,
            message: None,
            waiting: true,
        };
        (picker, Request::Accounts)
    }

    /// Ask the store for `request` and wait for its reply.
    fn ask(&mut self, request: Request) -> PickerKey {
        self.waiting = true;
        PickerKey::Ask(request)
    }

    /// The store's reply to the last request.
    pub fn reply(&mut self, reply: Reply) -> PickerKey {
        self.waiting = false;
        match reply {
            Reply::Accounts(accounts) => self.set_accounts(accounts, None),
            Reply::Password {
                account,
                enter,
                result,
            } => return self.typed(&account, enter, result),
            Reply::Saved { account, result } => match result {
                Ok((message, accounts)) => {
                    self.mode = Mode::List;
                    self.set_accounts(accounts, Some(&account));
                    self.message.get_or_insert(message);
                }
                // The form stays, to try again.
                Err(e) => self.message = Some(e.0),
            },
            Reply::Deleted { account, result } => match result {
                Ok(accounts) => {
                    self.set_accounts(accounts, None);
                    self.message.get_or_insert(format!("Deleted {account}"));
                }
                Err(e) => self.message = Some(e.0),
            },
        }
        PickerKey::Redraw
    }

    /// The chosen account, if any is shown.
    pub fn selected_account(&self) -> Option<&str> {
        let i = *self.shown.get(self.selected)?;
        self.accounts.get(i).map(String::as_str)
    }

    /// The accounts listed again: choose `select` (else the same one).
    fn set_accounts(&mut self, accounts: Accounts, select: Option<&str>) {
        let keep = select
            .map(str::to_owned)
            .or_else(|| self.selected_account().map(str::to_owned));
        match accounts {
            Ok(accounts) => self.accounts = accounts,
            Err(e) => self.message = Some(e.0),
        }
        self.refilter();
        if let Some(keep) = keep
            && let Some(i) = self.shown.iter().position(|&i| self.accounts[i] == keep)
        {
            self.selected = i;
        }
    }

    /// Show the accounts whose name contains the filter, ignoring case.
    fn refilter(&mut self) {
        let filter = self.filter.to_lowercase();
        self.shown = (0..self.accounts.len())
            .filter(|&i| self.accounts[i].to_lowercase().contains(&filter))
            .collect();
        self.selected = self.selected.min(self.shown.len().saturating_sub(1));
    }

    /// Text an input method committed or a paste: into the filter or the
    /// form's field, without control characters.
    pub fn insert(&mut self, text: &str) {
        if self.waiting {
            return;
        }
        self.message = None;
        match &mut self.mode {
            Mode::List => {
                if append(&mut self.filter, text, MAX_ACCOUNT) {
                    self.selected = 0;
                    self.refilter();
                }
            }
            Mode::Form(form) => match form.field {
                Field::Account => {
                    append(&mut form.account, text, MAX_ACCOUNT);
                }
                Field::Password => {
                    append(&mut form.password, text, MAX_PASSWORD);
                }
            },
            Mode::Delete { .. } => {}
        }
    }

    /// Handle a key; `raw` are the modifiers held.
    pub fn key(&mut self, key: &KeyEvent, raw: Modifiers) -> PickerKey {
        if key.state == KeyState::Release {
            return PickerKey::Swallowed;
        }
        let raw = raw.bindable();
        if self.waiting {
            return self.waiting_key(key, raw);
        }
        let had_message = self.message.take().is_some();
        let result = match self.mode {
            Mode::List => self.list_key(key, raw),
            Mode::Form(_) => self.form_key(key, raw),
            Mode::Delete { .. } => self.delete_key(key, raw),
        };
        match result {
            PickerKey::Swallowed | PickerKey::Bindings if had_message => PickerKey::Redraw,
            other => other,
        }
    }

    /// While the store works (the system may be asking the user): only
    /// closing, and keybindings.
    fn waiting_key(&mut self, key: &KeyEvent, raw: Modifiers) -> PickerKey {
        let ctrl = raw == Modifiers::CTRL;
        match key.key {
            Key::Named(NamedKey::Escape) => PickerKey::Close,
            Key::Char('c' | 'g') if ctrl => PickerKey::Close,
            _ if raw.intersects(Modifiers::CTRL | Modifiers::SUPER) => PickerKey::Bindings,
            _ => PickerKey::Swallowed,
        }
    }

    fn list_key(&mut self, key: &KeyEvent, raw: Modifiers) -> PickerKey {
        let ctrl = raw == Modifiers::CTRL;
        let command = raw.intersects(Modifiers::CTRL | Modifiers::SUPER);
        let last = self.shown.len().saturating_sub(1);
        let selected = match key.key {
            Key::Named(NamedKey::Escape) => return PickerKey::Close,
            Key::Char('c' | 'g') if ctrl => return PickerKey::Close,
            Key::Named(NamedKey::Enter) if !command => {
                return self.send(raw.contains(Modifiers::SHIFT));
            }
            Key::Named(NamedKey::Backspace) => {
                if raw.is_empty() || raw == Modifiers::SHIFT {
                    self.filter.pop();
                } else {
                    self.filter.clear();
                }
                self.selected = 0;
                self.refilter();
                return PickerKey::Redraw;
            }
            Key::Char('u') if ctrl => {
                self.filter.clear();
                self.refilter();
                return PickerKey::Redraw;
            }
            Key::Char('a') if ctrl => {
                let account = self.filter.trim();
                let account = if valid_account(account) { account } else { "" };
                self.mode = Mode::Form(Form {
                    editing: None,
                    field: if account.is_empty() {
                        Field::Account
                    } else {
                        Field::Password
                    },
                    account: account.to_owned(),
                    password: empty_password(),
                });
                return PickerKey::Redraw;
            }
            Key::Char('e') if ctrl => {
                let Some(account) = self.selected_account().map(str::to_owned) else {
                    return PickerKey::Swallowed;
                };
                self.mode = Mode::Form(Form {
                    editing: Some(account.clone()),
                    account,
                    password: empty_password(),
                    field: Field::Account,
                });
                return PickerKey::Redraw;
            }
            Key::Char('d') if ctrl => return self.ask_delete(),
            Key::Named(NamedKey::Delete) if !command => return self.ask_delete(),
            Key::Named(NamedKey::ArrowUp) if !command => self.selected.saturating_sub(1),
            Key::Char('p') if ctrl => self.selected.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) if !command => (self.selected + 1).min(last),
            Key::Char('n') if ctrl => (self.selected + 1).min(last),
            Key::Named(NamedKey::PageUp) => self.selected.saturating_sub(PAGE),
            Key::Named(NamedKey::PageDown) => (self.selected + PAGE).min(last),
            Key::Named(NamedKey::Home) => 0,
            Key::Named(NamedKey::End) => last,
            _ if command => return PickerKey::Bindings,
            _ => {
                return match key.text.as_deref() {
                    Some(text) if !text.is_empty() && !text.chars().any(char::is_control) => {
                        self.insert(text);
                        PickerKey::Redraw
                    }
                    _ => PickerKey::Swallowed,
                };
            }
        };
        self.selected = selected;
        PickerKey::Redraw
    }

    /// Enter: ask for the chosen account's password, to type into the
    /// pane.
    fn send(&mut self, enter: bool) -> PickerKey {
        let Some(account) = self.selected_account().map(str::to_owned) else {
            return PickerKey::Swallowed;
        };
        self.ask(Request::Password { account, enter })
    }

    /// The password of `account` came: type it if it can be typed.
    fn typed(
        &mut self,
        account: &str,
        enter: bool,
        result: Result<Secret, super::StoreError>,
    ) -> PickerKey {
        match result {
            Ok(password) if valid_password(&password) => PickerKey::Send { password, enter },
            Ok(_) => {
                self.message = Some(format!(
                    "The password of {account} has characters that cannot be typed"
                ));
                PickerKey::Redraw
            }
            Err(e) => {
                self.message = Some(e.0);
                PickerKey::Redraw
            }
        }
    }

    fn ask_delete(&mut self) -> PickerKey {
        match self.selected_account() {
            Some(account) => {
                // Keep is chosen first: ctrl+d is also how programs are
                // told input ended, and enter after it must not delete.
                self.mode = Mode::Delete {
                    account: account.to_owned(),
                    keep: true,
                };
                PickerKey::Redraw
            }
            None => PickerKey::Swallowed,
        }
    }

    fn form_key(&mut self, key: &KeyEvent, raw: Modifiers) -> PickerKey {
        let ctrl = raw == Modifiers::CTRL;
        let command = raw.intersects(Modifiers::CTRL | Modifiers::SUPER);
        let Mode::Form(form) = &mut self.mode else {
            return PickerKey::Swallowed;
        };
        let other = match form.field {
            Field::Account => Field::Password,
            Field::Password => Field::Account,
        };
        match key.key {
            Key::Named(NamedKey::Escape) => self.mode = Mode::List,
            Key::Char('c' | 'g') if ctrl => self.mode = Mode::List,
            Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) if !command => {
                form.field = other;
            }
            Key::Named(NamedKey::Enter) if !command => match form.field {
                Field::Account => form.field = Field::Password,
                Field::Password => {
                    if let Some(request) = self.save() {
                        return self.ask(request);
                    }
                }
            },
            Key::Named(NamedKey::Backspace) => {
                let field = match form.field {
                    Field::Account => &mut form.account,
                    Field::Password => &mut *form.password,
                };
                if raw.is_empty() || raw == Modifiers::SHIFT {
                    field.pop();
                } else {
                    field.clear();
                }
            }
            Key::Char('u') if ctrl => match form.field {
                Field::Account => form.account.clear(),
                Field::Password => form.password.clear(),
            },
            _ if command => return PickerKey::Bindings,
            _ => match key.text.as_deref() {
                Some(text) if !text.is_empty() && !text.chars().any(char::is_control) => {
                    self.insert(text);
                }
                _ => return PickerKey::Swallowed,
            },
        }
        PickerKey::Redraw
    }

    /// Save the form: the request that adds the account, or changes its
    /// name or password. `None` when there is nothing to save (and the
    /// list is back) or the form is not filled in (it says what is
    /// missing).
    fn save(&mut self) -> Option<Request> {
        let Mode::Form(form) = &self.mode else {
            return None;
        };
        let account = form.account.trim().to_owned();
        if !valid_account(&account) {
            self.message = Some("Type the account's name".into());
            return None;
        }
        let renamed = form
            .editing
            .as_ref()
            .filter(|old| **old != account)
            .cloned();
        let taken = self.accounts.contains(&account);
        if taken && (form.editing.is_none() || renamed.is_some()) {
            self.message = Some(format!("{account} is already there"));
            return None;
        }
        let password = if !form.password.is_empty() {
            Some(form.password.clone())
        } else if form.editing.is_none() {
            self.message = Some("Type the password".into());
            return None;
        } else if renamed.is_some() {
            // A new name, the same password: the store copies it.
            None
        } else {
            // Nothing changed.
            self.mode = Mode::List;
            return None;
        };
        Some(Request::Save {
            account,
            password,
            renamed_from: renamed,
        })
    }

    fn delete_key(&mut self, key: &KeyEvent, raw: Modifiers) -> PickerKey {
        let ctrl = raw == Modifiers::CTRL;
        let command = raw.intersects(Modifiers::CTRL | Modifiers::SUPER);
        let Mode::Delete { account, keep } = &mut self.mode else {
            return PickerKey::Swallowed;
        };
        let delete = match key.key {
            Key::Named(NamedKey::Escape) => false,
            Key::Char('c' | 'g') if ctrl => false,
            Key::Char('n') if !command => false,
            Key::Char('y') if !command => true,
            Key::Named(NamedKey::Enter) if !command => !*keep,
            Key::Named(
                NamedKey::Tab
                | NamedKey::ArrowUp
                | NamedKey::ArrowDown
                | NamedKey::ArrowLeft
                | NamedKey::ArrowRight,
            ) if !command => {
                *keep = !*keep;
                return PickerKey::Redraw;
            }
            _ if command => return PickerKey::Bindings,
            _ => return PickerKey::Swallowed,
        };
        let account = std::mem::take(account);
        self.mode = Mode::List;
        if delete {
            return self.ask(Request::Delete { account });
        }
        PickerKey::Redraw
    }

    /// What to draw.
    pub fn view(&self) -> ListView {
        match &self.mode {
            Mode::List => self.list_view(),
            Mode::Form(form) => self.form_view(form),
            Mode::Delete { account, keep } => ListView {
                title: format!("Delete {account} from the {}?", self.store),
                items: vec!["Delete".into(), "Keep".into()],
                selected: usize::from(*keep),
                empty: String::new(),
                footer: self.footer("y deletes, n or esc keeps"),
                command: None,
            },
        }
    }

    fn footer(&self, hint: &str) -> String {
        if self.waiting {
            // The system may be asking the user, in a window of its own.
            return format!("Waiting for the {}…", self.store);
        }
        self.message.clone().unwrap_or_else(|| hint.to_owned())
    }

    fn list_view(&self) -> ListView {
        let title = if self.filter.is_empty() {
            format!("Passwords ({}), type to filter", self.store)
        } else {
            format!("Passwords ({}): {}{CARET}", self.store, self.filter)
        };
        let empty = if self.waiting && self.accounts.is_empty() {
            ""
        } else if self.accounts.is_empty() {
            "No passwords yet: ctrl+a adds one"
        } else {
            "Nothing matches: ctrl+a adds it"
        };
        ListView {
            title,
            items: self
                .shown
                .iter()
                .map(|&i| self.accounts[i].clone())
                .collect(),
            selected: self.selected,
            empty: empty.into(),
            footer: self.footer("enter types it, shift+enter and return, ^A add, ^E edit, ^D del"),
            command: None,
        }
    }

    fn form_view(&self, form: &Form) -> ListView {
        let title = match &form.editing {
            Some(account) => format!("Edit {account}"),
            None => format!("New password in the {}", self.store),
        };
        let caret = |field: Field| {
            if form.field == field {
                CARET.to_string()
            } else {
                String::new()
            }
        };
        let password = if form.password.is_empty() && form.editing.is_some() {
            if form.field == Field::Password {
                CARET.to_string()
            } else {
                "(unchanged)".to_owned()
            }
        } else {
            "•".repeat(form.password.chars().count()) + &caret(Field::Password)
        };
        ListView {
            title,
            items: vec![
                format!("Account   {}{}", form.account, caret(Field::Account)),
                format!("Password  {password}"),
            ],
            selected: usize::from(form.field == Field::Password),
            empty: String::new(),
            footer: self.footer("tab next field, enter saves, esc goes back"),
            command: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passwords::{MemoryStore, PasswordStore};

    fn named(key: NamedKey) -> KeyEvent {
        KeyEvent {
            key: Key::Named(key),
            ..KeyEvent::default()
        }
    }

    fn char_key(c: char) -> KeyEvent {
        KeyEvent {
            key: Key::Char(c),
            text: Some(c.to_string()),
            ..KeyEvent::default()
        }
    }

    /// Run what the picker asks of `store`, as the store's thread does,
    /// until it asks no more.
    fn settle(p: &mut PasswordPicker, store: &mut MemoryStore, mut result: PickerKey) -> PickerKey {
        while let PickerKey::Ask(request) = result {
            result = p.reply(request.run(store));
        }
        result
    }

    /// A picker over `accounts` (password `secret-NAME` each).
    fn picker(accounts: &str) -> (PasswordPicker, MemoryStore) {
        let mut store = MemoryStore::from_spec(&format!("memory:{accounts}")).unwrap();
        let (mut p, request) = PasswordPicker::open(store.name());
        settle(&mut p, &mut store, PickerKey::Ask(request));
        (p, store)
    }

    fn press(p: &mut PasswordPicker, store: &mut MemoryStore, key: KeyEvent) -> PickerKey {
        let result = p.key(&key, key.mods);
        settle(p, store, result)
    }

    fn ctrl(p: &mut PasswordPicker, store: &mut MemoryStore, c: char) -> PickerKey {
        let key = KeyEvent {
            mods: Modifiers::CTRL,
            ..char_key(c)
        };
        press(p, store, key)
    }

    fn typing(p: &mut PasswordPicker, store: &mut MemoryStore, text: &str) {
        for c in text.chars() {
            press(p, store, char_key(c));
        }
    }

    fn enter(p: &mut PasswordPicker, store: &mut MemoryStore, shift: bool) -> PickerKey {
        let mut key = named(NamedKey::Enter);
        if shift {
            key.mods = Modifiers::SHIFT;
        }
        press(p, store, key)
    }

    fn sent(result: PickerKey) -> Option<(String, bool)> {
        match result {
            PickerKey::Send { password, enter } => Some((password.to_string(), enter)),
            _ => None,
        }
    }

    #[test]
    fn typing_filters_the_accounts() {
        let (mut p, mut store) = picker("web,db-prod,db-test,mail");
        assert_eq!(p.view().items, ["db-prod", "db-test", "mail", "web"]);
        typing(&mut p, &mut store, "DB");
        assert_eq!(p.view().items, ["db-prod", "db-test"]);
        assert!(p.view().title.contains("DB"));
        typing(&mut p, &mut store, "-t");
        assert_eq!(p.view().items, ["db-test"]);
        press(&mut p, &mut store, named(NamedKey::Backspace));
        assert_eq!(p.view().items, ["db-prod", "db-test"]);
        ctrl(&mut p, &mut store, 'u');
        assert_eq!(p.view().items.len(), 4);
        typing(&mut p, &mut store, "zzz");
        assert!(p.view().items.is_empty());
        assert!(p.view().empty.contains("Nothing matches"));
    }

    #[test]
    fn enter_sends_the_chosen_password() {
        let (mut p, mut store) = picker("alpha,beta,gamma");
        press(&mut p, &mut store, named(NamedKey::ArrowDown));
        assert_eq!(p.selected_account(), Some("beta"));
        assert_eq!(
            sent(enter(&mut p, &mut store, false)),
            Some(("secret-beta".into(), false))
        );
        press(&mut p, &mut store, named(NamedKey::End));
        assert_eq!(
            sent(enter(&mut p, &mut store, true)),
            Some(("secret-gamma".into(), true))
        );
        typing(&mut p, &mut store, "none");
        assert!(matches!(
            enter(&mut p, &mut store, false),
            PickerKey::Swallowed
        ));
    }

    #[test]
    fn escape_closes_and_store_errors_are_shown() {
        let (mut p, mut store) = picker("alpha");
        store.set_failing(Some("Keychain: locked"));
        assert!(matches!(
            enter(&mut p, &mut store, false),
            PickerKey::Redraw
        ));
        assert_eq!(p.view().footer, "Keychain: locked");
        // The next key clears the message.
        press(&mut p, &mut store, named(NamedKey::ArrowDown));
        assert!(!p.view().footer.contains("locked"));
        assert!(matches!(
            press(&mut p, &mut store, named(NamedKey::Escape)),
            PickerKey::Close
        ));
    }

    #[test]
    fn adding_an_account() {
        let (mut p, mut store) = picker("");
        assert!(p.view().empty.contains("No passwords yet"));
        ctrl(&mut p, &mut store, 'a');
        typing(&mut p, &mut store, "server");
        press(&mut p, &mut store, named(NamedKey::Tab));
        typing(&mut p, &mut store, "hunter2");
        let view = p.view();
        assert_eq!(view.items[0], "Account   server");
        assert_eq!(view.items[1], format!("Password  •••••••{CARET}"));
        assert_eq!(view.selected, 1);
        enter(&mut p, &mut store, false);
        assert_eq!(p.view().items, ["server"]);
        assert_eq!(p.view().footer, "Saved server");
        assert_eq!(*store.password("server").unwrap(), "hunter2");
    }

    #[test]
    fn adding_starts_from_the_filter_and_refuses_duplicates() {
        let (mut p, mut store) = picker("web");
        typing(&mut p, &mut store, "web");
        ctrl(&mut p, &mut store, 'a');
        // The filter is the name: the password field has the keys.
        assert_eq!(p.view().selected, 1);
        typing(&mut p, &mut store, "x");
        enter(&mut p, &mut store, false);
        assert_eq!(p.view().footer, "web is already there");
        // Esc goes back to the list without saving.
        press(&mut p, &mut store, named(NamedKey::Escape));
        assert_eq!(p.view().items, ["web"]);
        assert_eq!(*store.password("web").unwrap(), "secret-web");
    }

    #[test]
    fn the_form_needs_a_name_and_a_password() {
        let (mut p, mut store) = picker("");
        ctrl(&mut p, &mut store, 'a');
        enter(&mut p, &mut store, false);
        enter(&mut p, &mut store, false);
        assert_eq!(p.view().footer, "Type the account's name");
        press(&mut p, &mut store, named(NamedKey::Tab));
        typing(&mut p, &mut store, "name");
        enter(&mut p, &mut store, false);
        enter(&mut p, &mut store, false);
        assert_eq!(p.view().footer, "Type the password");
        assert!(store.accounts().unwrap().is_empty());
    }

    #[test]
    fn editing_renames_and_changes_passwords() {
        let (mut p, mut store) = picker("old");
        ctrl(&mut p, &mut store, 'e');
        assert_eq!(p.view().items[1], "Password  (unchanged)");
        press(&mut p, &mut store, named(NamedKey::Backspace));
        press(&mut p, &mut store, named(NamedKey::Backspace));
        press(&mut p, &mut store, named(NamedKey::Backspace));
        typing(&mut p, &mut store, "new");
        enter(&mut p, &mut store, false);
        enter(&mut p, &mut store, false);
        // Renamed, the password kept.
        assert_eq!(store.accounts().unwrap(), ["new"]);
        assert_eq!(*store.password("new").unwrap(), "secret-old");
        // A new password, the name kept.
        ctrl(&mut p, &mut store, 'e');
        press(&mut p, &mut store, named(NamedKey::Tab));
        typing(&mut p, &mut store, "changed");
        enter(&mut p, &mut store, false);
        assert_eq!(store.accounts().unwrap(), ["new"]);
        assert_eq!(*store.password("new").unwrap(), "changed");
        assert_eq!(p.selected_account(), Some("new"));
    }

    #[test]
    fn deleting_asks_first() {
        let (mut p, mut store) = picker("a,b");
        press(&mut p, &mut store, named(NamedKey::ArrowDown));
        ctrl(&mut p, &mut store, 'd');
        assert!(p.view().title.starts_with("Delete b"));
        typing(&mut p, &mut store, "n");
        assert_eq!(store.accounts().unwrap(), ["a", "b"]);
        // "Keep" is chosen first: ctrl+d then enter keeps it.
        ctrl(&mut p, &mut store, 'd');
        assert_eq!(p.view().items[p.view().selected], "Keep");
        enter(&mut p, &mut store, false);
        assert_eq!(store.accounts().unwrap(), ["a", "b"]);
        assert!(p.view().title.starts_with("Passwords"));
        // Enter on "Delete" deletes it.
        ctrl(&mut p, &mut store, 'd');
        press(&mut p, &mut store, named(NamedKey::ArrowUp));
        assert_eq!(p.view().items[p.view().selected], "Delete");
        enter(&mut p, &mut store, false);
        assert_eq!(store.accounts().unwrap(), ["a"]);
        assert_eq!(p.view().items, ["a"]);
        assert_eq!(p.view().footer, "Deleted b");
    }

    #[test]
    fn passwords_are_never_shown() {
        let (mut p, mut store) = picker("");
        ctrl(&mut p, &mut store, 'a');
        typing(&mut p, &mut store, "acct");
        press(&mut p, &mut store, named(NamedKey::Tab));
        p.insert("s3cr3t\n");
        let view = p.view();
        let shown = format!("{view:?} {p:?}");
        assert!(!shown.contains("s3cr3t"), "{shown}");
        assert!(view.items[1].contains("••••••"));
        enter(&mut p, &mut store, false);
        // The newline of the paste was dropped.
        assert_eq!(*store.password("acct").unwrap(), "s3cr3t");
        let key = sent(enter(&mut p, &mut store, false));
        assert_eq!(key, Some(("s3cr3t".into(), false)));
    }

    #[test]
    fn untypeable_passwords_are_not_sent() {
        let (mut p, mut store) = picker("");
        store.save("evil", "x\r\u{1b}[201~rm -rf ~\r").unwrap();
        settle(&mut p, &mut store, PickerKey::Ask(Request::Accounts));
        assert!(matches!(
            enter(&mut p, &mut store, false),
            PickerKey::Redraw
        ));
        assert!(p.view().footer.contains("cannot be typed"));
    }

    #[test]
    fn keys_wait_for_the_store() {
        let mut store = MemoryStore::from_spec("memory:web").unwrap();
        let (mut p, listing) = PasswordPicker::open(store.name());
        // Listing: nothing to choose yet, and nothing typed goes anywhere.
        assert!(p.view().items.is_empty());
        assert_eq!(p.view().footer, "Waiting for the test store…");
        assert!(p.view().empty.is_empty());
        let key = char_key('w');
        assert!(matches!(p.key(&key, key.mods), PickerKey::Swallowed));
        p.insert("pasted");
        p.reply(listing.run(&mut store));
        assert_eq!(p.view().items, ["web"]);
        assert!(p.view().title.ends_with("type to filter"));
        // Reading the password: enter again does not ask twice.
        let enter_key = named(NamedKey::Enter);
        let PickerKey::Ask(reading) = p.key(&enter_key, enter_key.mods) else {
            panic!("enter asks for the password");
        };
        assert!(matches!(
            p.key(&enter_key, enter_key.mods),
            PickerKey::Swallowed
        ));
        assert!(p.view().footer.starts_with("Waiting"));
        let reply = reading.run(&mut store);
        assert_eq!(sent(p.reply(reply)), Some(("secret-web".into(), false)));
        // Escape closes while waiting (the reply is then dropped).
        let PickerKey::Ask(_) = p.key(&enter_key, enter_key.mods) else {
            panic!("enter asks for the password");
        };
        let escape = named(NamedKey::Escape);
        assert!(matches!(p.key(&escape, escape.mods), PickerKey::Close));
    }

    #[test]
    fn fields_are_capped() {
        let (mut p, mut store) = picker("");
        ctrl(&mut p, &mut store, 'a');
        p.insert(&"a".repeat(MAX_ACCOUNT + 10));
        press(&mut p, &mut store, named(NamedKey::Tab));
        p.insert(&"b".repeat(MAX_PASSWORD + 10));
        let Mode::Form(form) = &p.mode else {
            panic!("not in the form");
        };
        assert_eq!(form.account.len(), MAX_ACCOUNT);
        assert_eq!(form.password.len(), MAX_PASSWORD);
        // Never grown: no copy of a password is left behind.
        assert_eq!(form.password.capacity(), MAX_PASSWORD);
    }

    #[test]
    fn other_shortcuts_go_to_the_keybindings() {
        let (mut p, mut store) = picker("a");
        let key = KeyEvent {
            mods: Modifiers::SUPER,
            ..char_key('t')
        };
        assert!(matches!(
            press(&mut p, &mut store, key.clone()),
            PickerKey::Bindings
        ));
        ctrl(&mut p, &mut store, 'a');
        assert!(matches!(
            press(&mut p, &mut store, key),
            PickerKey::Bindings
        ));
    }
}
