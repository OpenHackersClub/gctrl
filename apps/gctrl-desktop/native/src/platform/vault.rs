//! The vault the bundled kernel serves (desktop-gpui.md § Login Item and
//! vault, rule 2): `GCTRL_BOARD_DIR`, else the stored choice in
//! `vault-config.json`, else a folder picker on first launch. The JSON shape
//! matches `apps/gctrl-desktop/src/main/vault-config.ts`, so an Electron
//! install upgrades without asking again.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CONFIG_FILE: &str = "vault-config.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultConfig {
    pub vault_path: String,
    #[serde(default)]
    pub configured_at: String,
}

pub fn read(data_dir: &Path) -> Option<VaultConfig> {
    let raw = std::fs::read_to_string(data_dir.join(CONFIG_FILE)).ok()?;
    let cfg: VaultConfig = serde_json::from_str(&raw).ok()?;
    (!cfg.vault_path.is_empty()).then_some(cfg)
}

pub fn write(data_dir: &Path, cfg: &VaultConfig) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let text = serde_json::to_string_pretty(cfg).map_err(std::io::Error::other)?;
    std::fs::write(data_dir.join(CONFIG_FILE), text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// Use this directory.
    Dir(PathBuf),
    /// Nothing set or stored: ask with a folder picker.
    Ask,
}

/// The vault without asking, or [`Resolved::Ask`].
pub fn resolve(env_override: Option<&str>, data_dir: &Path) -> Resolved {
    if let Some(v) = env_override.map(str::trim).filter(|v| !v.is_empty()) {
        return Resolved::Dir(PathBuf::from(v));
    }
    match read(data_dir) {
        Some(cfg) => Resolved::Dir(PathBuf::from(cfg.vault_path)),
        None => Resolved::Ask,
    }
}

/// Store the picker's choice. With no choice, the default vault is used
/// for this launch and the next launch asks again.
pub fn choose(data_dir: &Path, chosen: Option<PathBuf>, default_vault: &Path) -> PathBuf {
    match chosen {
        Some(dir) => {
            let cfg = VaultConfig {
                vault_path: dir.display().to_string(),
                configured_at: chrono::Utc::now()
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            };
            if let Err(e) = write(data_dir, &cfg) {
                log::warn!("vault-config.json not written: {e}");
            }
            dir
        }
        None => default_vault.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_override_wins() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve(Some("/v"), tmp.path()),
            Resolved::Dir(PathBuf::from("/v"))
        );
        assert_eq!(resolve(Some("  "), tmp.path()), Resolved::Ask);
    }

    #[test]
    fn reads_the_electron_shape() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join(CONFIG_FILE),
            r#"{ "vaultPath": "/Users/me/vault", "configuredAt": "2026-01-01T00:00:00.000Z" }"#,
        )
        .unwrap();
        assert_eq!(
            resolve(None, tmp.path()),
            Resolved::Dir(PathBuf::from("/Users/me/vault"))
        );
    }

    #[test]
    fn a_corrupt_or_empty_config_asks_again() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(CONFIG_FILE), "{not json").unwrap();
        assert_eq!(resolve(None, tmp.path()), Resolved::Ask);
        std::fs::write(tmp.path().join(CONFIG_FILE), r#"{"vaultPath":""}"#).unwrap();
        assert_eq!(resolve(None, tmp.path()), Resolved::Ask);
    }

    #[test]
    fn choosing_stores_the_choice_and_declining_uses_the_default() {
        let tmp = tempfile::tempdir().unwrap();
        let got = choose(tmp.path(), Some("/picked".into()), Path::new("/default"));
        assert_eq!(got, PathBuf::from("/picked"));
        assert_eq!(read(tmp.path()).unwrap().vault_path, "/picked");
        let tmp2 = tempfile::tempdir().unwrap();
        assert_eq!(
            choose(tmp2.path(), None, Path::new("/default")),
            PathBuf::from("/default")
        );
        assert_eq!(resolve(None, tmp2.path()), Resolved::Ask);
    }
}
