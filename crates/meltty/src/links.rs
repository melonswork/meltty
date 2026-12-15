//! Opening links: what a click on an OSC 8 hyperlink, a URL or a file
//! path in the text opens, and the checks before it does.
//!
//! The text comes from programs (and through them from anywhere), so a
//! link opens only if it is:
//!
//! - an `http`, `https`, `ftp` or `mailto` URL without spaces or control
//!   characters, at most [`MAX_URI`] bytes long, or
//! - a `file:` URL on this machine, or a file path in the text (relative
//!   to the pane's working directory, `~` for the home directory, an
//!   editor-style `:line:column` suffix ignored), that exists.
//!
//! Files that would run something when opened (executables, app bundles,
//! scripts) are revealed in the file manager instead of opened.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use meltty_input::Modifiers;

/// Whether `mods` (the modifiers held with the mouse) pick links:
/// `url_modifier` held and nothing else but Shift. An empty
/// `url_modifier` makes plain clicks open links.
pub fn modifier_held(mods: Modifiers, url_modifier: Modifiers) -> bool {
    mods.contains(url_modifier) && (mods - url_modifier - Modifiers::SHIFT).is_empty()
}

/// Whether links take the mouse from a program that asked for mouse
/// reports (`reporting`): only when a modifier is needed to pick them,
/// since plain clicks belong to the program.
pub fn over_reporting(reporting: bool, url_modifier: Modifiers) -> bool {
    !reporting || !url_modifier.is_empty()
}

/// The longest link opened, in bytes.
pub const MAX_URI: usize = 4096;

/// What a link opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A web or mail URL, for the default browser or mail program.
    Url(String),
    /// A file or directory, for its default application.
    Open(PathBuf),
    /// A file that would run something: shown in the file manager.
    Reveal(PathBuf),
}

/// Schemes opened as URLs.
const URL_SCHEMES: [&str; 4] = ["http", "https", "ftp", "mailto"];

/// The scheme of `uri` (lowercase), if it starts with one.
fn scheme(uri: &str) -> Option<String> {
    let (scheme, _) = uri.split_once(':')?;
    let mut chars = scheme.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    valid.then(|| scheme.to_ascii_lowercase())
}

/// What opening the link `uri` (an OSC 8 hyperlink or a URL in the text)
/// does, or `None` if it must not open. `is_local` says whether a host
/// name of a `file:` URL is this machine.
pub fn uri_target(uri: &str, is_local: impl Fn(&str) -> bool) -> Option<Target> {
    if uri.len() > MAX_URI || uri.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let scheme = scheme(uri)?;
    if URL_SCHEMES.contains(&scheme.as_str()) {
        return Some(Target::Url(uri.to_owned()));
    }
    if scheme != "file" {
        return None;
    }
    let rest = &uri["file:".len()..];
    let path = match rest.strip_prefix("//") {
        Some(rest) => {
            let (host, path) = rest.split_at(rest.find('/')?);
            if !host.is_empty() && !is_local(host) {
                return None;
            }
            path
        }
        None => rest,
    };
    // A query or fragment is not part of the path.
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let path = PathBuf::from(OsString::from_vec(percent_decode(path)?));
    if !path.is_absolute() {
        return None;
    }
    file_target(path)
}

/// What clicking the file path `text` found in a pane's text opens:
/// relative to `cwd`, `~/` from `home`, a `:line` or `:line:column`
/// suffix dropped. `None` unless the file exists.
pub fn path_target(text: &str, cwd: Option<&Path>, home: Option<&Path>) -> Option<Target> {
    if text.len() > MAX_URI || text.chars().any(char::is_control) {
        return None;
    }
    let mut candidates = vec![text];
    let mut rest = text;
    for _ in 0..2 {
        match rest.rsplit_once(':') {
            Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => {
                candidates.push(head);
                rest = head;
            }
            _ => break,
        }
    }
    candidates.into_iter().find_map(|candidate| {
        let path = if let Some(tail) = candidate.strip_prefix("~/") {
            home?.join(tail)
        } else if candidate == "~" {
            home?.to_path_buf()
        } else {
            let path = Path::new(candidate);
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                cwd?.join(path)
            }
        };
        file_target(path)
    })
}

/// [`Target::Open`] for a file that exists, [`Target::Reveal`] if opening
/// it would run something.
fn file_target(path: PathBuf) -> Option<Target> {
    let meta = std::fs::metadata(&path).ok()?;
    Some(if launches(&path, &meta) {
        Target::Reveal(path)
    } else {
        Target::Open(path)
    })
}

/// Extensions of files and bundles that run something when opened.
const LAUNCHING: [&str; 16] = [
    "app",
    "applescript",
    "bundle",
    "command",
    "desktop",
    "jar",
    "mpkg",
    "pkg",
    "prefpane",
    "saver",
    "scpt",
    "scptd",
    "terminal",
    "tool",
    "webloc",
    "workflow",
];

/// Whether opening `path` would run something: an executable file or a
/// bundle or script type the desktop runs.
fn launches(path: &Path, meta: &std::fs::Metadata) -> bool {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if extension.is_some_and(|e| LAUNCHING.contains(&e.as_str())) {
        return true;
    }
    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

/// `%XX` escapes decoded; `None` for a malformed escape.
fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Open `target` with the desktop.
pub fn open(target: &Target) -> std::io::Result<()> {
    match target {
        Target::Url(url) => crate::platform::open_url(url),
        Target::Open(path) => crate::platform::open_path(path),
        Target::Reveal(path) => crate::platform::reveal_path(path),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_link_modifier() {
        let cmd = Modifiers::SUPER;
        assert!(modifier_held(cmd, cmd));
        assert!(modifier_held(cmd | Modifiers::SHIFT, cmd), "Shift is free");
        assert!(!modifier_held(Modifiers::empty(), cmd));
        assert!(!modifier_held(cmd | Modifiers::ALT, cmd));
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        assert!(modifier_held(ctrl_shift, ctrl_shift));
        assert!(!modifier_held(Modifiers::CTRL, ctrl_shift));
        // "none": plain clicks.
        let none = Modifiers::empty();
        assert!(modifier_held(none, none));
        assert!(!modifier_held(Modifiers::CTRL, none));
        assert!(over_reporting(false, none));
        assert!(!over_reporting(true, none));
        assert!(over_reporting(true, cmd));
    }

    fn local(host: &str) -> bool {
        host == "here"
    }

    #[test]
    fn web_and_mail_urls_open() {
        for uri in [
            "https://example.com/a?b=c#d",
            "HTTP://EXAMPLE.COM",
            "ftp://ftp.example.com/x",
            "mailto:ann@example.com",
        ] {
            assert_eq!(
                uri_target(uri, local),
                Some(Target::Url(uri.to_owned())),
                "{uri}"
            );
        }
    }

    #[test]
    fn other_schemes_and_odd_uris_do_not() {
        for uri in [
            "javascript:alert(1)",
            "ssh://host",
            "x-apple.systempreferences:com.apple",
            "vscode://file/etc/passwd",
            "https://exa mple.com",
            "https://example.com/\x07",
            "-flag",
            "",
            ":nothing",
            "relative/path",
        ] {
            assert_eq!(uri_target(uri, local), None, "{uri:?}");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_URI));
        assert_eq!(uri_target(&long, local), None);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("meltty-links-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn file_urls_on_this_machine_that_exist() {
        let dir = scratch("file-urls");
        let file = dir.join("a b.txt");
        fs::write(&file, "x").expect("write");
        let path = file.to_str().expect("utf-8");
        let encoded = path.replace(' ', "%20");
        let open = Some(Target::Open(file.clone()));
        assert_eq!(uri_target(&format!("file://{encoded}"), local), open);
        assert_eq!(uri_target(&format!("file://here{encoded}"), local), open);
        assert_eq!(uri_target(&format!("file:{encoded}"), local), open);
        assert_eq!(uri_target(&format!("file://{encoded}#top"), local), open);
        assert_eq!(
            uri_target(&format!("file://elsewhere{encoded}"), local),
            None
        );
        assert_eq!(uri_target(&format!("file://{encoded}.gone"), local), None);
        assert_eq!(uri_target("file://here", local), None, "no path");
        assert_eq!(uri_target("file:///tmp/%zz", local), None, "bad escape");
        assert_eq!(uri_target("file:///tmp/%2", local), None, "short escape");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_that_would_run_are_revealed() {
        let dir = scratch("launch");
        let script = dir.join("run");
        fs::write(&script, "#!/bin/sh\n").expect("write");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod");
        let app = dir.join("Thing.app");
        fs::create_dir(&app).expect("mkdir");
        let command = dir.join("x.command");
        fs::write(&command, "").expect("write");
        for path in [&script, &app, &command] {
            let uri = format!("file://{}", path.display());
            assert_eq!(
                uri_target(&uri, local),
                Some(Target::Reveal(path.clone())),
                "{uri}"
            );
        }
        // A plain directory opens.
        let uri = format!("file://{}", dir.display());
        assert_eq!(uri_target(&uri, local), Some(Target::Open(dir.clone())));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_in_the_text() {
        let dir = scratch("paths");
        fs::create_dir_all(dir.join("src")).expect("mkdir");
        let main = dir.join("src/main.rs");
        fs::write(&main, "fn main() {}").expect("write");
        let open = Some(Target::Open(main.clone()));
        let cwd = Some(dir.as_path());
        assert_eq!(path_target("src/main.rs", cwd, None), open);
        assert_eq!(
            path_target("./src/main.rs:12", cwd, None),
            Some(Target::Open(dir.join("./src/main.rs")))
        );
        assert_eq!(path_target("src/main.rs:12:5", cwd, None), open);
        assert_eq!(path_target("~/src/main.rs", None, cwd), open);
        assert_eq!(
            path_target(main.to_str().expect("utf-8"), None, None),
            open,
            "absolute"
        );
        assert_eq!(path_target("src/gone.rs", cwd, None), None);
        assert_eq!(path_target("src/main.rs", None, None), None, "no cwd");
        assert_eq!(path_target("src/main.rs:x", cwd, None), None);
        assert_eq!(path_target("src/main.rs\x1b", cwd, None), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
