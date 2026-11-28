use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ai::providers::ProviderId;
use crate::auth::{try_refresh_oauth_token_blocking, OAuthTokenStore};
use crate::paths;

const ENDPOINT_KEY_PREFIX: &str = "endpoint:";
const CONTEXT_WINDOW_KEY_PREFIX: &str = "context_window:";
const MIN_STORED_CONTEXT_WINDOW: usize = 4_096;

/// Storage for API keys indexed by provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialStore {
    #[serde(flatten)]
    keys: HashMap<String, String>,
}

impl CredentialStore {
    pub(crate) fn path() -> PathBuf {
        paths::config_dir().join("tokens").join("credentials.json")
    }

    pub fn path_for_home(home_dir: &Path) -> PathBuf {
        home_dir
            .join(".mitsuro")
            .join("tokens")
            .join("credentials.json")
    }

    pub fn load() -> Result<Self> {
        let path = Self::path();
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let contents = fs::read_to_string(path)?;
        let store: CredentialStore = serde_json::from_str(&contents)?;
        Ok(store)
    }

    pub fn load_for_home(home_dir: &Path) -> Result<Self> {
        let path = Self::path_for_home(home_dir);
        Self::load_from_path(&path)
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        self.save_to_path(&path)
    }

    /// Uses atomic write-to-temp-file-then-rename to prevent corruption.
    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let temp_path = path.with_extension("tmp");
        let contents = serde_json::to_string_pretty(self)?;
        fs::write(&temp_path, contents)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(metadata) = fs::metadata(&temp_path) {
                let mut permissions = metadata.permissions();
                permissions.set_mode(0o600);
                fs::set_permissions(&temp_path, permissions)
                    .map_err(|e| anyhow::anyhow!("Failed to set secure file permissions: {}", e))?;
                tracing::debug!("Set 0o600 permissions on credentials temp file");
            } else {
                tracing::warn!(
                    "Could not get metadata for credentials temp file, permissions not set"
                );
            }
        }

        fs::rename(&temp_path, path)?;

        #[cfg(windows)]
        {
            tracing::warn!(
                "Windows: File permissions not set - credentials may be accessible to other users"
            );
        }

        tracing::debug!("Credentials saved atomically to {:?}", path);
        Ok(())
    }

    pub fn save_for_home(&self, home_dir: &Path) -> Result<()> {
        let path = Self::path_for_home(home_dir);
        self.save_to_path(&path)
    }

    pub fn get(&self, provider: &ProviderId) -> Option<&String> {
        self.keys.get(provider.storage_key())
    }

    pub fn set(&mut self, provider: ProviderId, key: String) {
        self.keys.insert(provider.storage_key().to_string(), key);
    }

    pub fn has_key(&self, provider: &ProviderId) -> bool {
        self.keys
            .get(provider.storage_key())
            .is_some_and(|key| !key.trim().is_empty())
    }

    fn endpoint_storage_key(provider: &ProviderId) -> String {
        format!("{ENDPOINT_KEY_PREFIX}{}", provider.storage_key())
    }

    /// Read a saved base URL for a local or self-hosted provider.
    pub fn get_endpoint(&self, provider: &ProviderId) -> Option<&String> {
        self.keys
            .get(&Self::endpoint_storage_key(provider))
            .filter(|value| !value.trim().is_empty())
    }

    /// Persist a normalized base URL for a local or self-hosted provider.
    pub fn set_endpoint(&mut self, provider: ProviderId, base_url: String) {
        self.keys
            .insert(Self::endpoint_storage_key(&provider), base_url);
    }

    /// Remove the saved base URL for a local or self-hosted provider.
    pub fn remove_endpoint(&mut self, provider: &ProviderId) {
        self.keys.remove(&Self::endpoint_storage_key(provider));
    }

    /// Resolve a local provider's active base URL from stored config or its
    /// environment variable override. Returns `None` when not explicitly configured.
    pub fn resolve_endpoint(&self, provider: &ProviderId) -> Option<String> {
        if !provider.is_local() {
            return None;
        }
        if let Some(stored) = self.get_endpoint(provider) {
            return Some(stored.clone());
        }
        provider.endpoint_env_var().and_then(|var| {
            std::env::var(var)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
    }

    pub fn has_endpoint(&self, provider: &ProviderId) -> bool {
        self.resolve_endpoint(provider).is_some()
    }

    fn context_window_storage_key(provider: &ProviderId) -> String {
        format!("{CONTEXT_WINDOW_KEY_PREFIX}{}", provider.storage_key())
    }

    /// Read a saved per-provider context window cap for a local provider.
    pub fn get_context_window(&self, provider: &ProviderId) -> Option<usize> {
        if !provider.is_local() {
            return None;
        }
        self.keys
            .get(&Self::context_window_storage_key(provider))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|&limit| limit >= MIN_STORED_CONTEXT_WINDOW)
    }

    /// Persist or clear a per-provider context window cap for a local provider.
    pub fn set_context_window(&mut self, provider: ProviderId, limit: Option<usize>) {
        if !provider.is_local() {
            return;
        }
        match limit.filter(|&value| value >= MIN_STORED_CONTEXT_WINDOW) {
            Some(value) => {
                self.keys.insert(
                    Self::context_window_storage_key(&provider),
                    value.to_string(),
                );
            }
            None => self.remove_context_window(&provider),
        }
    }

    /// Remove any saved context window cap for a local provider.
    pub fn remove_context_window(&mut self, provider: &ProviderId) {
        self.keys
            .remove(&Self::context_window_storage_key(provider));
    }

    /// Resolve the active context window cap for a local provider from stored
    /// config or the `MITSURO_LOCAL_CONTEXT_LIMIT` environment override.
    pub fn resolve_context_window(&self, provider: &ProviderId) -> Option<usize> {
        if !provider.is_local() {
            return None;
        }
        self.get_context_window(provider).or_else(|| {
            std::env::var("MITSURO_LOCAL_CONTEXT_LIMIT")
                .ok()
                .and_then(|raw| raw.trim().parse::<usize>().ok())
                .filter(|&limit| limit >= MIN_STORED_CONTEXT_WINDOW)
        })
    }

    pub fn configured_providers(&self) -> Vec<ProviderId> {
        ProviderId::all()
            .iter()
            .filter(|p| {
                if p.is_local() {
                    self.has_endpoint(p)
                } else {
                    self.has_key(p)
                }
            })
            .copied()
            .collect()
    }

    pub fn remove(&mut self, provider: &ProviderId) {
        self.keys.remove(provider.storage_key());
        if provider.is_local() {
            self.remove_endpoint(provider);
            self.remove_context_window(provider);
        }
    }

    /// Read a secret owned by another core subsystem from the shared
    /// credential boundary. Callers must use a collision-resistant,
    /// namespaced key and must never surface the value in diagnostics.
    pub(crate) fn get_scoped_secret(&self, key: &str) -> Option<&String> {
        self.keys.get(key)
    }

    /// Store a secret owned by another core subsystem in the same atomic,
    /// owner-only credential file used for provider credentials.
    pub(crate) fn set_scoped_secret(&mut self, key: String, value: String) {
        self.keys.insert(key, value);
    }

    pub(crate) fn remove_scoped_secret(&mut self, key: &str) {
        self.keys.remove(key);
    }

    /// Enumerate opaque subsystem-owned keys without exposing their values.
    /// This lets a subsystem garbage-collect credentials for resources that
    /// were removed from configuration while preserving other providers.
    pub(crate) fn scoped_secret_keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.keys
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect()
    }

    /// This checks API keys first, then falls back to OAuth tokens.
    /// Grok is X-subscription only and resolves from the shared `~/.grok/auth.json` store.
    /// Local providers return `Some(optional_api_key)` (empty string when keyless)
    /// once their endpoint URL is configured.
    pub fn get_auth(&self, provider: &ProviderId) -> Option<String> {
        if provider.is_local() {
            if !self.has_endpoint(provider) {
                return None;
            }
            let optional_key = self
                .get(provider)
                .cloned()
                .filter(|key| !key.trim().is_empty())
                .or_else(|| {
                    std::env::var(provider.api_key_env_var())
                        .ok()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                })
                .unwrap_or_default();
            return Some(optional_key);
        }

        if *provider == ProviderId::Grok {
            return crate::auth::resolve_grok_auth(self).credential;
        }

        if let Some(key) = self.get(provider) {
            return Some(key.clone());
        }

        if provider.supports_oauth() {
            if let Ok(oauth_store) = OAuthTokenStore::load() {
                if let Some(token) = oauth_store.get(provider) {
                    if !token.is_expired() {
                        return Some(token.access_token.clone());
                    }
                    if let Some(refreshed) = token
                        .refresh_token
                        .as_ref()
                        .and_then(|_| try_refresh_oauth_token_blocking(*provider))
                    {
                        return Some(refreshed.access_token);
                    }
                }
            }
        }

        None
    }

    pub fn has_auth(&self, provider: &ProviderId) -> bool {
        self.get_auth(provider).is_some()
    }

    pub fn providers_with_auth(&self) -> Vec<ProviderId> {
        let mut providers: Vec<ProviderId> = ProviderId::all()
            .iter()
            .filter(|p| self.has_auth(p))
            .copied()
            .collect();
        providers.sort_by_key(|p| ProviderId::all().iter().position(|x| x == p).unwrap_or(999));
        providers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_provider_endpoint_and_optional_api_key_lifecycle() {
        let mut store = CredentialStore::default();
        assert!(!store.has_endpoint(&ProviderId::Exo));
        assert!(store.get_auth(&ProviderId::Exo).is_none());

        store.set_endpoint(ProviderId::Exo, "http://127.0.0.1:52415".to_string());
        assert!(store.has_endpoint(&ProviderId::Exo));
        assert_eq!(
            store.resolve_endpoint(&ProviderId::Exo).as_deref(),
            Some("http://127.0.0.1:52415")
        );
        assert_eq!(store.get_auth(&ProviderId::Exo).as_deref(), Some(""));
        assert!(store.configured_providers().contains(&ProviderId::Exo));
        assert!(!store.has_key(&ProviderId::Exo));

        store.set(ProviderId::Exo, "exo-secret".to_string());
        assert!(store.has_key(&ProviderId::Exo));
        assert_eq!(
            store.get_auth(&ProviderId::Exo).as_deref(),
            Some("exo-secret")
        );

        assert_eq!(store.get_context_window(&ProviderId::Exo), None);
        store.set_context_window(ProviderId::Exo, Some(10_240));
        assert_eq!(store.get_context_window(&ProviderId::Exo), Some(10_240));
        assert_eq!(store.resolve_context_window(&ProviderId::Exo), Some(10_240));
        store.set_context_window(ProviderId::Exo, Some(1_024));
        assert_eq!(store.get_context_window(&ProviderId::Exo), None);
        store.set_context_window(ProviderId::Exo, Some(12_288));
        assert_eq!(store.get_context_window(&ProviderId::Exo), Some(12_288));

        store.remove(&ProviderId::Exo);
        assert!(!store.has_endpoint(&ProviderId::Exo));
        assert!(!store.has_key(&ProviderId::Exo));
        assert_eq!(store.get_context_window(&ProviderId::Exo), None);
        assert!(store.get_auth(&ProviderId::Exo).is_none());
    }
}
