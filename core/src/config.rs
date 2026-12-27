use crate::error::Result;
use crate::models::{
    AccountProvider, AccountSummary, CachedCatalog, PatchVaultConfig, StoredAccount,
};
use std::fs;
use std::path::{Path, PathBuf};

const APP_DIR_NAME: &str = "patchvault";

#[derive(Debug, Clone)]
pub struct Storage {
    pub data_dir: PathBuf,
}

impl Storage {
    pub fn new(override_dir: Option<PathBuf>) -> Result<Self> {
        let data_dir = match override_dir {
            Some(dir) => dir,
            None => default_data_dir(),
        };
        fs::create_dir_all(&data_dir)?;
        fs::create_dir_all(data_dir.join("cache"))?;
        Ok(Self { data_dir })
    }

    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.json")
    }

    pub fn credentials_path(&self) -> PathBuf {
        self.data_dir.join("credentials.json")
    }

    pub fn catalog_cache_path(&self) -> PathBuf {
        self.data_dir.join("cache").join("catalog.json")
    }

    pub fn downloads_cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("downloads")
    }

    pub fn load_config(&self) -> Result<PatchVaultConfig> {
        let path = self.config_path();
        if !path.exists() {
            return Ok(PatchVaultConfig::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save_config(&self, config: &PatchVaultConfig) -> Result<()> {
        let json = serde_json::to_string_pretty(config)?;
        write_atomic(&self.config_path(), json.as_bytes(), false)
    }

    pub fn load_accounts(&self) -> Result<Vec<StoredAccount>> {
        let path = self.credentials_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save_accounts(&self, accounts: &[StoredAccount]) -> Result<()> {
        let json = serde_json::to_string_pretty(accounts)?;
        write_atomic(&self.credentials_path(), json.as_bytes(), true)
    }

    pub fn upsert_account(&self, account: StoredAccount) -> Result<AccountSummary> {
        let mut accounts = self.load_accounts()?;
        if let Some(existing) = accounts.iter_mut().find(|a| {
            a.provider == account.provider
                && (a.provider != AccountProvider::Custom || a.label == account.label)
        }) {
            *existing = account.clone();
        } else {
            accounts.push(account.clone());
        }
        self.save_accounts(&accounts)?;
        Ok(summarize_account(&account))
    }

    pub fn remove_account(&self, provider: &AccountProvider, label: Option<&str>) -> Result<bool> {
        let mut accounts = self.load_accounts()?;
        let before = accounts.len();
        accounts.retain(|a| {
            if &a.provider != provider {
                return true;
            }
            if let Some(target_label) = label {
                a.label != target_label
            } else {
                false
            }
        });
        let removed = accounts.len() < before;
        if removed {
            self.save_accounts(&accounts)?;
        }
        Ok(removed)
    }

    pub fn find_account(&self, provider: &AccountProvider) -> Result<Option<StoredAccount>> {
        let accounts = self.load_accounts()?;
        Ok(accounts.into_iter().find(|a| &a.provider == provider))
    }

    pub fn find_account_for_url(&self, target_url: &str) -> Result<Option<StoredAccount>> {
        let Ok(parsed) = url::Url::parse(target_url) else {
            return Ok(None);
        };
        let Some(host) = parsed.host_str() else {
            return Ok(None);
        };
        let host_lower = host.to_ascii_lowercase();
        let accounts = self.load_accounts()?;
        for account in accounts {
            let domains = if account.domains.is_empty() {
                account.provider.default_domains()
            } else {
                account.domains.clone()
            };
            if domains.iter().any(|d| {
                let d = d.to_ascii_lowercase();
                host_lower == d || host_lower.ends_with(&format!(".{d}"))
            }) {
                return Ok(Some(account));
            }
        }
        Ok(None)
    }

    pub fn list_account_summaries(&self) -> Result<Vec<AccountSummary>> {
        Ok(self
            .load_accounts()?
            .iter()
            .map(summarize_account)
            .collect())
    }

    pub fn load_catalog_cache(&self) -> Result<CachedCatalog> {
        let path = self.catalog_cache_path();
        if !path.exists() {
            return Ok(CachedCatalog::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save_catalog_cache(&self, cache: &CachedCatalog) -> Result<()> {
        let json = serde_json::to_string_pretty(cache)?;
        write_atomic(&self.catalog_cache_path(), json.as_bytes(), false)
    }
}

pub fn summarize_account(account: &StoredAccount) -> AccountSummary {
    let auth_kind = if account.bearer_token.is_some() {
        "token"
    } else if account.cookie_header.is_some() {
        "session_cookie"
    } else {
        "none"
    };
    AccountSummary {
        provider: account.provider.clone(),
        display_name: account.provider.display_name().to_string(),
        label: account.label.clone(),
        email: account.email.clone(),
        signed_in: account.bearer_token.is_some() || account.cookie_header.is_some(),
        auth_kind: auth_kind.to_string(),
        domains: if account.domains.is_empty() {
            account.provider.default_domains()
        } else {
            account.domains.clone()
        },
        updated_at: account.updated_at,
    }
}

fn default_data_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("PATCHVAULT_DATA_DIR") {
        if !explicit.trim().is_empty() {
            return PathBuf::from(explicit);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join(APP_DIR_NAME);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join(APP_DIR_NAME);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join(APP_DIR_NAME);
    }
    PathBuf::from(".").join(format!(".{APP_DIR_NAME}"))
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8], secret: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = secret;
    fs::rename(&tmp, path)?;
    Ok(())
}
