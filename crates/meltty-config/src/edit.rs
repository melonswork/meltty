//! Editing the config file in place, for the settings window.
//!
//! The file stays the one place settings are stored: the settings window
//! changes it one key at a time and keeps everything else as written
//! (comments, order, formatting, unknown keys). A value set back to its
//! default is removed rather than written, so the file only holds what the
//! user changed. Every edit reads the file afresh, applies the change and
//! writes the result atomically (a temporary file renamed over the old
//! one, through symlinks), so changes made in an editor at the same time
//! are kept, and a file that does not parse is never overwritten.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use toml_edit::{Decor, DocumentMut, InlineTable, Item, Table, TableLike, Value};

use meltty_input::KeyCombo;

use crate::action::Action;
use crate::keybindings::{Keybindings, format_combo};
use crate::keys::{KEYBINDINGS, LAYOUTS};
use crate::load::{ConfigError, Diagnostic, INHERIT_KEY, Location, Severity, read_config_file};
use crate::options::same_value;
use crate::platform::Platform;

/// The value that unbinds a key combo.
const UNBOUND: &str = "none";

/// What a file created by the settings window starts with.
pub const NEW_FILE_HEADER: &str = "\
# meltty configuration. The settings window edits this file in place and
# keeps comments and ordering; every option is described in docs/CONFIG.md.
";

/// How often [`edit_config_file`] starts over when the file changes
/// between reading and writing it.
const MAX_ATTEMPTS: usize = 4;

/// How many symlinks [`resolve_symlinks`] follows.
const MAX_SYMLINKS: usize = 40;

/// Editing the config file failed.
#[derive(Debug, thiserror::Error)]
pub enum EditError {
    /// The file could not be read or does not parse; it was not written.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Writing the file failed.
    #[error("cannot write config file {}: {source}", .path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// The cause.
        #[source]
        source: io::Error,
    },
    /// The file kept changing while it was being edited.
    #[error("config file {} keeps changing; not written", .path.display())]
    Busy {
        /// The file.
        path: PathBuf,
    },
}

/// A config file being edited: its parsed text, formatting included.
#[derive(Debug, Clone)]
pub struct ConfigEditor {
    doc: DocumentMut,
    /// The file's lines end in `\r\n`, which `toml_edit` turns into
    /// `\n`: written back as they were.
    crlf: bool,
    /// The file starts with a byte order mark, which `toml_edit` drops.
    bom: bool,
}

impl ConfigEditor {
    /// An editor for the text of a config file. Text that is not valid
    /// TOML is a [`ConfigError::Syntax`] with the error's location.
    pub fn parse(src: &str) -> Result<ConfigEditor, ConfigError> {
        let (bom, src) = match src.strip_prefix('\u{feff}') {
            Some(rest) => (true, rest),
            None => (false, src),
        };
        // As the first line ends; the edited text ends all lines so.
        let crlf = src.find('\n').is_some_and(|n| src[..n].ends_with('\r'));
        let lf;
        let src = if src.contains("\r\n") {
            lf = src.replace("\r\n", "\n");
            lf.as_str()
        } else {
            src
        };
        let mut doc: DocumentMut = src.parse().map_err(|e: toml_edit::TomlError| {
            let span = e.span();
            ConfigError::Syntax {
                path: None,
                diagnostic: Box::new(Diagnostic {
                    severity: Severity::Error,
                    key: String::new(),
                    message: format!("invalid TOML: {}", e.message().trim_end()),
                    location: span.as_ref().map(|s| Location::of_offset(src, s.start)),
                    span,
                }),
            }
        })?;
        // A file of comments only (like the commented example config)
        // keeps them all in the document's trailing text, which is written
        // after everything: make them a prefix instead, so new settings go
        // below them rather than above.
        if doc.is_empty() {
            let comments = raw(doc.trailing()).to_owned();
            doc.set_trailing("");
            doc.decor_mut().set_prefix(comments);
        }
        Ok(ConfigEditor { doc, crlf, bom })
    }

    /// An editor for a config file that does not exist yet: just
    /// [`NEW_FILE_HEADER`].
    pub fn new_file() -> ConfigEditor {
        let mut doc = DocumentMut::new();
        doc.decor_mut().set_prefix(NEW_FILE_HEADER);
        ConfigEditor {
            doc,
            crlf: false,
            bom: false,
        }
    }

    /// The edited text, with the file's line endings and byte order
    /// mark.
    pub fn text(&self) -> String {
        let mut text = self.doc.to_string();
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        if self.bom {
            text.insert(0, '\u{feff}');
        }
        text
    }

    /// Whether the value at `path` is an inline table (`{ … }`).
    fn is_inline_table(&self, path: &[&str]) -> bool {
        let Some((last, parents)) = path.split_last() else {
            return false;
        };
        let mut table: &dyn TableLike = self.doc.as_table();
        for key in parents {
            match table.get(key).and_then(Item::as_table_like) {
                Some(t) => table = t,
                None => return false,
            }
        }
        table.get(last).is_some_and(Item::is_inline_table)
    }

    /// The value at `path` as written in the file, if any.
    pub fn get(&self, path: &[&str]) -> Option<toml::Value> {
        let (last, parents) = path.split_last()?;
        let mut table: &dyn TableLike = self.doc.as_table();
        for key in parents {
            table = table.get(key)?.as_table_like()?;
        }
        let text = match table.get(last)? {
            Item::Value(v) => v.to_string(),
            Item::Table(t) => t.clone().into_inline_table().to_string(),
            _ => return None,
        };
        let parsed: toml::Table = format!("v = {}", text.trim()).parse().ok()?;
        parsed.get("v").cloned()
    }

    /// Set the option at `path` to `value`, or remove it when `value` is
    /// `None` or equal to `default`, so the file only holds what differs
    /// from the defaults.
    pub fn set_option(
        &mut self,
        path: &[&str],
        value: Option<&toml::Value>,
        default: Option<&toml::Value>,
    ) {
        match value {
            Some(value) if !same_value(Some(value), default) => self.set(path, value),
            _ => {
                self.remove(path);
            }
        }
    }

    /// Set the value at `path`, creating tables as needed. An existing
    /// value keeps its place and its comments; a table value given for an
    /// existing table is set key by key.
    pub fn set(&mut self, path: &[&str], value: &toml::Value) {
        let Some((last, parents)) = path.split_last() else {
            return;
        };
        if parents.is_empty() && !self.doc.contains_key(last) {
            self.open_top_level();
        }
        let next_position = self.next_table_position();
        let Some(item) = self.item_mut(parents, Some(next_position)) else {
            return;
        };
        let inline = item.is_inline_table();
        if let Some(table) = item.as_table_like_mut() {
            set_in(table, inline, last, value);
        }
    }

    /// Give the table at `path` these entries, in this order (`None`
    /// removes one). A table already there keeps its form (a header,
    /// inline, dotted) and its other keys; anything else there, such as
    /// `theme = "Nord"`, becomes an inline table in its place, keeping its
    /// comments. A table left without keys is removed, the comments in it
    /// and above it kept.
    pub fn set_table(&mut self, path: &[&str], entries: &[(&str, Option<toml::Value>)]) {
        if let Some(toml::Value::Table(existing)) = self.get(path) {
            let left = entries.iter().any(|(_, value)| value.is_some())
                || existing
                    .keys()
                    .any(|k| !entries.iter().any(|(key, _)| key == k));
            // An inline table is removed whole, as a value is, so the
            // comments above it stay (removing its last key would remove
            // it without them). A table with a header or dotted keys is
            // emptied key by key, so the comments above each key stay
            // too; the last removal removes the table.
            if !left && self.is_inline_table(path) {
                self.remove(path);
                return;
            }
            for (key, value) in entries {
                let mut at = path.to_vec();
                at.push(key);
                match value {
                    Some(value) => self.set(&at, value),
                    // Removing the last key removes the table.
                    None => {
                        self.remove(&at);
                    }
                }
            }
            return;
        }
        let mut table = InlineTable::new();
        for (key, value) in entries {
            if let Some(value) = value {
                table.insert(*key, to_edit_value(value));
            }
        }
        if table.is_empty() {
            self.remove(path);
            return;
        }
        table.fmt();
        let Some((last, parents)) = path.split_last() else {
            return;
        };
        if parents.is_empty() && !self.doc.contains_key(last) {
            self.open_top_level();
        }
        let next_position = self.next_table_position();
        if let Some(parent) = self.table_mut(parents, Some(next_position)) {
            put_value(parent, last, Value::InlineTable(table));
        }
    }

    /// Remove the value at `path`; whether it was there. Comment lines
    /// above it move to what follows, and tables left empty by the removal
    /// go too.
    pub fn remove(&mut self, path: &[&str]) -> bool {
        let Some((last, parents)) = path.split_last() else {
            return false;
        };
        // A table written with its own header: its comments go to the
        // next table that stays.
        let header_comments = self
            .std_table(&path.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>())
            .filter(|t| is_visible(t) && !path.is_empty())
            .map(header_comments);
        if let Some(comments) = header_comments.filter(|c| !c.is_empty()) {
            self.carry_comments(path, &comments, true);
        }
        let inline = self
            .item_mut(parents, None)
            .is_some_and(|item| item.is_value());
        let Some(table) = self.table_mut(parents, None) else {
            return false;
        };
        let comments = removing(table, inline, last, |table| {
            if table.get(last).is_some_and(Item::is_value) {
                remove_from(table, last)
            } else {
                table.remove(last).map(|_| String::new())
            }
        });
        let Some(comments) = comments else {
            return false;
        };
        if !comments.is_empty() {
            self.carry_comments(parents, &comments, false);
        }
        self.prune(parents);
        true
    }

    /// Write the layout `name` (`layout`, as
    /// [`Layout::to_toml`](crate::layouts::Layout::to_toml) makes it) as
    /// a `[layouts.NAME]` table with its tabs as `[[layouts.NAME.tabs]]`,
    /// each split's parts on lines of their own: at the end of the file,
    /// or where a layout of that name was, which it replaces (the
    /// comments above it kept). The rest of the file stays as it is,
    /// comments included; a `layouts = { … }` written inline becomes a
    /// `[layouts]` table in its place. Returns whether it was written:
    /// not when `layouts` is something other than a table.
    pub fn set_layout(&mut self, name: &str, layout: &toml::Table) -> bool {
        let key = LAYOUTS;
        let mut place = match self.doc.get(key) {
            None | Some(Item::Table(_)) => None,
            Some(item) if item.is_inline_table() => self.open_inline_layouts(),
            Some(_) => return false,
        };
        // `[layouts]` holds layouts written inline, which one of them
        // being replaced may leave it without.
        let mut inline = place.is_some();
        let mut comments = String::new();
        // A blank line before it, unless it starts the file.
        let mut gap = !self.doc.is_empty()
            || self
                .doc
                .decor()
                .prefix()
                .is_some_and(|p| !raw(p).trim().is_empty());
        if let Some(Item::Table(layouts)) = self.doc.get_mut(key) {
            let above = layouts
                .key(name)
                .and_then(|k| k.leaf_decor().prefix())
                .map(raw)
                .unwrap_or("")
                .to_owned();
            match layouts.remove(name) {
                Some(Item::Table(old)) => {
                    if let Some(first) = first_written(&old) {
                        comments = header_comments(first);
                        place = first.position();
                        let before = first.decor().prefix().map(raw).unwrap_or("");
                        gap = before.trim_start_matches([' ', '\t']).starts_with('\n');
                    }
                }
                Some(Item::ArrayOfTables(old)) => {
                    if let Some(first) = old.get(0) {
                        comments = header_comments(first);
                        place = first.position();
                    }
                }
                // One written inline in `[layouts]`: the new one goes
                // right after that header, with the comments above and
                // after the old one.
                Some(Item::Value(old)) => {
                    comments = comment_lines(&above);
                    let note = old.decor().suffix().map(raw).unwrap_or("").trim();
                    if note.starts_with('#') {
                        comments.push_str(note);
                        comments.push('\n');
                    }
                    place = place.or(layouts.position());
                    inline = true;
                }
                Some(Item::None) | None => {}
            }
            // A `[layouts]` header left over nothing (its layouts were
            // inline) goes; its comments go with the new layout.
            if inline && layouts.get_values().is_empty() && !layouts.is_implicit() {
                let before = layouts.decor().prefix().map(raw).unwrap_or("");
                gap = before.trim_start_matches([' ', '\t']).starts_with('\n');
                comments = format!("{}{comments}", header_comments(layouts));
                layouts.decor_mut().clear();
                layouts.set_implicit(true);
            }
        }
        let comments = comments.trim_start_matches('\n');
        // Tables without a position are written after the one before
        // them, so the new layout's tabs follow it wherever it goes.
        let position = place.unwrap_or_else(|| self.last_position() + 1);
        let layouts = self.doc.entry(key).or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            t.set_position(Some(position));
            Item::Table(t)
        });
        let Some(layouts) = layouts.as_table_mut() else {
            return false; // Invariant: a table, checked above.
        };
        let mut table = layout_table(layout);
        table.set_position(Some(position));
        let gap = if gap { "\n" } else { "" };
        table.decor_mut().set_prefix(format!("{gap}{comments}"));
        layouts.insert(name, Item::Table(table));
        true
    }

    /// Make the `layouts = { … }` written inline a `[layouts]` table in
    /// its place: the first table, as top-level values are written before
    /// every table. The comments above it go with it (the file's header,
    /// when it was the first value, stays at the top of the file) and the
    /// one after it goes on the header's line. Returns the table's
    /// position, where new layouts go.
    fn open_inline_layouts(&mut self) -> Option<isize> {
        let root = self.doc.as_table();
        let first_value = root
            .iter()
            .find(|(_, item)| item.is_value())
            .is_some_and(|(k, _)| k == LAYOUTS);
        let prefix = root
            .key(LAYOUTS)
            .and_then(|k| k.leaf_decor().prefix())
            .map(raw)
            .unwrap_or("")
            .to_owned();
        let position = self.first_position() - 1;
        let Some(Item::Value(Value::InlineTable(inline))) = self.doc.remove(LAYOUTS) else {
            return None;
        };
        let note = inline
            .decor()
            .suffix()
            .map(raw)
            .unwrap_or("")
            .trim()
            .to_owned();
        let (header, own) = if first_value {
            split_header(&prefix)
        } else {
            ("", prefix.as_str())
        };
        if !header.is_empty() {
            let top = self.doc.decor().prefix().map(raw).unwrap_or("").to_owned();
            self.doc.decor_mut().set_prefix(format!("{top}{header}"));
        }
        // A blank line sets it apart from what is above it, unless the
        // file's header ends in one.
        let top = self.doc.decor().prefix().map(raw).unwrap_or("");
        let before = !self.doc.as_table().get_values().is_empty()
            || (!top.trim().is_empty() && !top.ends_with("\n\n"));
        let mut table = inline.into_table();
        table.set_implicit(false);
        table.set_position(Some(position));
        let gap = if before { "\n" } else { "" };
        let decor = table.decor_mut();
        let own = comment_lines(own);
        decor.set_prefix(format!("{gap}{}", own.trim_start_matches('\n')));
        if note.starts_with('#') {
            decor.set_suffix(format!(" {note}"));
        }
        self.doc.insert(LAYOUTS, Item::Table(table));
        Some(position)
    }

    /// A position before or at every table in the document, arrays of
    /// tables included.
    fn first_position(&self) -> isize {
        fn walk(table: &Table, min: &mut Option<isize>) {
            for (_, item) in table.iter() {
                let tables: Vec<&Table> = match item {
                    Item::Table(t) => vec![t],
                    Item::ArrayOfTables(array) => array.iter().collect(),
                    _ => Vec::new(),
                };
                for t in tables {
                    if let Some(p) = t.position() {
                        *min = Some(min.map_or(p, |m| m.min(p)));
                    }
                    walk(t, min);
                }
            }
        }
        let mut min = None;
        walk(self.doc.as_table(), &mut min);
        min.unwrap_or(1)
    }

    /// A position after every table in the document, arrays of tables
    /// included.
    fn last_position(&self) -> isize {
        fn walk(table: &Table, max: &mut isize) {
            if let Some(p) = table.position() {
                *max = (*max).max(p);
            }
            for (_, item) in table.iter() {
                match item {
                    Item::Table(t) => walk(t, max),
                    Item::ArrayOfTables(array) => array.iter().for_each(|t| walk(t, max)),
                    _ => {}
                }
            }
        }
        let mut max = 0;
        walk(self.doc.as_table(), &mut max);
        max
    }

    /// Bind `combo` to `action` on `platform` (`None` unbinds it), as the
    /// keybinding editor does.
    ///
    /// The change goes to the platform's own table
    /// (`[keybindings.macos]`, `[keybindings.linux]`), so a file shared
    /// between machines keeps the other platform's keys as they are. An
    /// entry that would say what the shared `[keybindings]` table or the
    /// defaults already say is removed instead of written. An existing
    /// entry keeps its spelling (`super+d` stays `super+d`).
    pub fn set_binding(&mut self, combo: KeyCombo, action: Option<&Action>, platform: Platform) {
        let base = self.base_binding(combo, platform);
        let existing = self.binding_keys(&[KEYBINDINGS, platform.key()], combo);
        if base.as_ref() == action {
            for key in existing {
                self.remove(&[KEYBINDINGS, platform.key(), &key]);
            }
            return;
        }
        let value = match action {
            Some(action) => toml::Value::try_from(action)
                .unwrap_or_else(|_| toml::Value::String(action.name().to_owned())),
            None => toml::Value::String(UNBOUND.to_owned()),
        };
        let key = existing
            .first()
            .cloned()
            .unwrap_or_else(|| format_combo(&combo, platform));
        // Later duplicates would override this entry: remove them.
        for dup in existing.iter().skip(1) {
            self.remove(&[KEYBINDINGS, platform.key(), dup]);
        }
        self.set(&[KEYBINDINGS, platform.key(), &key], &value);
    }

    /// Give `combo` back its default binding on `platform`: the
    /// platform's own entries for it are removed, and if a shared
    /// `[keybindings]` entry still changes it, the platform table says the
    /// default instead.
    pub fn reset_binding(&mut self, combo: KeyCombo, platform: Platform) {
        for key in self.binding_keys(&[KEYBINDINGS, platform.key()], combo) {
            self.remove(&[KEYBINDINGS, platform.key(), &key]);
        }
        let default = self.default_binding(combo, platform);
        if self.base_binding(combo, platform) != default {
            self.set_binding(combo, default.as_ref(), platform);
        }
    }

    /// Whether the file keeps the default keybindings
    /// (`keybindings_inherit_defaults`, also accepted inside
    /// `[keybindings]`).
    pub fn inherits_default_bindings(&self) -> bool {
        [
            self.get(&[INHERIT_KEY]),
            self.get(&[KEYBINDINGS, INHERIT_KEY]),
        ]
        .into_iter()
        .flatten()
        .find_map(|v| v.as_bool())
        .unwrap_or(true)
    }

    /// What `combo` does on `platform` without the platform's own table:
    /// the shared `[keybindings]` entry, else the default.
    fn base_binding(&self, combo: KeyCombo, platform: Platform) -> Option<Action> {
        match self.binding_keys(&[KEYBINDINGS], combo).last() {
            Some(key) => match self.get(&[KEYBINDINGS, key]) {
                Some(toml::Value::String(s)) if s == UNBOUND => None,
                Some(value) => value.try_into::<Action>().ok(),
                None => None,
            },
            None => self.default_binding(combo, platform),
        }
    }

    /// The default binding of `combo` on `platform`, if the file keeps
    /// the defaults.
    fn default_binding(&self, combo: KeyCombo, platform: Platform) -> Option<Action> {
        if !self.inherits_default_bindings() {
            return None;
        }
        Keybindings::defaults(platform)
            .get(&combo)
            .map(|b| b.action.clone())
    }

    /// The keys of the table at `path` that name `combo`, in file order.
    fn binding_keys(&self, path: &[&str], combo: KeyCombo) -> Vec<String> {
        let want = KeyCombo::new(combo.key, combo.mods);
        let mut table: Option<&dyn TableLike> = Some(self.doc.as_table());
        for key in path {
            table = table.and_then(|t| t.get(key)?.as_table_like());
        }
        let Some(table) = table else {
            return Vec::new();
        };
        table
            .iter()
            .filter(|(_, item)| item.is_value())
            .filter(|(k, _)| {
                k.parse::<KeyCombo>()
                    .is_ok_and(|c| KeyCombo::new(c.key, c.mods) == want)
            })
            .map(|(k, _)| k.to_owned())
            .collect()
    }

    /// The table-like item at `path`; with `create`, missing tables are
    /// added (a new top-level table at that position, so it is written
    /// last) and values in the way are replaced.
    fn table_mut(&mut self, path: &[&str], create: Option<isize>) -> Option<&mut dyn TableLike> {
        self.item_mut(path, create)?.as_table_like_mut()
    }

    /// The item at `path`, made like [`table_mut`](Self::table_mut).
    fn item_mut(&mut self, path: &[&str], create: Option<isize>) -> Option<&mut Item> {
        // New tables are set apart by a blank line from what is above.
        let has_content = !self.doc.is_empty()
            || self
                .doc
                .decor()
                .prefix()
                .is_some_and(|p| !raw(p).trim().is_empty());
        let mut item = self.doc.as_item_mut();
        for (depth, key) in path.iter().enumerate() {
            // Inside an inline table everything is a value.
            let inline = item.is_value();
            let dotted = item.as_table().is_some_and(Table::is_dotted);
            let table = item.as_table_like_mut()?;
            if !table.get(key).is_some_and(Item::is_table_like) {
                let position = create?;
                let child = if inline {
                    Item::Value(Value::InlineTable(InlineTable::new()))
                } else {
                    let mut t = Table::new();
                    t.set_implicit(true);
                    t.set_dotted(dotted);
                    if depth == 0 {
                        t.set_position(Some(position));
                    }
                    if has_content {
                        t.decor_mut().set_prefix("\n");
                    }
                    Item::Table(t)
                };
                if inline {
                    insert_inline(table, key, child);
                } else {
                    table.insert(key, child);
                }
            }
            item = table.get_mut(key)?;
        }
        Some(item)
    }

    /// Make room for the first top-level value of a file that starts with
    /// a table. Top-level values are written before every table, so the
    /// comments at the top of the file, which belong to the first table's
    /// header, would end up below the new value: the file's header (the
    /// comments up to the last blank line) goes to the top of the file
    /// instead, the comments right above the table stay with it, and a
    /// blank line sets the table apart from the new value.
    fn open_top_level(&mut self) {
        if !self.doc.as_table().get_values().is_empty() {
            return;
        }
        let Some(first) = first_header(&self.doc) else {
            return;
        };
        let Some(decor) = header_decor_mut(&mut self.doc, &first) else {
            return;
        };
        let prefix = decor.prefix().map(raw).unwrap_or("").to_owned();
        let (header, own) = split_header(&prefix);
        let own = if own.lines().next().is_some_and(|l| l.trim().is_empty()) {
            own.to_owned()
        } else {
            format!("\n{own}")
        };
        decor.set_prefix(own);
        if !header.is_empty() {
            let top = self.doc.decor().prefix().map(raw).unwrap_or("").to_owned();
            self.doc.decor_mut().set_prefix(format!("{top}{header}"));
        }
    }

    /// A position after every table in the document.
    fn next_table_position(&self) -> isize {
        let mut max = 0;
        visit_tables(self.doc.as_table(), &mut Vec::new(), &mut |t, _| {
            if let Some(p) = t.position() {
                max = max.max(p);
            }
        });
        max + 1
    }

    /// Put comment lines that stood in the body of the table at `path`
    /// (after its last remaining value) before whatever follows it; with
    /// `skip_children`, before what follows the table's sub-tables.
    fn carry_comments(&mut self, path: &[&str], comments: &str, skip_children: bool) {
        let order = print_order(&self.doc);
        let is_path = |p: &[String]| p.iter().map(String::as_str).eq(path.iter().copied());
        let is_child =
            |p: &[String]| p.len() > path.len() && p.iter().zip(path).all(|(a, b)| a == b);
        let after = order.iter().position(|p| is_path(p));
        let next = after.and_then(|i| {
            order[i + 1..]
                .iter()
                .filter(|p| !(skip_children && is_child(p)))
                .find(|p| self.std_table(p).is_some_and(is_visible))
                .cloned()
        });
        match next.and_then(|p| self.std_table_mut(&p)) {
            Some(table) => {
                let decor = table.decor_mut();
                let old = decor.prefix().map(raw).unwrap_or("\n").to_owned();
                decor.set_prefix(format!("{comments}{old}"));
            }
            None => {
                let old = raw(self.doc.trailing()).to_owned();
                self.doc.set_trailing(format!("{comments}{old}"));
            }
        }
    }

    /// Remove the tables on `path` that are now empty, deepest first;
    /// comments on their headers are carried to what follows.
    fn prune(&mut self, path: &[&str]) {
        for depth in (1..=path.len()).rev() {
            let (parents, key) = (&path[..depth - 1], path[depth - 1]);
            let Some(parent) = self.table_mut(parents, None) else {
                return;
            };
            let Some(item) = parent.get(key) else {
                return;
            };
            let empty = match item {
                Item::Table(t) => t.is_empty(),
                Item::Value(Value::InlineTable(t)) => t.is_empty(),
                _ => false,
            };
            if !empty {
                return;
            }
            let comments = match item {
                Item::Table(t) => header_comments(t),
                _ => String::new(),
            };
            if !comments.is_empty() {
                // Carry from this table's place: it is still in the order.
                self.carry_comments(&path[..depth], &comments, true);
            }
            let inline = self
                .item_mut(parents, None)
                .is_some_and(|item| item.is_value());
            if let Some(parent) = self.table_mut(parents, None) {
                removing(parent, inline, key, |parent| parent.remove(key));
            }
        }
    }

    fn std_table(&self, path: &[String]) -> Option<&Table> {
        let mut table = self.doc.as_table();
        for key in path {
            table = table.get(key)?.as_table()?;
        }
        Some(table)
    }

    fn std_table_mut(&mut self, path: &[String]) -> Option<&mut Table> {
        let mut table = self.doc.as_table_mut();
        for key in path {
            table = table.get_mut(key)?.as_table_mut()?;
        }
        Some(table)
    }
}

/// The text of a decor or trailing part (always text after parsing).
fn raw(s: &toml_edit::RawString) -> &str {
    s.as_str().unwrap_or("")
}

/// The comment lines of a decor prefix, each ending in a newline, with
/// the blank lines before and between them, so sections and paragraphs
/// stay apart (the commented example config is mostly that); blank lines
/// after the last comment, which set it apart from what it stood on,
/// are left out.
fn comment_lines(prefix: &str) -> String {
    let lines: Vec<&str> = prefix.split_inclusive('\n').collect();
    let Some(last) = lines.iter().rposition(|l| l.trim_start().starts_with('#')) else {
        return String::new();
    };
    let mut out = String::new();
    for line in &lines[..=last] {
        out.push_str(line.trim_start_matches([' ', '\t']));
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// A table header of the file: a standard table by path, or entry
/// `entry` of the array of tables at `path`.
#[derive(Debug, Clone, PartialEq)]
struct HeaderAt {
    path: Vec<String>,
    entry: Option<usize>,
}

/// The table header written first in the file, if any (the order
/// `toml_edit` writes tables in: by position, a table without one right
/// after the table before it).
fn first_header(doc: &DocumentMut) -> Option<HeaderAt> {
    fn walk(
        table: &Table,
        path: &mut Vec<String>,
        last: &mut isize,
        out: &mut Vec<(isize, HeaderAt)>,
    ) {
        for (key, item) in table.iter() {
            match item {
                Item::Table(t) => {
                    if let Some(pos) = t.position() {
                        *last = pos;
                    }
                    path.push(key.to_owned());
                    if is_visible(t) {
                        let at = HeaderAt {
                            path: path.clone(),
                            entry: None,
                        };
                        out.push((*last, at));
                    }
                    walk(t, path, last, out);
                    path.pop();
                }
                Item::ArrayOfTables(array) => {
                    path.push(key.to_owned());
                    for (n, t) in array.iter().enumerate() {
                        if let Some(pos) = t.position() {
                            *last = pos;
                        }
                        let at = HeaderAt {
                            path: path.clone(),
                            entry: Some(n),
                        };
                        out.push((*last, at));
                    }
                    path.pop();
                }
                _ => {}
            }
        }
    }
    let mut headers = Vec::new();
    let mut last = doc.as_table().position().unwrap_or(0);
    walk(doc.as_table(), &mut Vec::new(), &mut last, &mut headers);
    // The first of the lowest position, as a stable sort would put it.
    headers
        .into_iter()
        .enumerate()
        .min_by_key(|(n, (pos, _))| (*pos, *n))
        .map(|(_, (_, at))| at)
}

/// The decor (comments before and after the header line) of a header.
fn header_decor_mut<'d>(doc: &'d mut DocumentMut, at: &HeaderAt) -> Option<&'d mut Decor> {
    let (last, parents) = at.path.split_last()?;
    let mut table = doc.as_table_mut();
    for key in parents {
        table = table.get_mut(key)?.as_table_mut()?;
    }
    let table = match at.entry {
        None => table.get_mut(last)?.as_table_mut()?,
        Some(n) => table.get_mut(last)?.as_array_of_tables_mut()?.get_mut(n)?,
    };
    Some(table.decor_mut())
}

/// Split the comments above a file's first table header into the file's
/// header (up to and including the last blank line after a comment) and
/// the table's own comments (what follows, right above the header line).
fn split_header(prefix: &str) -> (&str, &str) {
    let mut seen_comment = false;
    let mut split = 0;
    let mut at = 0;
    for line in prefix.split_inclusive('\n') {
        at += line.len();
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            seen_comment = true;
        } else if trimmed.is_empty() && seen_comment {
            split = at;
        }
    }
    prefix.split_at(split)
}

/// The comments before and after a table's header line.
fn header_comments(table: &Table) -> String {
    let decor = table.decor();
    let mut text = comment_lines(decor.prefix().map(raw).unwrap_or(""));
    let suffix = decor.suffix().map(raw).unwrap_or("");
    if suffix.contains('#') {
        text.push_str(suffix.trim_start());
        text.push('\n');
    }
    text
}

/// Whether a table's header is written.
fn is_visible(table: &Table) -> bool {
    !(table.is_implicit() && table.get_values().is_empty()) && !table.is_dotted()
}

/// Set `key` in `table` (an inline one with `inline`) to `value`, keeping
/// the decor of a value there.
fn set_in(table: &mut dyn TableLike, inline: bool, key: &str, value: &toml::Value) {
    if !table.contains_key(key) {
        let item = Item::Value(to_edit_value(value));
        if inline {
            insert_inline(table, key, item);
        } else {
            table.insert(key, item);
        }
        return;
    }
    if let toml::Value::Table(entries) = value
        && let Some(existing_item) = table.get_mut(key)
        && existing_item.is_table_like()
    {
        let inline = existing_item.is_inline_table();
        let Some(existing) = existing_item.as_table_like_mut() else {
            return;
        };
        // Merge, so the table keeps its form (a header, inline, dotted).
        let stale: Vec<String> = existing
            .iter()
            .map(|(k, _)| k.to_owned())
            .filter(|k| !entries.contains_key(k))
            .collect();
        for k in stale {
            existing.remove(&k);
        }
        for (k, v) in entries {
            set_in(existing, inline, k, v);
        }
        return;
    }
    put_value(table, key, to_edit_value(value));
}

/// Put `new` at `key` of `table`, in place of what is there (a value
/// keeps its comments).
fn put_value(table: &mut dyn TableLike, key: &str, mut new: Value) {
    match table.get_mut(key) {
        Some(Item::Value(old)) => {
            *new.decor_mut() = old.decor().clone();
            *old = new;
        }
        Some(other) => *other = Item::Value(new),
        None => {
            table.insert(key, Item::Value(new));
        }
    }
}

/// Add `key` at the end of an inline table, spaced like the entries
/// before it: the space the last entry had before the `}` moves to the
/// new last one, so `{ a = 1 }` becomes `{ a = 1, b = 2 }`, not
/// `{ a = 1 , b = 2 }`.
fn insert_inline(table: &mut dyn TableLike, key: &str, item: Item) {
    let space = take_last_space(table);
    table.insert(key, item);
    if let Some(space) = space {
        set_last_space(table, space);
    }
}

/// Remove `key` from `table` with `remove`; in an inline table, the
/// space before the `}` goes to the entry that is last now.
fn removing<R>(
    table: &mut dyn TableLike,
    inline: bool,
    key: &str,
    remove: impl FnOnce(&mut dyn TableLike) -> R,
) -> R {
    let last = inline && table.iter().last().is_some_and(|(k, _)| k == key);
    let space = if last { take_last_space(table) } else { None };
    let removed = remove(table);
    if let Some(space) = space {
        set_last_space(table, space);
    }
    removed
}

/// Take the space after the value of an inline table's last entry
/// (before the `}`), if that is what follows it.
fn take_last_space(table: &mut dyn TableLike) -> Option<String> {
    let (_, item) = table.iter_mut().last()?;
    let value = item.as_value_mut()?;
    let space = value.decor().suffix().map(raw)?.to_owned();
    if !space.trim().is_empty() {
        return None;
    }
    value.decor_mut().set_suffix("");
    Some(space)
}

/// Put `space` after the value of an inline table's last entry.
fn set_last_space(table: &mut dyn TableLike, space: String) {
    if let Some((_, item)) = table.iter_mut().last()
        && let Some(value) = item.as_value_mut()
    {
        value.decor_mut().set_suffix(space);
    }
}

/// Remove the value `key` from `table`. Returns the comment lines above
/// it that found no new place (the caller keeps them), or `None` if it was
/// not there.
fn remove_from(table: &mut dyn TableLike, key: &str) -> Option<String> {
    let keys: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
    let index = keys.iter().position(|k| k == key)?;
    let prefix = table
        .key(key)
        .and_then(|k| k.leaf_decor().prefix())
        .map(raw)
        .unwrap_or("")
        .to_owned();
    table.remove(key)?;
    let comments = comment_lines(&prefix);
    if comments.is_empty() {
        return Some(comments);
    }
    // The next value line of the same table takes them.
    let next = keys[index + 1..]
        .iter()
        .find(|k| table.get(k).is_some_and(Item::is_value));
    if let Some(mut k) = next.and_then(|k| table.key_mut(k)) {
        let decor = k.leaf_decor_mut();
        let old = decor.prefix().map(raw).unwrap_or("").to_owned();
        decor.set_prefix(format!("{comments}{old}"));
        return Some(String::new());
    }
    Some(comments)
}

/// A TOML value as a `toml_edit` value in default formatting.
fn to_edit_value(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(s) => Value::from(s.as_str()),
        toml::Value::Integer(i) => Value::from(*i),
        toml::Value::Float(f) => Value::from(*f),
        toml::Value::Boolean(b) => Value::from(*b),
        toml::Value::Datetime(d) => d
            .to_string()
            .parse::<Value>()
            .unwrap_or_else(|_| Value::from(d.to_string())),
        toml::Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(to_edit_value(item));
            }
            Value::Array(array)
        }
        toml::Value::Table(entries) => {
            let mut table = InlineTable::new();
            for (k, v) in entries {
                table.insert(k, to_edit_value(v));
            }
            Value::InlineTable(table)
        }
    }
}

/// The table of `table` (itself or one inside it) written first, if any
/// is written.
fn first_written(table: &Table) -> Option<&Table> {
    fn walk<'t>(table: &'t Table, first: &mut Option<(isize, &'t Table)>) {
        if is_visible(table)
            && let Some(p) = table.position()
            && first.is_none_or(|(at, _)| p < at)
        {
            *first = Some((p, table));
        }
        for (_, item) in table.iter() {
            match item {
                Item::Table(t) => walk(t, first),
                Item::ArrayOfTables(array) => array.iter().for_each(|t| walk(t, first)),
                _ => {}
            }
        }
    }
    let mut first = None;
    walk(table, &mut first);
    first.map(|(_, t)| t)
}

/// The order a layout's keys are written in; others go last.
const LAYOUT_KEYS: &[&str] = &[
    "name", "cwd", "color", "size", "split", "command", "focus", "panes", "tabs", "windows",
];

/// The entries of a table of a layout, in [`LAYOUT_KEYS`] order.
fn layout_order(entries: &toml::Table) -> Vec<(&String, &toml::Value)> {
    let mut sorted: Vec<_> = entries.iter().collect();
    let rank = |k: &str| {
        LAYOUT_KEYS
            .iter()
            .position(|o| *o == k)
            .unwrap_or(usize::MAX)
    };
    sorted.sort_by_key(|(k, _)| rank(k));
    sorted
}

/// A value of a layout written inline: tables with their keys in
/// [`LAYOUT_KEYS`] order.
fn layout_value(value: &toml::Value) -> Value {
    match value {
        toml::Value::Table(entries) => {
            let mut table = InlineTable::new();
            for (k, v) in layout_order(entries) {
                table.insert(k, layout_value(v));
            }
            table.fmt();
            Value::InlineTable(table)
        }
        toml::Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(layout_value(item));
            }
            array.fmt();
            Value::Array(array)
        }
        other => to_edit_value(other),
    }
}

/// A layout's table (see [`ConfigEditor::set_layout`]): its `tabs` and
/// `windows` as arrays of tables, `panes` one part to a line.
fn layout_table(entries: &toml::Table) -> Table {
    let mut table = Table::new();
    for (key, value) in layout_order(entries) {
        match value {
            toml::Value::Array(items)
                if matches!(key.as_str(), "tabs" | "windows")
                    && items.iter().all(toml::Value::is_table) =>
            {
                let mut array = toml_edit::ArrayOfTables::new();
                for item in items.iter().filter_map(toml::Value::as_table) {
                    let mut t = layout_table(item);
                    t.decor_mut().set_prefix("\n");
                    array.push(t);
                }
                table.insert(key, Item::ArrayOfTables(array));
            }
            toml::Value::Array(items) if key == "panes" => {
                let mut array = toml_edit::Array::new();
                for item in items {
                    let mut value = layout_value(item);
                    value.decor_mut().set_prefix("\n  ");
                    array.push_formatted(value);
                }
                array.set_trailing_comma(true);
                array.set_trailing("\n");
                table.insert(key, Item::Value(Value::Array(array)));
            }
            other => {
                table.insert(key, Item::Value(layout_value(other)));
            }
        }
    }
    table
}

/// Call `f` with every standard table (not inline, not array-of-tables
/// entries) and its path, parents first.
fn visit_tables<'t>(
    table: &'t Table,
    path: &mut Vec<String>,
    f: &mut dyn FnMut(&'t Table, &[String]),
) {
    f(table, path);
    for (key, item) in table.iter() {
        if let Item::Table(t) = item {
            path.push(key.to_owned());
            visit_tables(t, path, f);
            path.pop();
        }
    }
}

/// The paths of the standard tables in the order they are written (the
/// order `toml_edit` writes them: by position, a table without one right
/// after the table before it).
fn print_order(doc: &DocumentMut) -> Vec<Vec<String>> {
    let mut tables = Vec::new();
    let mut last = 0;
    visit_tables(doc.as_table(), &mut Vec::new(), &mut |t, p| {
        if let Some(pos) = t.position() {
            last = pos;
        }
        tables.push((!p.is_empty(), last, p.to_vec()));
    });
    tables.sort_by_key(|(nested, pos, _)| (*nested, *pos));
    tables.into_iter().map(|(_, _, p)| p).collect()
}

/// Read the config file at `path` (a missing one starts as
/// [`ConfigEditor::new_file`]), apply `edit` and write the result back
/// atomically, through symlinks. Returns the new text.
///
/// The file is read right before the edit, so changes made elsewhere are
/// kept; if it changes again before the write, the edit starts over. A
/// file that is not valid TOML is not written ([`ConfigError::Syntax`]).
/// When the edit changes nothing, nothing is written.
pub fn edit_config_file(
    path: &Path,
    mut edit: impl FnMut(&mut ConfigEditor),
) -> Result<String, EditError> {
    for _ in 0..MAX_ATTEMPTS {
        let before = read_config_file(path)?;
        let mut editor = match &before {
            Some(src) => ConfigEditor::parse(src).map_err(|e| e.with_path(path))?,
            None => ConfigEditor::new_file(),
        };
        edit(&mut editor);
        let text = editor.text();
        let unchanged = match &before {
            Some(src) => *src == text,
            None => editor.doc.is_empty(),
        };
        if unchanged {
            return Ok(before.unwrap_or_default());
        }
        // Someone else wrote in the meantime: start over from their text.
        if read_config_file(path)? != before {
            continue;
        }
        write_atomically(path, text.as_bytes()).map_err(|source| EditError::Write {
            path: path.to_owned(),
            source,
        })?;
        return Ok(text);
    }
    Err(EditError::Busy {
        path: path.to_owned(),
    })
}

/// The file a path finally names, following symlinks (relative ones from
/// the directory of the link). The result need not exist.
pub fn resolve_symlinks(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_owned();
    for _ in 0..MAX_SYMLINKS {
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = fs::read_link(&path)?;
                path = match path.parent() {
                    Some(dir) if target.is_relative() => dir.join(target),
                    _ => target,
                };
            }
            _ => return Ok(path),
        }
    }
    Err(io::Error::other(format!(
        "too many levels of symbolic links: {}",
        path.display()
    )))
}

/// Replace the file `path` names (through symlinks) with `contents`,
/// atomically: the data is written to a temporary file in the same
/// directory, flushed, and renamed over the old file, so a reader sees
/// either the old or the new file, never part of one. The file keeps its
/// permissions; missing parent directories are created.
pub fn write_atomically(path: &Path, contents: &[u8]) -> io::Result<()> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let target = resolve_symlinks(path)?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other(format!("not a file name: {}", target.display())))?;
    let dir = match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_owned(),
        _ => PathBuf::from("."),
    };
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(
        ".{}.meltty-{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        if let Ok(meta) = fs::metadata(&target) {
            file.set_permissions(meta.permissions())?;
        }
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;
    // Make the rename itself durable; not every platform can open a
    // directory, so this is best effort.
    if let Ok(d) = fs::File::open(&dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::parse_for;
    use crate::platform::Platform;

    fn edited(src: &str, edit: impl FnOnce(&mut ConfigEditor)) -> String {
        let mut editor = ConfigEditor::parse(src).unwrap();
        edit(&mut editor);
        let text = editor.text();
        // Whatever the edit, the result is valid TOML.
        text.parse::<toml::Table>()
            .unwrap_or_else(|e| panic!("invalid result:\n{text}\n{e}"));
        text
    }

    fn float(v: f64) -> toml::Value {
        toml::Value::Float(v)
    }

    fn string(s: &str) -> toml::Value {
        toml::Value::String(s.to_owned())
    }

    /// The layout `name` of `text`, loaded.
    fn layout_in(text: &str, name: &str) -> crate::layouts::Layout {
        let loaded = parse_for(text, Platform::Linux).unwrap();
        assert_eq!(loaded.diagnostics, [], "{text}");
        loaded.config.layouts[name].clone()
    }

    #[test]
    fn a_saved_layout_loads_back_and_the_file_keeps_its_comments() {
        let home = std::path::Path::new("/home/u");
        let src = concat!(
            "# My config.\n\n",
            "# Fonts.\n[font]\nsize = 14 # big\n\n",
            "# The dev layout.\n[layouts.dev]\ntabs = [{}]\n\n",
            "[[triggers]]\nregex = 'x' # mine\n",
        );
        let wanted = layout_in(
            concat!(
                "[layouts.new]\ncwd = \"/home/u/src\"\n",
                "[[layouts.new.tabs]]\nname = \"code\"\nsplit = \"right\"\npanes = [\n",
                "  { command = [\"nvim\", \".\"], size = 60 },\n",
                "  { split = \"down\", panes = [{ color = \"green\", focus = true }, { cwd = \"/tmp\" }] },\n",
                "]\n",
                "[[layouts.new.tabs]]\nname = \"server\"\n",
                "panes = [{ name = \"npm\", command = [\"sh\", \"-c\", \"npm run dev\"] }]\n",
            ),
            "new",
        );
        let table = wanted.to_toml(Some(home)).unwrap();
        let text = edited(src, |e| assert!(e.set_layout("new", &table)));
        assert!(
            text.starts_with("# My config.\n\n# Fonts.\n[font]\nsize = 14 # big\n"),
            "{text}"
        );
        assert!(text.contains("regex = 'x' # mine\n"), "{text}");
        assert!(
            text.contains("\n[layouts.new]\ncwd = \"~/src\"\n"),
            "{text}"
        );
        assert!(
            text.contains("\n[[layouts.new.tabs]]\nname = \"code\"\n"),
            "{text}"
        );
        assert!(
            text.contains("panes = [\n  { size = 60, command = [\"nvim\", \".\"] },\n"),
            "one part to a line: {text}"
        );
        // A tab of one pane with a name of its own.
        assert!(
            text.contains(
                "\n[[layouts.new.tabs]]\nname = \"server\"\npanes = [\n  { name = \"npm\","
            ),
            "{text}"
        );
        let saved = layout_in(&text.replace('~', "/home/u"), "new");
        assert_eq!(saved, wanted, "{text}");
        assert_eq!(layout_in(&text, "dev").windows[0].tabs.len(), 1);

        // Replacing one keeps it where it was with the comments above
        // it, and the others.
        let text = edited(&text, |e| assert!(e.set_layout("dev", &table)));
        assert!(
            text.contains("size = 14 # big\n\n# The dev layout.\n[layouts.dev]\ncwd = \"~/src\"\n"),
            "{text}"
        );
        let triggers = text.find("[[triggers]]").unwrap();
        assert!(
            text.rfind("[[layouts.dev.tabs]]").unwrap() < triggers,
            "{text}"
        );
        assert_eq!(text.matches("[layouts.dev]").count(), 1, "{text}");
        assert_eq!(layout_in(&text.replace('~', "/home/u"), "dev"), wanted);
        assert!(text.contains("[layouts.new]"), "{text}");
        assert!(text.contains("# Fonts.\n[font]"), "{text}");

        // One written as its tabs only is replaced where they were.
        let src = "# Mine.\n[[layouts.x.tabs]]\nname = \"a\"\n\n[font]\nsize = 13\n";
        let text = edited(src, |e| assert!(e.set_layout("x", &table)));
        assert!(text.starts_with("# Mine.\n[layouts.x]\n"), "{text}");
        assert!(text.ends_with("\n\n[font]\nsize = 13\n"), "{text}");
        assert_eq!(layout_in(&text.replace('~', "/home/u"), "x"), wanted);

        // Into an empty file, and over an inline `layouts`.
        let text = edited("", |e| assert!(e.set_layout("a", &table)));
        assert!(text.starts_with("[layouts.a]\n"), "{text}");
        let text = edited("layouts = { b = { tabs = [{}] } }\n", |e| {
            assert!(e.set_layout("a", &table));
        });
        assert_eq!(layout_in(&text, "b").windows.len(), 1, "{text}");
        assert_eq!(
            layout_in(&text.replace('~', "/home/u"), "a"),
            wanted,
            "{text}"
        );
    }

    #[test]
    fn saving_over_inline_layouts_keeps_their_comments_and_place() {
        let table = layout_in("[layouts.n]\ntabs = [{ cwd = \"/tmp\" }]\n", "n")
            .to_toml(None)
            .unwrap();
        let src = concat!(
            "# Header comment.\n\n",
            "# My layouts: keep this comment.\n",
            "layouts = { dev = { tabs = [{}] } } # trailing note\n\n",
            "[mouse]\ncopy_on_select = false\n",
        );
        let text = edited(src, |e| assert!(e.set_layout("new", &table)));
        assert_eq!(
            text,
            concat!(
                "# Header comment.\n\n",
                "# My layouts: keep this comment.\n",
                "[layouts] # trailing note\n",
                "dev = { tabs = [{}] }\n\n",
                "[layouts.new]\ncwd = \"/tmp\"\n\n",
                "[[layouts.new.tabs]]\n\n",
                "[mouse]\ncopy_on_select = false\n",
            )
        );
        assert_eq!(layout_in(&text, "dev").windows.len(), 1);
        assert_eq!(layout_in(&text, "new").windows.len(), 1);

        // After other top-level values: the file's header stays on top,
        // the comments above `layouts` go with it.
        let src = concat!(
            "# Header.\n\ntheme = \"Nord\"\n\n",
            "# Mine.\nlayouts = { dev = { tabs = [{}] } }\n",
            "font.size = 13\n",
        );
        let text = edited(src, |e| assert!(e.set_layout("new", &table)));
        assert!(
            text.starts_with(concat!(
                "# Header.\n\ntheme = \"Nord\"\nfont.size = 13\n\n",
                "# Mine.\n[layouts]\ndev = { tabs = [{}] }\n\n[layouts.new]\n"
            )),
            "{text}"
        );

        // Replacing the layout written inline: its comments go with the
        // new one, which takes its place.
        let src = concat!(
            "# Header.\n\n# All mine.\n",
            "layouts = { dev = { tabs = [{}] } } # note\n\n",
            "[mouse]\ncopy_on_select = false\n",
        );
        let text = edited(src, |e| assert!(e.set_layout("dev", &table)));
        assert_eq!(
            text,
            concat!(
                "# Header.\n\n",
                "# All mine.\n# note\n[layouts.dev]\ncwd = \"/tmp\"\n\n",
                "[[layouts.dev.tabs]]\n\n",
                "[mouse]\ncopy_on_select = false\n",
            )
        );
        assert!(
            layout_in(&text, "dev").windows[0].tabs[0].root.panes()[0]
                .cwd
                .is_some()
        );

        // In a `[layouts]` table too.
        let src = concat!(
            "[layouts]\n# The dev one.\ndev = { tabs = [{}] } # old\nx = { tabs = [{}] }\n\n",
            "[mouse]\ncopy_on_select = false\n",
        );
        let text = edited(src, |e| assert!(e.set_layout("dev", &table)));
        assert!(
            text.starts_with(concat!(
                "[layouts]\nx = { tabs = [{}] }\n\n",
                "# The dev one.\n# old\n[layouts.dev]\n"
            )),
            "{text}"
        );

        // `layouts` that is not a table is left alone.
        let mut editor = ConfigEditor::parse("layouts = 3 # mine\n").unwrap();
        assert!(!editor.set_layout("new", &table));
        assert_eq!(editor.text(), "layouts = 3 # mine\n");
    }

    #[test]
    fn changing_a_value_keeps_everything_else() {
        let src = "\
# my config
theme = \"meltty-dark\"   # the theme

[window]
# see-through
opacity = 0.9 # fancy
columns = 100

[font]
size = 13.0
";
        let out = edited(src, |e| e.set(&["window", "opacity"], &float(0.5)));
        assert_eq!(out, src.replace("opacity = 0.9", "opacity = 0.5"));
    }

    #[test]
    fn new_values_go_into_their_table_or_a_new_one_at_the_end() {
        let src = "[window]\ncolumns = 100\n\n[font]\nsize = 13.0\n";
        let out = edited(src, |e| {
            e.set(&["window", "opacity"], &float(0.5));
            e.set(&["tabs", "position"], &string("bottom"));
            e.set(&["colors", "normal", "red"], &string("#ff0000"));
        });
        assert_eq!(
            out,
            "[window]\ncolumns = 100\nopacity = 0.5\n\n[font]\nsize = 13.0\n\n\
             [tabs]\nposition = \"bottom\"\n\n[colors.normal]\nred = \"#ff0000\"\n"
        );
    }

    #[test]
    fn top_level_values_go_below_the_header_and_before_the_first_table() {
        let src = "# header\n# more\n\n# the window\n[window]\ncolumns = 100\n";
        let out = edited(src, |e| e.set(&["theme"], &string("Dracula")));
        assert_eq!(
            out,
            "# header\n# more\n\ntheme = \"Dracula\"\n\n# the window\n[window]\ncolumns = 100\n"
        );
        // Reset, the file is as it was.
        assert_eq!(edited(&out, |e| assert!(e.remove(&["theme"]))), src);
        // The next one goes after it.
        let out = edited(&out, |e| e.set(&["hotkey"], &string("f12")));
        assert!(
            out.contains("theme = \"Dracula\"\nhotkey = \"f12\"\n\n# the window\n"),
            "{out}"
        );
        // Comments right above the table are the table's.
        let src = "# the window\n[window]\ncolumns = 100\n";
        let out = edited(src, |e| e.set(&["theme"], &string("Dracula")));
        assert_eq!(out, format!("theme = \"Dracula\"\n\n{src}"));
        // Without comments.
        let out = edited("[window]\ncolumns = 100\n", |e| {
            e.set(&["theme"], &string("Dracula"))
        });
        assert_eq!(out, "theme = \"Dracula\"\n\n[window]\ncolumns = 100\n");
        // An array of tables first.
        let src = "# triggers\n\n[[triggers]]\nregex = \"x\"\n\n[window]\ncolumns = 1\n";
        let out = edited(src, |e| e.set(&["theme"], &string("Dracula")));
        assert_eq!(
            out,
            "# triggers\n\ntheme = \"Dracula\"\n\n[[triggers]]\nregex = \"x\"\n\n[window]\ncolumns = 1\n"
        );
    }

    #[test]
    fn dotted_and_inline_tables_keep_their_form() {
        let src = "window.opacity = 0.9\nfont = { size = 12.0 }\n";
        let out = edited(src, |e| {
            e.set(&["window", "blur"], &toml::Value::Boolean(true));
            e.set(&["font", "size"], &float(14.0));
            e.set(&["font", "family"], &string("Menlo"));
        });
        assert_eq!(
            out,
            "window.opacity = 0.9\nwindow.blur = true\nfont = { size = 14.0, family = \"Menlo\" }\n"
        );
    }

    #[test]
    fn inline_tables_keep_their_spacing() {
        let src = "keybindings = { \"cmd+d\" = \"new_tab\" }\n";
        let out = edited(src, |e| {
            e.set_binding(combo("cmd+e"), Some(&Action::SplitRight), Platform::MacOs)
        });
        assert_eq!(
            out,
            "keybindings = { \"cmd+d\" = \"new_tab\", macos = { \"cmd+e\" = \"split_right\" } }\n"
        );
        // Removing the last entry: the one before it is last now.
        let out = edited(&out, |e| {
            assert!(e.remove(&["keybindings", "macos", "cmd+e"]));
        });
        assert_eq!(out, src);
        let out = edited("font = { size = 12.0, family = \"Menlo\" }\n", |e| {
            assert!(e.remove(&["font", "family"]));
        });
        assert_eq!(out, "font = { size = 12.0 }\n");
        // Spacing of the user's own is kept.
        let out = edited("font = {size = 12.0}\n", |e| {
            e.set(&["font", "family"], &string("Menlo"));
        });
        assert_eq!(out, "font = {size = 12.0, family = \"Menlo\"}\n");
    }

    #[test]
    fn tables_are_merged_key_by_key() {
        let src = "[window.padding]\nx = 1 # left and right\ny = 2\n";
        let mut padding = toml::Table::new();
        padding.insert("x".into(), float(3.0));
        padding.insert("y".into(), float(2.0));
        let out = edited(src, |e| {
            e.set(&["window", "padding"], &toml::Value::Table(padding.clone()))
        });
        assert_eq!(out, "[window.padding]\nx = 3.0 # left and right\ny = 2.0\n");
        // A single number becomes a table.
        let out = edited("[window]\npadding = 8\n", |e| {
            e.set(&["window", "padding"], &toml::Value::Table(padding))
        });
        assert_eq!(out, "[window]\npadding = { x = 3.0, y = 2.0 }\n");
    }

    #[test]
    fn a_default_value_removes_the_key() {
        let src = "[window]\nopacity = 0.5\ncolumns = 100\n";
        let default = float(1.0);
        let out = edited(src, |e| {
            e.set_option(&["window", "opacity"], Some(&float(1.0)), Some(&default))
        });
        assert_eq!(out, "[window]\ncolumns = 100\n");
        // f32 precision: 0.2 from the schema equals 0.2 from the user.
        let out = edited("[panes]\ndim_inactive = 0.2\n", |e| {
            let default = float(0.2f32 as f64);
            e.set_option(
                &["panes", "dim_inactive"],
                Some(&float(0.2)),
                Some(&default),
            )
        });
        assert_eq!(out, "");
        let out = edited(src, |e| e.set_option(&["window", "opacity"], None, None));
        assert_eq!(out, "[window]\ncolumns = 100\n");
    }

    #[test]
    fn removing_the_last_key_removes_the_table() {
        let src = "theme = \"x\"\n\n[window]\nopacity = 0.5\n\n[font]\nsize = 13.0\n";
        let out = edited(src, |e| assert!(e.remove(&["window", "opacity"])));
        assert_eq!(out, "theme = \"x\"\n\n[font]\nsize = 13.0\n");
        let out = edited("[colors.normal]\nred = \"#ff0000\"\n", |e| {
            assert!(e.remove(&["colors", "normal", "red"]));
        });
        assert_eq!(out, "");
        let out = edited("font = { size = 12.0 }\n", |e| {
            assert!(e.remove(&["font", "size"]));
        });
        assert_eq!(out, "");
        let mut editor = ConfigEditor::parse(src).unwrap();
        assert!(!editor.remove(&["window", "columns"]));
        assert!(!editor.remove(&["nope", "nothing"]));
        assert!(!editor.remove(&["theme", "deeper"]));
        assert_eq!(editor.text(), src);
    }

    #[test]
    fn comments_above_a_removed_key_are_kept() {
        let src = "[window]\n# keep me\nopacity = 0.5\ncolumns = 100\n";
        let out = edited(src, |e| assert!(e.remove(&["window", "opacity"])));
        assert_eq!(out, "[window]\n# keep me\ncolumns = 100\n");

        // The last key: the comments go before the next table.
        let src = "[window]\ncolumns = 100\n# keep me\nopacity = 0.5\n\n[font]\nsize = 13.0\n";
        let out = edited(src, |e| assert!(e.remove(&["window", "opacity"])));
        assert_eq!(
            out,
            "[window]\ncolumns = 100\n# keep me\n\n[font]\nsize = 13.0\n"
        );

        // The last key of the file: at the end.
        let src = "[window]\ncolumns = 100\n# keep me\nopacity = 0.5\n";
        let out = edited(src, |e| assert!(e.remove(&["window", "opacity"])));
        assert_eq!(out, "[window]\ncolumns = 100\n# keep me\n");

        // A table removed as empty keeps the comments on its header.
        let src = "# my settings\n[window]\nopacity = 0.5\n\n[font]\nsize = 13.0\n";
        let out = edited(src, |e| assert!(e.remove(&["window", "opacity"])));
        assert_eq!(out, "# my settings\n\n[font]\nsize = 13.0\n");
        let src = "# my settings\n[window]\nopacity = 0.5\n";
        let out = edited(src, |e| assert!(e.remove(&["window", "opacity"])));
        assert_eq!(out, "# my settings\n");
    }

    #[test]
    fn carried_comments_keep_their_blank_lines() {
        let src = "[window]\n# one\n\n# two\nopacity = 0.5\n\n[font]\nsize = 13.0\n";
        let out = edited(src, |e| assert!(e.remove(&["window", "opacity"])));
        assert_eq!(out, "# one\n\n# two\n\n[font]\nsize = 13.0\n");
    }

    #[test]
    fn the_example_config_is_given_back_whole_after_a_reset() {
        for platform in Platform::ALL {
            let example = crate::default_config_toml_for(platform);
            for path in [
                &["font", "ligatures"][..],
                &["theme"],
                &["window", "opacity"],
            ] {
                let value = match path {
                    [_, "ligatures"] => toml::Value::Boolean(false),
                    [_, "opacity"] => float(0.5),
                    _ => string("nord"),
                };
                // Set, written, read again (the comments now sit on the
                // new key or table), then reset.
                let set = edited(&example, |e| e.set(path, &value));
                assert!(set.starts_with(&example), "{path:?}");
                let reset = edited(&set, |e| assert!(e.remove(path)));
                assert_eq!(reset, example, "{path:?} on {platform:?}");
            }
        }
    }

    #[test]
    fn line_endings_and_the_byte_order_mark_are_kept() {
        let src = "\u{feff}# crlf\r\n[window]\r\ncolumns = 100\r\n";
        let out = edited(src, |e| e.set(&["window", "opacity"], &float(0.5)));
        assert_eq!(
            out,
            "\u{feff}# crlf\r\n[window]\r\ncolumns = 100\r\nopacity = 0.5\r\n"
        );
        // Unchanged is unchanged, byte for byte.
        assert_eq!(edited(src, |_| {}), src);
        // Errors are found where they are.
        let err = ConfigEditor::parse("\u{feff}[window]\r\nopacity = = 1\r\n").unwrap_err();
        let ConfigError::Syntax { diagnostic, .. } = err else {
            panic!("{err:?}");
        };
        assert_eq!(diagnostic.location.map(|l| l.line), Some(2));
    }

    #[test]
    fn comment_only_files_get_new_settings_below() {
        let src = "# everything commented out\n# [window]\n# opacity = 1.0\n";
        let out = edited(src, |e| e.set(&["window", "opacity"], &float(0.5)));
        assert_eq!(out, format!("{src}\n[window]\nopacity = 0.5\n"));
        let out = edited(src, |e| e.set(&["theme"], &string("Nord")));
        assert_eq!(out, format!("{src}theme = \"Nord\"\n"));
    }

    #[test]
    fn tables_are_set_in_order_and_keep_their_form() {
        let entries = |mode: Option<&str>, dark: Option<&str>| {
            vec![
                ("mode", mode.map(|m| toml::Value::String(m.into()))),
                ("light", None),
                ("dark", dark.map(|d| toml::Value::String(d.into()))),
            ]
        };
        // A value becomes an inline table in its place, comments kept.
        let src = "# mine\ntheme = \"Nord\" # cold\n\n[font]\nsize = 14.0\n";
        let out = edited(src, |e| {
            e.set_table(&["theme"], &entries(Some("dark"), Some("Nord")))
        });
        assert_eq!(
            out,
            "# mine\ntheme = { mode = \"dark\", dark = \"Nord\" } # cold\n\n[font]\nsize = 14.0\n"
        );
        // An existing table is set key by key.
        let out = edited(&out, |e| {
            e.set_table(&["theme"], &entries(None, Some("Nord")))
        });
        assert_eq!(
            out,
            "# mine\ntheme = { dark = \"Nord\" } # cold\n\n[font]\nsize = 14.0\n"
        );
        let out = edited("theme = { mode = \"dark\", dark = \"Nord\" }\n", |e| {
            e.set_table(&["theme"], &entries(Some("dark"), None))
        });
        assert_eq!(out, "theme = { mode = \"dark\" }\n", "spaced as before");
        let src = "[theme]\nmode = \"light\" # pinned\nlight = \"Dayfox\"\n";
        let out = edited(src, |e| {
            e.set_table(&["theme"], &entries(Some("dark"), Some("Nord")))
        });
        assert_eq!(
            out, "[theme]\nmode = \"dark\" # pinned\ndark = \"Nord\"\n",
            "a table with a header keeps it"
        );
        // Nothing left: the table goes.
        let out = edited(&out, |e| e.set_table(&["theme"], &entries(None, None)));
        assert_eq!(out, "");
        let out = edited("theme = \"Nord\"\n", |e| {
            e.set_table(&["theme"], &entries(None, None))
        });
        assert_eq!(out, "");
        // A new one goes with the top-level values, below the file's
        // header as a new top-level value does; removing it gives the file
        // back.
        let src = "# mine\n\n[font]\nsize = 14.0\n";
        let out = edited(src, |e| {
            e.set_table(&["theme"], &entries(Some("light"), None))
        });
        assert_eq!(
            out,
            "# mine\n\ntheme = { mode = \"light\" }\n\n[font]\nsize = 14.0\n"
        );
        let out = edited(&out, |e| e.set_table(&["theme"], &entries(None, None)));
        assert_eq!(out, src);
    }

    #[test]
    fn an_emptied_table_keeps_the_comments_in_it_and_above_it() {
        let reset =
            |key: &'static str| move |e: &mut ConfigEditor| e.set_table(&["theme"], &[(key, None)]);
        let rest = "\n[window]\nopacity = 0.5\n";
        // As removing the last key of any table does.
        let src = format!("# about font\n[font]\n# the size I like\nsize = 15.0\n{rest}");
        let generic = edited(&src, |e| {
            e.remove(&["font", "size"]);
        });
        assert_eq!(generic, format!("# about font\n# the size I like\n{rest}"));
        let src = format!("# about theme\n[theme]\n# the dark one I like\ndark = \"Nord\"\n{rest}");
        assert_eq!(
            edited(&src, reset("dark")),
            format!("# about theme\n# the dark one I like\n{rest}")
        );
        // Key by key.
        let src =
            format!("[theme]\n# why dark\nmode = \"dark\"\n# why nord\ndark = \"Nord\"\n{rest}");
        let out = edited(&src, reset("mode"));
        assert_eq!(
            out,
            format!("[theme]\n# why dark\n# why nord\ndark = \"Nord\"\n{rest}")
        );
        assert_eq!(
            edited(&out, reset("dark")),
            format!("# why dark\n# why nord\n{rest}")
        );
        // Dotted keys.
        let src = format!(
            "# why dark\ntheme.mode = \"dark\" # pinned\n# why nord\ntheme.dark = \"Nord\"\n{rest}"
        );
        let out = edited(&src, reset("mode"));
        assert_eq!(
            out,
            format!("# why dark\n# why nord\ntheme.dark = \"Nord\"\n{rest}")
        );
        assert_eq!(
            edited(&out, reset("dark")),
            format!("# why dark\n# why nord\n{rest}")
        );
        // An inline table goes as a value: the comments above it stay.
        let src = format!("# about theme\ntheme = {{ dark = \"Nord\" }} # cold\n{rest}");
        assert_eq!(
            edited(&src, reset("dark")),
            format!("# about theme\n{rest}")
        );
        // CRLF line endings stay, through a table and back.
        let src = "# mine\r\n[theme]\r\n# why\r\nmode = \"dark\"\r\n";
        let nord = Some(toml::Value::String("Nord".into()));
        let out = edited(src, |e| e.set_table(&["theme"], &[("dark", nord)]));
        assert_eq!(out, format!("{src}dark = \"Nord\"\r\n"));
        let out = edited(&out, |e| {
            e.set_table(&["theme"], &[("mode", None), ("dark", None)])
        });
        assert_eq!(out, "# mine\r\n# why\r\n");
    }

    #[test]
    fn values_get_back_out() {
        let editor = ConfigEditor::parse(
            "theme = \"Nord\"\n[window]\npadding = { x = 1, y = 2 }\n[font]\nfeatures = [\"+ss01\"]\n",
        )
        .unwrap();
        assert_eq!(editor.get(&["theme"]), Some(string("Nord")));
        let padding = editor.get(&["window", "padding"]).unwrap();
        assert_eq!(padding.get("y"), Some(&toml::Value::Integer(2)));
        assert_eq!(
            editor.get(&["font", "features"]),
            Some(toml::Value::Array(vec![string("+ss01")]))
        );
        assert!(editor.get(&["font"]).unwrap().is_table());
        assert_eq!(editor.get(&["window", "opacity"]), None);
    }

    #[test]
    fn syntax_errors_have_a_location() {
        let err = ConfigEditor::parse("[window]\nopacity = = 1\n").unwrap_err();
        let ConfigError::Syntax { diagnostic, .. } = err else {
            panic!("{err:?}");
        };
        assert_eq!(diagnostic.location.map(|l| l.line), Some(2));
        assert!(
            diagnostic.message.starts_with("invalid TOML"),
            "{}",
            diagnostic.message
        );
    }

    #[test]
    fn special_keys_are_quoted() {
        let out = edited("", |e| e.set(&["keybindings", "cmd+,"], &string("new_tab")));
        assert_eq!(out, "[keybindings]\n\"cmd+,\" = \"new_tab\"\n");
        let loaded = parse_for(&out, Platform::MacOs).unwrap();
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    }

    fn combo(s: &str) -> KeyCombo {
        s.parse().unwrap()
    }

    /// The effective binding of `c` after loading `src` on `platform`.
    fn bound(src: &str, c: &str, platform: Platform) -> Option<Action> {
        let loaded = parse_for(src, platform).unwrap();
        assert!(
            loaded.diagnostics.is_empty(),
            "{:?}\n{src}",
            loaded.diagnostics
        );
        loaded
            .config
            .keybindings
            .get(&combo(c))
            .map(|b| b.action.clone())
    }

    #[test]
    fn bindings_go_to_the_platform_table() {
        let out = edited("", |e| {
            e.set_binding(combo("cmd+y"), Some(&Action::SplitRight), Platform::MacOs);
            e.set_binding(
                combo("ctrl+shift+1"),
                Some(&Action::GotoTab(1)),
                Platform::Linux,
            );
        });
        assert_eq!(
            out,
            "[keybindings.macos]\n\"cmd+y\" = \"split_right\"\n\n\
             [keybindings.linux]\n\"ctrl+shift+1\" = { goto_tab = 1 }\n"
        );
        assert_eq!(
            bound(&out, "cmd+y", Platform::MacOs),
            Some(Action::SplitRight)
        );
        assert_eq!(bound(&out, "cmd+y", Platform::Linux), None);
        assert_eq!(
            bound(&out, "ctrl+shift+1", Platform::Linux),
            Some(Action::GotoTab(1))
        );
    }

    #[test]
    fn unbinding_a_default_writes_none_and_rebinding_removes_it() {
        let mac = Platform::MacOs;
        let d = combo("cmd+d");
        let default = bound("", "cmd+d", mac).expect("cmd+d has a default");
        let out = edited("", |e| e.set_binding(d, None, mac));
        assert_eq!(out, "[keybindings.macos]\n\"cmd+d\" = \"none\"\n");
        assert_eq!(bound(&out, "cmd+d", mac), None);
        // Back to the default: the entry goes.
        let out = edited(&out, |e| e.set_binding(d, Some(&default), mac));
        assert_eq!(out, "");
        // Unbinding a combo that is not bound writes nothing.
        let out = edited("", |e| e.set_binding(combo("cmd+alt+ctrl+j"), None, mac));
        assert_eq!(out, "");
    }

    #[test]
    fn existing_entries_keep_their_spelling_and_place() {
        let src = "[keybindings.linux]\n# mine\n\"super+d\" = \"split_down\"\n\"ctrl+shift+e\" = \"split_right\"\n";
        let out = edited(src, |e| {
            e.set_binding(combo("super+d"), Some(&Action::NewTab), Platform::Linux);
        });
        assert_eq!(out, src.replace("\"split_down\"", "\"new_tab\""));
        // Matching is by combo, not by spelling.
        let out = edited(src, |e| {
            e.set_binding(combo("cmd+d"), Some(&Action::Copy), Platform::Linux);
        });
        assert_eq!(out, src.replace("\"split_down\"", "\"copy\""));
    }

    #[test]
    fn shared_entries_are_overridden_per_platform() {
        let src = "[keybindings]\n\"ctrl+shift+e\" = \"split_right\"\n";
        let linux = Platform::Linux;
        let e_combo = combo("ctrl+shift+e");
        // Setting what the shared entry says writes nothing.
        let out = edited(src, |e| {
            e.set_binding(e_combo, Some(&Action::SplitRight), linux)
        });
        assert_eq!(out, src);
        let out = edited(src, |e| {
            e.set_binding(e_combo, Some(&Action::SplitDown), linux)
        });
        assert_eq!(
            out,
            format!("{src}\n[keybindings.linux]\n\"ctrl+shift+e\" = \"split_down\"\n")
        );
        assert_eq!(bound(&out, "ctrl+shift+e", linux), Some(Action::SplitDown));
        assert_eq!(
            bound(&out, "ctrl+shift+e", Platform::MacOs),
            Some(Action::SplitRight)
        );
        // Reset: back to the default (here: not bound), without touching
        // the shared entry the other platform uses.
        let default = bound("", "ctrl+shift+e", linux);
        let out = edited(&out, |e| e.reset_binding(e_combo, linux));
        assert_eq!(bound(&out, "ctrl+shift+e", linux), default);
        assert!(out.starts_with(src), "{out}");
        assert_eq!(
            bound(&out, "ctrl+shift+e", Platform::MacOs),
            Some(Action::SplitRight)
        );
    }

    #[test]
    fn reset_removes_the_platform_entry() {
        let src = "[keybindings.macos]\n\"cmd+t\" = \"none\"\n";
        let out = edited(src, |e| e.reset_binding(combo("cmd+t"), Platform::MacOs));
        assert_eq!(out, "");
        assert_eq!(bound(&out, "cmd+t", Platform::MacOs), Some(Action::NewTab));
    }

    #[test]
    fn without_defaults_every_binding_is_written() {
        let src = "keybindings_inherit_defaults = false\n";
        let mut editor = ConfigEditor::parse(src).unwrap();
        assert!(!editor.inherits_default_bindings());
        editor.set_binding(combo("cmd+t"), Some(&Action::NewTab), Platform::MacOs);
        let out = editor.text();
        assert_eq!(
            out,
            format!("{src}\n[keybindings.macos]\n\"cmd+t\" = \"new_tab\"\n")
        );
        assert_eq!(bound(&out, "cmd+t", Platform::MacOs), Some(Action::NewTab));
        let inside = ConfigEditor::parse("[keybindings]\nkeybindings_inherit_defaults = false\n");
        assert!(!inside.unwrap().inherits_default_bindings());
        assert!(ConfigEditor::parse("").unwrap().inherits_default_bindings());
    }

    #[test]
    fn send_text_bindings_round_trip() {
        let action = Action::SendText("\u{1b}b".into());
        let out = edited("", |e| {
            e.set_binding(combo("alt+left"), Some(&action), Platform::Linux)
        });
        assert_eq!(bound(&out, "alt+left", Platform::Linux), Some(action));
    }

    // ---------------------------------------------------------- files

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn edit_config_file_writes_only_the_change() {
        let dir = temp();
        let path = dir.path().join("meltty.toml");
        let src = "# mine\n[window]\nopacity = 0.9\n";
        fs::write(&path, src).unwrap();
        let text = edit_config_file(&path, |e| e.set(&["window", "opacity"], &float(0.5))).unwrap();
        assert_eq!(text, "# mine\n[window]\nopacity = 0.5\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        // No temporary files are left behind.
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["meltty.toml"]);
    }

    #[test]
    fn a_missing_file_is_created_with_a_header() {
        let dir = temp();
        let path = dir.path().join("sub").join("meltty.toml");
        // Nothing to change: nothing written.
        edit_config_file(&path, |e| {
            e.remove(&["window", "opacity"]);
        })
        .unwrap();
        assert!(!path.exists());
        let text = edit_config_file(&path, |e| e.set(&["theme"], &string("dracula"))).unwrap();
        assert_eq!(text, format!("{NEW_FILE_HEADER}theme = \"dracula\"\n"));
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        let loaded = parse_for(&text, Platform::Linux).unwrap();
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        let text = edit_config_file(&path, |e| e.set(&["window", "opacity"], &float(0.5))).unwrap();
        assert_eq!(
            text,
            format!("{NEW_FILE_HEADER}theme = \"dracula\"\n\n[window]\nopacity = 0.5\n")
        );
        // A table first, then a top-level value: below the header too.
        fs::remove_file(&path).unwrap();
        edit_config_file(&path, |e| e.set(&["font", "size"], &float(15.0))).unwrap();
        let text = edit_config_file(&path, |e| e.set(&["theme"], &string("dracula"))).unwrap();
        assert_eq!(
            text,
            format!("{NEW_FILE_HEADER}\ntheme = \"dracula\"\n\n[font]\nsize = 15.0\n")
        );
    }

    #[test]
    fn an_invalid_file_is_not_overwritten() {
        let dir = temp();
        let path = dir.path().join("meltty.toml");
        let src = "[window\nopacity = 0.9\n";
        fs::write(&path, src).unwrap();
        let err = edit_config_file(&path, |e| e.set(&["theme"], &string("Nord"))).unwrap_err();
        let EditError::Config(ConfigError::Syntax {
            path: Some(p),
            diagnostic,
        }) = err
        else {
            panic!("{err:?}");
        };
        assert_eq!(p, path);
        assert_eq!(diagnostic.location.map(|l| l.line), Some(1));
        assert_eq!(fs::read_to_string(&path).unwrap(), src);
    }

    #[test]
    fn a_crlf_file_with_nothing_to_change_is_not_written() {
        let dir = temp();
        let path = dir.path().join("meltty.toml");
        let src = "[window]\r\nopacity = 0.5\r\n";
        fs::write(&path, src).unwrap();
        // The text read back with the same line endings: equal, so
        // nothing is written.
        let text = edit_config_file(&path, |e| e.set(&["window", "opacity"], &float(0.5))).unwrap();
        assert_eq!(text, src);
        let text =
            edit_config_file(&path, |e| e.set(&["window", "opacity"], &float(0.75))).unwrap();
        assert_eq!(text, "[window]\r\nopacity = 0.75\r\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_written_through() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = temp();
        let dotfiles = dir.path().join("dotfiles");
        fs::create_dir(&dotfiles).unwrap();
        let real = dotfiles.join("meltty.toml");
        fs::write(&real, "[window]\nopacity = 0.9\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let config = dir.path().join("config");
        fs::create_dir(&config).unwrap();
        // A relative link to a link.
        let middle = config.join("middle.toml");
        symlink("../dotfiles/meltty.toml", &middle).unwrap();
        let path = config.join("meltty.toml");
        symlink("middle.toml", &path).unwrap();
        assert_eq!(
            resolve_symlinks(&path).unwrap(),
            config.join("../dotfiles/meltty.toml")
        );

        edit_config_file(&path, |e| e.set(&["window", "opacity"], &float(0.5))).unwrap();
        assert!(
            fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(
            fs::symlink_metadata(&middle)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(&real).unwrap(),
            "[window]\nopacity = 0.5\n"
        );
        let mode = fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "permissions are kept");
        // The temporary file was made next to the target.
        assert_eq!(fs::read_dir(&dotfiles).unwrap().count(), 1);

        // A symlink loop is an error, not a hang.
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        symlink(&b, &a).unwrap();
        symlink(&a, &b).unwrap();
        assert!(resolve_symlinks(&a).is_err());
        assert!(edit_config_file(&a, |e| e.set(&["theme"], &string("Nord"))).is_err());
    }

    #[test]
    fn writes_are_atomic() {
        // A reader never sees a partial file: the new contents appear in
        // one rename. Check that the old file is replaced (a new inode)
        // rather than truncated and rewritten in place.
        let dir = temp();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "theme = \"Nord\"\n").unwrap();
        let reader = fs::File::open(&path).unwrap();
        write_atomically(&path, b"theme = \"Dracula\"\n").unwrap();
        let mut old = String::new();
        io::Read::read_to_string(&mut &reader, &mut old).unwrap();
        assert_eq!(old, "theme = \"Nord\"\n", "the open file is untouched");
        assert_eq!(fs::read_to_string(&path).unwrap(), "theme = \"Dracula\"\n");
    }

    #[test]
    fn external_changes_are_kept() {
        let dir = temp();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "[window]\nopacity = 0.9\n").unwrap();
        edit_config_file(&path, |e| e.set(&["window", "opacity"], &float(0.5))).unwrap();
        // Someone edits the file in an editor…
        fs::write(
            &path,
            "[window]\nopacity = 0.5\n\n[font]\nsize = 15.0 # big\n",
        )
        .unwrap();
        // …and the next edit from the settings window keeps that.
        let text =
            edit_config_file(&path, |e| e.set(&["tabs", "position"], &string("bottom"))).unwrap();
        assert_eq!(
            text,
            "[window]\nopacity = 0.5\n\n[font]\nsize = 15.0 # big\n\n[tabs]\nposition = \"bottom\"\n"
        );
    }

    #[test]
    fn a_change_during_the_edit_starts_it_over() {
        let dir = temp();
        let path = dir.path().join("meltty.toml");
        fs::write(&path, "[window]\nopacity = 0.9\n").unwrap();
        let mut calls = 0;
        let text = edit_config_file(&path, |e| {
            calls += 1;
            if calls == 1 {
                // Another program writes between our read and our write.
                fs::write(&path, "[window]\nopacity = 0.9\ncolumns = 120\n").unwrap();
            }
            e.set(&["window", "opacity"], &float(0.5));
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(text, "[window]\nopacity = 0.5\ncolumns = 120\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);

        // A file that never holds still is left alone.
        let mut n = 0;
        let err = edit_config_file(&path, |e| {
            n += 1;
            fs::write(&path, format!("[window]\ncolumns = {}\n", 100 + n)).unwrap();
            e.set(&["theme"], &string("Nord"));
        })
        .unwrap_err();
        assert!(matches!(err, EditError::Busy { .. }), "{err:?}");
    }
}
