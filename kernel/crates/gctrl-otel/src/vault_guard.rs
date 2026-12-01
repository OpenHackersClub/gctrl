//! Path resolution for the routes that read and write vault files:
//! `/api/vault/*`, `/api/board/import`, `/api/board/export` and
//! `/api/rss/poll`.
//!
//! - A vault root is an existing absolute directory that is not `/`, the
//!   home directory or an ancestor of it, a system directory, or a
//!   credential location (`~/.ssh`, `~/.config`, `~/Library/LaunchAgents`,
//!   ...; see [`path_guard::unsafe_root_reason`]).
//! - A page path is relative, has no `..` and no hidden component, and names
//!   a `.md` file. Page writes skip agent instruction files (`CLAUDE.md`,
//!   `AGENTS.md`).
//! - Both are canonicalized, so a symlink inside the vault cannot point the
//!   access outside it.
//! - Board import and export and RSS ingest work only inside the board
//!   directory or a registered vault mount.

use std::path::{Path, PathBuf};

use gctrl_core::path_guard;

/// Whether a page is read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Write,
}

/// A mount name is one path component: it names a directory under the
/// vault root in `/api/sync/vault/*`.
pub(crate) fn check_mount_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if valid {
        Ok(())
    } else {
        Err(format!(
            "mount name {name:?} must be 1-64 letters, digits, `_`, `-` or `.`, starting with a letter or digit"
        ))
    }
}

/// Canonical form of a vault or board root, or why it cannot serve as one.
pub(crate) fn check_root(root: &str) -> Result<PathBuf, String> {
    let p = Path::new(root);
    if !p.is_absolute() {
        return Err(format!("vault root {root:?} is not an absolute path"));
    }
    let canon =
        std::fs::canonicalize(p).map_err(|_| format!("vault root {root:?} does not exist"))?;
    if !canon.is_dir() {
        return Err(format!("vault root {root:?} is not a directory"));
    }
    if let Some(reason) = path_guard::unsafe_root_reason(&canon, path_guard::home_dir().as_deref())
    {
        return Err(format!("vault root refused: {reason}"));
    }
    Ok(canon)
}

/// Resolve page `rel` under mount root `root` to a canonical file path.
pub(crate) fn resolve_page(root: &str, rel: &str, access: Access) -> Result<PathBuf, String> {
    let root = check_root(root)?;
    let rel = path_guard::relative_path(rel)?;
    check_page_name(&rel, access)?;
    let resolved = path_guard::canonicalize_lenient(&root.join(&rel))?;
    let inside = resolved
        .strip_prefix(&root)
        .map_err(|_| "path resolves outside the mount root".to_string())?;
    // The symlink target is subject to the same rules as the requested name.
    check_page_name(inside, access)?;
    Ok(resolved)
}

fn check_page_name(rel: &Path, access: Access) -> Result<(), String> {
    if path_guard::has_hidden_component(rel) {
        return Err("path must not contain hidden components".into());
    }
    if !path_guard::is_markdown(rel) {
        return Err("only .md pages are readable and writable through the vault API".into());
    }
    if access == Access::Write && path_guard::is_agent_instruction_file(rel) {
        return Err(format!(
            "{} is an agent instruction file; edit it outside the kernel",
            rel.display()
        ));
    }
    Ok(())
}

/// The canonical roots board import and export and RSS ingest may use: the
/// board directory plus every registered mount whose root passes
/// [`check_root`].
pub(crate) fn configured_roots(
    board_dir: Option<&Path>,
    mounts: &[gctrl_core::VaultMount],
) -> Vec<PathBuf> {
    board_dir
        .map(|p| p.to_string_lossy().into_owned())
        .into_iter()
        .chain(mounts.iter().map(|m| m.root_path.clone()))
        .filter_map(|r| check_root(&r).ok())
        .collect()
}

/// Resolve directory `dir` and require it inside one of `roots`, with no
/// hidden component below the root. The directory may not exist yet.
pub(crate) fn confine_dir(dir: &str, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let p = Path::new(dir);
    if !p.is_absolute() {
        return Err(format!("{dir:?} is not an absolute path"));
    }
    let resolved = path_guard::canonicalize_lenient(p)?;
    for root in roots {
        if let Ok(inside) = resolved.strip_prefix(root) {
            if path_guard::has_hidden_component(inside) {
                return Err(format!(
                    "{dir:?} has a hidden component below the vault root"
                ));
            }
            return Ok(resolved);
        }
    }
    Err(format!(
        "{dir:?} is outside the board directory and every registered vault mount; \
         register it with `gctrl vault mount` first"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_names_are_single_components() {
        assert!(check_mount_name("kb").is_ok());
        assert!(check_mount_name("UBER").is_ok());
        assert!(check_mount_name("gctrl-board-md-Ab1_x.y").is_ok());
        for bad in [
            "",
            "..",
            "../..",
            "a/b",
            ".hidden",
            "-x",
            "a b",
            &"x".repeat(65),
        ] {
            assert!(check_mount_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn roots_must_exist_and_be_absolute() {
        let dir = tempfile::tempdir().unwrap();
        assert!(check_root(&dir.path().to_string_lossy()).is_ok());
        assert!(check_root("relative/root").is_err());
        assert!(check_root("/definitely/not/here").is_err());
        assert!(check_root("/").is_err());
        assert!(check_root("/etc").is_err());
        if let Some(home) = path_guard::home_dir() {
            assert!(check_root(&home.to_string_lossy()).is_err());
        }
    }

    #[test]
    fn pages_must_be_markdown_without_hidden_components() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        assert!(resolve_page(&root, "notes/a.md", Access::Write).is_ok());
        assert!(resolve_page(&root, "notes/a.txt", Access::Read).is_err());
        assert!(resolve_page(&root, "notes/a.plist", Access::Write).is_err());
        assert!(resolve_page(&root, ".claude/agents/x.md", Access::Write).is_err());
        assert!(resolve_page(&root, "repo/.git/x.md", Access::Read).is_err());
        assert!(resolve_page(&root, "CLAUDE.md", Access::Write).is_err());
        assert!(resolve_page(&root, "sub/AGENTS.md", Access::Write).is_err());
        assert!(resolve_page(&root, "CLAUDE.md", Access::Read).is_ok());
        assert!(resolve_page(&root, "../x.md", Access::Read).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_escape_the_root() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.md"), "s").unwrap();
        std::fs::write(outside.path().join("secret.txt"), "s").unwrap();
        let vault = tempfile::tempdir().unwrap();
        let root = vault.path().to_string_lossy().into_owned();
        std::os::unix::fs::symlink(outside.path(), vault.path().join("out")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.md"),
            vault.path().join("link.md"),
        )
        .unwrap();
        std::fs::write(vault.path().join("real.txt"), "x").unwrap();
        std::os::unix::fs::symlink(vault.path().join("real.txt"), vault.path().join("alias.md"))
            .unwrap();

        assert!(resolve_page(&root, "out/secret.md", Access::Read).is_err());
        assert!(resolve_page(&root, "out/new.md", Access::Write).is_err());
        assert!(resolve_page(&root, "link.md", Access::Read).is_err());
        // A link inside the vault to a non-Markdown file is refused too.
        assert!(resolve_page(&root, "alias.md", Access::Read).is_err());
    }

    #[test]
    fn dirs_are_confined_to_configured_roots() {
        let vault = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let roots = vec![std::fs::canonicalize(vault.path()).unwrap()];
        let inside = vault.path().join("export/new");
        assert!(confine_dir(&inside.to_string_lossy(), &roots).is_ok());
        assert!(confine_dir(&vault.path().to_string_lossy(), &roots).is_ok());
        assert!(confine_dir(&other.path().to_string_lossy(), &roots).is_err());
        let hidden = vault.path().join(".claude/agents");
        assert!(confine_dir(&hidden.to_string_lossy(), &roots).is_err());
        let escape = vault.path().join("missing/../../x");
        assert!(confine_dir(&escape.to_string_lossy(), &roots).is_err());
        assert!(confine_dir("relative", &roots).is_err());
        assert!(confine_dir(&vault.path().to_string_lossy(), &[]).is_err());
    }
}
