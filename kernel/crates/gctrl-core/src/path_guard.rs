//! Path checks for kernel routes that read or write files for an HTTP caller.
//!
//! The vault page routes, board import and export, RSS ingest and the
//! `gh`/`wrangler` passthrough all take paths from a request. Each of them
//! resolves the path with [`canonicalize_lenient`] and then applies the
//! checks below, so a symlink or a `..` component cannot move the access
//! outside the directory the operator configured.

use std::path::{Component, Path, PathBuf};

/// Directories under the home directory that may hold a vault even though
/// they sit inside `~/Library`: iCloud Drive and the File Provider mounts
/// (Dropbox, Google Drive, OneDrive), plus the desktop app's default vault.
const LIBRARY_VAULT_LOCATIONS: &[&[&str]] = &[
    &["Mobile Documents"],
    &["CloudStorage"],
    &["Application Support", "gctrl-desktop"],
];

/// System directories that never hold a vault.
const SYSTEM_DIRS: &[&str] = &[
    "/etc",
    "/private/etc",
    "/System",
    "/Library",
    "/usr",
    "/bin",
    "/sbin",
    "/var/root",
    "/private/var/root",
    "/dev",
    "/proc",
    "/sys",
    "/boot",
    "/root",
];

/// File names that coding agents load as instructions when they start in a
/// directory. Kernel routes do not write them.
const AGENT_INSTRUCTION_FILES: &[&str] =
    &["claude.md", "claude.local.md", "agents.md", "gemini.md"];

/// The current user's home directory, canonicalized when it exists.
pub fn home_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    let home = PathBuf::from(home);
    Some(std::fs::canonicalize(&home).unwrap_or(home))
}

/// Parse `rel` as a path relative to some root. Refuses an empty path, an
/// absolute path, a `..` component and a NUL byte. `.` components are dropped.
pub fn relative_path(rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() {
        return Err("path is empty".into());
    }
    if rel.contains('\0') {
        return Err("path contains a NUL byte".into());
    }
    let mut out = PathBuf::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => return Err("path must not contain `..`".into()),
            Component::RootDir | Component::Prefix(_) => return Err("path must be relative".into()),
        }
    }
    if out.as_os_str().is_empty() {
        return Err("path is empty".into());
    }
    Ok(out)
}

/// True when any component of `path` starts with `.` (`.git`, `.ssh`,
/// `.claude`, ...).
pub fn has_hidden_component(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(part) => part.to_string_lossy().starts_with('.'),
        _ => false,
    })
}

/// True when the path's extension is `.md`, ignoring case.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("md"))
}

/// True when the file name is one that coding agents load as instructions
/// (`CLAUDE.md`, `AGENTS.md`, ...).
pub fn is_agent_instruction_file(path: &Path) -> bool {
    path.file_name().is_some_and(|n| {
        let n = n.to_string_lossy().to_ascii_lowercase();
        AGENT_INSTRUCTION_FILES.contains(&n.as_str())
    })
}

/// Canonicalize `path`, resolving symlinks in every ancestor that exists and
/// appending the components that do not exist yet. Refuses a relative path
/// and a `..` among the components that do not exist.
pub fn canonicalize_lenient(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{} is not an absolute path", path.display()));
    }
    let mut existing = path.to_path_buf();
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    loop {
        match std::fs::canonicalize(&existing) {
            Ok(canon) => {
                let mut out = canon;
                for part in missing.iter().rev() {
                    out.push(part);
                }
                return Ok(out);
            }
            Err(_) => {
                let name = match existing.components().next_back() {
                    Some(Component::Normal(name)) => name.to_os_string(),
                    Some(Component::CurDir) => std::ffi::OsString::new(),
                    Some(Component::ParentDir) => {
                        return Err(format!(
                            "{} has `..` after a component that does not exist",
                            path.display()
                        ))
                    }
                    _ => return Err(format!("cannot resolve {}", path.display())),
                };
                if !name.is_empty() {
                    missing.push(name);
                }
                if !existing.pop() {
                    return Err(format!("cannot resolve {}", path.display()));
                }
            }
        }
    }
}

/// Why `path` holds credentials or tool configuration, or `None`.
///
/// `path` and `home` are canonical. Under the home directory this covers
/// every top-level hidden entry (`~/.ssh`, `~/.config`, `~/.zshrc`, ...) and
/// `~/Library` except the vault locations in [`LIBRARY_VAULT_LOCATIONS`]
/// (`~/Library/LaunchAgents`, `~/Library/Keychains` and the kernel's own data
/// directory are covered).
pub fn credential_location_reason(path: &Path, home: Option<&Path>) -> Option<String> {
    let home = home?;
    let rel = path.strip_prefix(home).ok()?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let first = parts.first()?;
    if first.starts_with('.') {
        return Some(format!(
            "{} is inside a hidden directory of the home directory, which holds credentials and tool configuration",
            path.display()
        ));
    }
    if first == "Library" {
        let allowed = LIBRARY_VAULT_LOCATIONS.iter().any(|loc| {
            parts.len() > loc.len() && loc.iter().zip(parts.iter().skip(1)).all(|(a, b)| a == b)
        });
        if !allowed {
            return Some(format!(
                "{} is inside ~/Library, which holds credentials, login items and application state",
                path.display()
            ));
        }
    }
    None
}

/// Why `root` cannot be a vault or board directory, or `None`.
///
/// `root` and `home` are canonical. Refuses the filesystem root, the home
/// directory and its ancestors, system directories, and credential locations
/// (see [`credential_location_reason`]).
pub fn unsafe_root_reason(root: &Path, home: Option<&Path>) -> Option<String> {
    if root.parent().is_none() {
        return Some("the filesystem root cannot be a vault directory".into());
    }
    if let Some(home) = home {
        if home.starts_with(root) {
            return Some(format!(
                "{} is the home directory or one of its ancestors",
                root.display()
            ));
        }
    }
    if SYSTEM_DIRS.iter().any(|d| root.starts_with(d)) {
        return Some(format!("{} is a system directory", root.display()));
    }
    credential_location_reason(root, home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_path_refuses_escapes() {
        assert!(relative_path("../x.md").is_err());
        assert!(relative_path("a/../../x.md").is_err());
        assert!(relative_path("/etc/passwd").is_err());
        assert!(relative_path("").is_err());
        assert!(relative_path(".").is_err());
        assert!(relative_path("a\0b").is_err());
        assert_eq!(relative_path("./a/b.md").unwrap(), PathBuf::from("a/b.md"));
    }

    #[test]
    fn hidden_and_markdown_checks() {
        assert!(has_hidden_component(Path::new("a/.git/config")));
        assert!(has_hidden_component(Path::new(".env")));
        assert!(!has_hidden_component(Path::new("a/b.md")));
        assert!(is_markdown(Path::new("a/B.MD")));
        assert!(!is_markdown(Path::new("a/b.md.sh")));
        assert!(!is_markdown(Path::new("a/md")));
        assert!(is_agent_instruction_file(Path::new("repo/CLAUDE.md")));
        assert!(is_agent_instruction_file(Path::new("Agents.md")));
        assert!(!is_agent_instruction_file(Path::new("notes/claude.md.bak")));
    }

    #[test]
    fn canonicalize_lenient_resolves_symlinks_and_appends_missing() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, dir.path().join("link")).unwrap();
        let canon_real = std::fs::canonicalize(&real).unwrap();
        #[cfg(unix)]
        assert_eq!(
            canonicalize_lenient(&dir.path().join("link/new/x.md")).unwrap(),
            canon_real.join("new/x.md")
        );
        assert!(canonicalize_lenient(&dir.path().join("missing/../x")).is_err());
        assert!(canonicalize_lenient(Path::new("relative/x")).is_err());
    }

    #[test]
    fn unsafe_roots_are_refused() {
        let home = Path::new("/Users/op");
        let h = Some(home);
        assert!(unsafe_root_reason(Path::new("/"), h).is_some());
        assert!(unsafe_root_reason(Path::new("/Users"), h).is_some());
        assert!(unsafe_root_reason(home, h).is_some());
        assert!(unsafe_root_reason(Path::new("/etc"), h).is_some());
        assert!(unsafe_root_reason(Path::new("/private/etc/ssh"), h).is_some());
        assert!(unsafe_root_reason(Path::new("/Users/op/.ssh"), h).is_some());
        assert!(unsafe_root_reason(Path::new("/Users/op/.config/gh"), h).is_some());
        assert!(unsafe_root_reason(Path::new("/Users/op/Library/LaunchAgents"), h).is_some());
        assert!(unsafe_root_reason(Path::new("/Users/op/Library"), h).is_some());
        assert!(
            unsafe_root_reason(Path::new("/Users/op/Library/Application Support/gctrl"), h)
                .is_some()
        );
    }

    #[test]
    fn vault_roots_under_home_are_accepted() {
        let home = Path::new("/Users/op");
        let h = Some(home);
        for ok in [
            "/Users/op/workspaces/vault",
            "/Users/op/Library/Application Support/gctrl-desktop/vault",
            "/Users/op/Library/Mobile Documents/iCloud~md~obsidian/Documents/notes",
            "/Users/op/Library/CloudStorage/Dropbox/vault",
            "/private/var/folders/xy/T/.tmpAbc",
            "/tmp/vault",
        ] {
            assert_eq!(unsafe_root_reason(Path::new(ok), h), None, "{ok}");
        }
    }
}
