//! The directory of the image viewer's links, `icat` and `imgcat` (the
//! `meltty` binary under other names), which meltty appends to the `PATH`
//! of every program it runs: inside meltty `icat photo.png` works with
//! nothing installed, and a user's own `icat` or `imgcat` earlier in
//! `PATH` still wins. Where the links are is in the "Building and
//! installing" section of `docs/ARCHITECTURE.md`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Where the links may be, relative to the directory of the running
/// binary (links resolved): in the app bundle, in a Linux install
/// (`PREFIX/bin/meltty` and `PREFIX/lib/meltty/bin`), next to a build in
/// a checkout.
pub const CANDIDATES: &[&str] = &["../Resources/bin", "../lib/meltty/bin", "meltty-bin"];

/// The links' directory of this meltty, looked up once; `None` when it
/// has none (a plain `cargo build`), and then nothing is added to `PATH`.
pub fn installed() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let dir = find(&exe);
        match &dir {
            Some(dir) => log::debug!("icat and imgcat: {}", dir.display()),
            None => log::debug!("icat and imgcat: no links next to {}", exe.display()),
        }
        dir
    })
    .as_deref()
}

/// The links' directory for the binary at `exe`: the first of the
/// [`CANDIDATES`] that holds an `icat` or `imgcat` leading to a file
/// (not a dangling link), with links resolved.
pub fn find(exe: &Path) -> Option<PathBuf> {
    let exe = exe.canonicalize().ok()?;
    let base = exe.parent()?;
    CANDIDATES.iter().find_map(|candidate| {
        let dir = base.join(candidate).canonicalize().ok()?;
        let viewer = |name| dir.join(name).is_file();
        (viewer("icat") || viewer("imgcat")).then_some(dir)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("meltty-bin-dir-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    /// An executable at `path` and links to it named `icat` and `imgcat`
    /// in `links`, written as `target`.
    fn layout(path: &Path, links: &Path, target: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::create_dir_all(links).unwrap();
        symlink(target, links.join("icat")).unwrap();
        symlink(target, links.join("imgcat")).unwrap();
    }

    #[test]
    fn app_bundle() {
        let root = scratch("bundle");
        let contents = root.join("meltty.app/Contents");
        let exe = contents.join("MacOS/meltty");
        layout(&exe, &contents.join("Resources/bin"), "../../MacOS/meltty");
        assert_eq!(find(&exe), Some(contents.join("Resources/bin")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn linux_install_also_through_a_link_to_the_binary() {
        let root = scratch("install");
        let exe = root.join("usr/bin/meltty");
        layout(
            &exe,
            &root.join("usr/lib/meltty/bin"),
            "../../../bin/meltty",
        );
        assert_eq!(find(&exe), Some(root.join("usr/lib/meltty/bin")));
        // Started through a link elsewhere (~/bin/meltty): the binary's
        // own directory counts.
        let elsewhere = root.join("home/bin");
        std::fs::create_dir_all(&elsewhere).unwrap();
        symlink(&exe, elsewhere.join("meltty")).unwrap();
        assert_eq!(
            find(&elsewhere.join("meltty")),
            Some(root.join("usr/lib/meltty/bin"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn checkout_build() {
        let root = scratch("checkout");
        let exe = root.join("target/debug/meltty");
        layout(&exe, &root.join("target/debug/meltty-bin"), "../meltty");
        assert_eq!(find(&exe), Some(root.join("target/debug/meltty-bin")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_empty_or_dangling_is_none() {
        let root = scratch("none");
        let exe = root.join("bin/meltty");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(&exe, "").unwrap();
        assert_eq!(find(&exe), None, "no directory");
        std::fs::create_dir_all(root.join("lib/meltty/bin")).unwrap();
        assert_eq!(find(&exe), None, "empty directory");
        symlink("../../../bin/gone", root.join("lib/meltty/bin/icat")).unwrap();
        assert_eq!(find(&exe), None, "dangling link");
        assert_eq!(find(&root.join("bin/gone")), None, "no binary");
        let _ = std::fs::remove_dir_all(&root);
    }
}
