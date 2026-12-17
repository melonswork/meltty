//! The documentation that ships with meltty, for the Help menu: the
//! README, the configuration reference and the feature list, found next
//! to the program. [`Doc::path`] looks in the app bundle's
//! `Contents/Resources/doc` (macOS), `share/doc/meltty` of the prefix the
//! binary is installed in (Linux) and, in a source checkout, the
//! checkout.

use std::path::{Path, PathBuf};

/// A document of Help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doc {
    /// The README: what meltty is and how to use it.
    Readme,
    /// The configuration reference.
    Config,
    /// What meltty can do, and what it leaves out.
    Features,
}

impl Doc {
    /// Where the file is, below the documentation directory.
    fn relative(self) -> &'static str {
        match self {
            Doc::Readme => "README.md",
            Doc::Config => "docs/CONFIG.md",
            Doc::Features => "docs/FEATURES.md",
        }
    }

    /// The name of the tab that shows it.
    pub fn title(self) -> &'static str {
        match self {
            Doc::Readme => "README",
            Doc::Config => "Configuration Reference",
            Doc::Features => "Features",
        }
    }

    /// The file, if it is installed.
    pub fn path(self) -> Option<PathBuf> {
        self.path_in(&roots())
    }

    fn path_in(self, roots: &[PathBuf]) -> Option<PathBuf> {
        roots
            .iter()
            .map(|root| root.join(self.relative()))
            .find(|path| path.is_file())
    }
}

/// The directories that may hold the documentation, best first.
fn roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(exe) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.canonicalize().ok())
        && let Some(bin) = exe.parent()
    {
        // meltty.app/Contents/MacOS/meltty and PREFIX/bin/meltty.
        roots.push(bin.join("../Resources/doc"));
        roots.push(bin.join("../share/doc/meltty"));
    }
    // A build in a source checkout.
    roots.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    roots
}

/// The pager's command line without the arguments that go to the end of
/// the text (`+G`): a document is read from its top.
pub fn from_the_top(pager: &[String]) -> Vec<String> {
    pager.iter().filter(|a| *a != "+G").cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_is_found_in_the_first_directory_that_has_it() {
        let dir = std::env::temp_dir().join(format!("meltty-docs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/docs")).unwrap();
        std::fs::create_dir_all(dir.join("b/docs")).unwrap();
        std::fs::write(dir.join("a/README.md"), "a").unwrap();
        std::fs::write(dir.join("b/README.md"), "b").unwrap();
        std::fs::write(dir.join("b/docs/CONFIG.md"), "b").unwrap();
        let roots = [dir.join("a"), dir.join("b")];
        assert_eq!(Doc::Readme.path_in(&roots), Some(dir.join("a/README.md")));
        assert_eq!(
            Doc::Config.path_in(&roots),
            Some(dir.join("b/docs/CONFIG.md"))
        );
        assert_eq!(Doc::Features.path_in(&roots), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_checkout_has_the_documents() {
        for doc in [Doc::Readme, Doc::Config, Doc::Features] {
            assert!(doc.path().is_some(), "{doc:?}");
        }
    }

    #[test]
    fn a_pager_starts_at_the_top() {
        let pager = ["less", "-R", "+G"].map(str::to_owned);
        assert_eq!(from_the_top(&pager), ["less", "-R"]);
    }
}
