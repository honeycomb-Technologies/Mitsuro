//! Credential management endpoints.

use axum::{
    extract::{Path, State},
    routing::{delete, get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tracing::warn;

use mitsuro_core::ai::providers::ProviderId;
use mitsuro_core::auth::{AuthMethod, OAuthTokenStore};

use crate::ai_bootstrap::{
    invalidate_provider_model_catalog, spawn_provider_model_catalog_refresh,
};
use crate::error::AppError;
use crate::AppState;

/// Build the credentials router.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_providers))
        .route("/:provider", get(get_provider))
        .route("/:provider", post(set_credential))
        .route("/:provider", delete(delete_credential))
}

#[derive(Serialize)]
pub struct ProviderStatus {
    pub id: String,
    pub name: String,
    pub configured: bool,
    pub has_oauth: bool,
    pub supports_oauth: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth_methods: Vec<String>,
    pub is_local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<usize>,
    pub has_api_key: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovered_models: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_error: Option<String>,
}

fn build_provider_status(
    id: ProviderId,
    store: &mitsuro_core::storage::CredentialStore,
    oauth_store: &OAuthTokenStore,
    discovered_models: Option<usize>,
    connection_error: Option<String>,
) -> ProviderStatus {
    let has_oauth = has_provider_oauth(id, oauth_store, store);
    let has_api_key = store.has_key(&id);
    let base_url = store.resolve_endpoint(&id);
    let context_window = store.get_context_window(&id);
    let configured = if id.is_local() {
        base_url.is_some()
    } else {
        has_api_key || has_oauth
    };
    ProviderStatus {
        id: id.storage_key().to_string(),
        name: crate::utils::providers::provider_display_name(id).to_string(),
        configured,
        has_oauth,
        supports_oauth: id.supports_oauth(),
        auth_methods: auth_method_keys(id),
        is_local: id.is_local(),
        base_url,
        default_base_url: id.default_base_url().map(ToOwned::to_owned),
        context_window,
        has_api_key,
        discovered_models,
        connection_error,
    }
}

async fn list_providers(State(state): State<AppState>) -> Json<Vec<ProviderStatus>> {
    let store = state.credential_store.read().await;
    let oauth_store = load_oauth_store_or_default("listing credential providers");

    let providers = ProviderId::all()
        .iter()
        .map(|id| build_provider_status(*id, &store, &oauth_store, None, None))
        .collect();

    Json(providers)
}

async fn get_provider(
    State(state): State<AppState>,
    Path(provider): Path<String>,
) -> Result<Json<ProviderStatus>, AppError> {
    let provider_id = parse_provider(&provider)?;
    let store = state.credential_store.read().await;
    let oauth_store = load_oauth_store_or_default("loading credential provider");

    Ok(Json(build_provider_status(
        provider_id,
        &store,
        &oauth_store,
        None,
        None,
    )))
}

fn deserialize_optional_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
pub struct SetCredentialRequest {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_nullable")]
    pub context_window: Option<Option<usize>>,
}

async fn set_credential(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    Json(req): Json<SetCredentialRequest>,
) -> Result<Json<ProviderStatus>, AppError> {
    let provider_id = parse_provider(&provider)?;

    if provider_id.is_local() {
        let raw_url = req
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| provider_id.default_base_url())
            .ok_or_else(|| AppError::BadRequest("Endpoint URL is required".to_string()))?;
        let normalized_url = mitsuro_core::ai::local_catalog::normalize_local_base_url(raw_url)
            .map_err(|err| AppError::BadRequest(err.to_string()))?;
        let trimmed_key = req.api_key.trim();
        let min_ctx = mitsuro_core::ai::local_catalog::MIN_LOCAL_CONTEXT_WINDOW;
        let requested_context_window = match req.context_window {
            None => None,
            Some(None) | Some(Some(0)) => Some(None),
            Some(Some(limit)) if limit < min_ctx => {
                return Err(AppError::BadRequest(format!(
                    "Context window must be at least {min_ctx} tokens"
                )));
            }
            Some(Some(limit)) => Some(Some(limit)),
        };

        let (effective_key, effective_context_window) = {
            let mut store = state.credential_store.write().await;
            store.set_endpoint(provider_id, normalized_url.clone());
            if !trimmed_key.is_empty() {
                store.set(provider_id, trimmed_key.to_string());
            }
            if let Some(limit_update) = requested_context_window {
                store.set_context_window(provider_id, limit_update);
            }
            store
                .save()
                .map_err(|e| AppError::Internal(e.to_string()))?;
            (
                store
                    .get_auth(&provider_id)
                    .filter(|key| !key.trim().is_empty()),
                store.get_context_window(&provider_id),
            )
        };

        invalidate_provider_model_catalog(
            &state.model_registry,
            state.db_path.as_path(),
            provider_id,
        )
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?;

        // Probe the local daemon immediately (bounded to a few seconds) so the
        // client receives live model discovery feedback right after saving.
        let (discovered_models, connection_error) =
            match mitsuro_core::ai::local_catalog::fetch_models_with_options(
                provider_id,
                &normalized_url,
                effective_key.as_deref(),
                effective_context_window,
            )
            .await
            {
                Ok(models) => {
                    let count = models.len();
                    state
                        .model_registry
                        .set_models(provider_id, models.clone())
                        .await;
                    if let Ok(db) = mitsuro_core::storage::Database::new(state.db_path.as_path()) {
                        let prefs = mitsuro_core::storage::Preferences::new(db);
                        let _ = prefs.cache_models(provider_id, &models);
                    }
                    (Some(count), None)
                }
                Err(err) => {
                    warn!(
                        provider = ?provider_id,
                        endpoint = %normalized_url,
                        error = %err,
                        "Saved local provider endpoint, but live discovery probe failed"
                    );
                    (Some(0), Some(err.to_string()))
                }
            };

        let oauth_store = load_oauth_store_or_default("setting local provider");
        let credentials = state.credential_store.read().await;
        return Ok(Json(build_provider_status(
            provider_id,
            &credentials,
            &oauth_store,
            discovered_models,
            connection_error,
        )));
    }

    if req.api_key.trim().is_empty() {
        return Err(AppError::BadRequest("API key cannot be empty".to_string()));
    }

    {
        let mut store = state.credential_store.write().await;
        store.set(provider_id, req.api_key.clone());
        store
            .save()
            .map_err(|e| AppError::Internal(e.to_string()))?;
    }

    if mitsuro_core::ai::catalog::supports_dynamic_models(provider_id) {
        invalidate_provider_model_catalog(
            &state.model_registry,
            state.db_path.as_path(),
            provider_id,
        )
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?;
        spawn_provider_model_catalog_refresh(
            state.model_registry.clone(),
            state.credential_store.clone(),
            state.db_path.clone(),
            provider_id,
            false,
        );
    }

    let oauth_store = load_oauth_store_or_default("setting credential provider");
    let credentials = state.credential_store.read().await;
    Ok(Json(build_provider_status(
        provider_id,
        &credentials,
        &oauth_store,
        None,
        None,
    )))
}

async fn delete_credential(
    State(state): State<AppState>,
    Path(provider): Path<String>,
) -> Result<Json<ProviderStatus>, AppError> {
    let provider_id = parse_provider(&provider)?;

    {
        let mut store = state.credential_store.write().await;
        store.remove(&provider_id);
        store
            .save()
            .map_err(|e| AppError::Internal(e.to_string()))?;
    }

    if mitsuro_core::ai::catalog::supports_dynamic_models(provider_id) {
        invalidate_provider_model_catalog(
            &state.model_registry,
            state.db_path.as_path(),
            provider_id,
        )
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?;
        // An OAuth or environment identity may remain after deleting the stored
        // API key. The canonical refresh either restores that catalog or safely
        // leaves the curated fallback when no credential remains.
        spawn_provider_model_catalog_refresh(
            state.model_registry.clone(),
            state.credential_store.clone(),
            state.db_path.clone(),
            provider_id,
            false,
        );
    }

    let oauth_store = load_oauth_store_or_default("deleting credential provider");
    let store = state.credential_store.read().await;
    Ok(Json(build_provider_status(
        provider_id,
        &store,
        &oauth_store,
        None,
        None,
    )))
}

fn parse_provider(s: &str) -> Result<ProviderId, AppError> {
    crate::utils::providers::parse_provider(s)
        .ok_or_else(|| AppError::BadRequest(format!("Unknown provider: {}", s)))
}

pub(crate) fn has_provider_oauth(
    provider_id: ProviderId,
    oauth_store: &OAuthTokenStore,
    credentials: &mitsuro_core::storage::CredentialStore,
) -> bool {
    if oauth_store.has_token(&provider_id) {
        return true;
    }

    provider_id == ProviderId::Grok
        && mitsuro_core::auth::resolve_grok_auth(credentials)
            .credential
            .is_some()
}

fn auth_method_keys(provider_id: ProviderId) -> Vec<String> {
    provider_id
        .auth_methods()
        .into_iter()
        .map(auth_method_key)
        .collect()
}

fn auth_method_key(method: AuthMethod) -> String {
    match method {
        AuthMethod::ApiKey => "api_key".to_string(),
        AuthMethod::OAuthBrowser => "oauth_browser".to_string(),
        AuthMethod::OAuthDevice => "oauth_device".to_string(),
        AuthMethod::LocalEndpoint => "local_endpoint".to_string(),
    }
}

fn load_oauth_store_or_default(context: &'static str) -> OAuthTokenStore {
    load_oauth_store_or_else(context, OAuthTokenStore::load)
}

fn load_oauth_store_or_else(
    context: &'static str,
    load: impl FnOnce() -> anyhow::Result<OAuthTokenStore>,
) -> OAuthTokenStore {
    match load() {
        Ok(store) => store,
        Err(error) => {
            warn!(context, error = %error, "Failed to load OAuth token store");
            OAuthTokenStore::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::load_oauth_store_or_else;
    use mitsuro_core::auth::OAuthTokenStore;

    #[test]
    fn load_oauth_store_or_else_returns_loaded_store() {
        let store = load_oauth_store_or_else("test", || Ok(OAuthTokenStore::default()));

        assert!(!store.has_token(&mitsuro_core::ai::providers::ProviderId::OpenAI));
    }

    #[test]
    fn load_oauth_store_or_else_falls_back_to_default_on_error() {
        let store = load_oauth_store_or_else("test", || Err(anyhow::anyhow!("boom")));

        assert!(!store.has_token(&mitsuro_core::ai::providers::ProviderId::OpenAI));
    }

    #[test]
    fn build_provider_status_reflects_local_endpoint_and_optional_key() {
        use super::build_provider_status;
        use mitsuro_core::ai::providers::ProviderId;
        use mitsuro_core::storage::CredentialStore;

        let mut store = CredentialStore::default();
        let oauth = OAuthTokenStore::default();

        let unconfigured = build_provider_status(ProviderId::Exo, &store, &oauth, None, None);
        assert!(unconfigured.is_local);
        assert!(!unconfigured.configured);
        assert!(!unconfigured.has_api_key);
        assert_eq!(
            unconfigured.default_base_url.as_deref(),
            Some("http://127.0.0.1:52415")
        );
        assert_eq!(unconfigured.auth_methods, vec!["local_endpoint"]);

        store.set_endpoint(ProviderId::Exo, "http://192.168.1.50:52415".to_string());
        store.set_context_window(ProviderId::Exo, Some(10_240));
        let configured = build_provider_status(ProviderId::Exo, &store, &oauth, Some(4), None);
        assert!(configured.configured);
        assert!(!configured.has_api_key);
        assert_eq!(
            configured.base_url.as_deref(),
            Some("http://192.168.1.50:52415")
        );
        assert_eq!(configured.context_window, Some(10_240));
        assert_eq!(configured.discovered_models, Some(4));

        let omitted: super::SetCredentialRequest =
            serde_json::from_str(r#"{"base_url":"http://127.0.0.1:52415"}"#).unwrap();
        assert_eq!(omitted.context_window, None);
        let cleared: super::SetCredentialRequest =
            serde_json::from_str(r#"{"base_url":"http://127.0.0.1:52415","context_window":null}"#)
                .unwrap();
        assert_eq!(cleared.context_window, Some(None));
        let capped: super::SetCredentialRequest =
            serde_json::from_str(r#"{"base_url":"http://127.0.0.1:52415","context_window":10240}"#)
                .unwrap();
        assert_eq!(capped.context_window, Some(Some(10_240)));
    }
}
