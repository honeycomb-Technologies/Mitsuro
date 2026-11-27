//! Model listing endpoint

use axum::{
    extract::State,
    routing::{get, post, put},
    Json, Router,
};
use serde::Deserialize;

use mitsuro_core::ai::models::{ModelKey, ModelLookupError};
use mitsuro_core::ai::providers::ProviderId;

use crate::ai_bootstrap::{
    clear_current_model_preference, persist_current_model_key_selection,
    persist_current_model_selection, refresh_model_catalogs, resolve_preferred_model,
    resolve_preferred_model_key,
};
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::types::{ModelResponse, ModelsListResponse, SimpleOkResponse};
use crate::AppState;

/// Build the models router
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_models))
        .route("/refresh", post(refresh_models))
        .route("/current", put(set_current_model))
        .route("/:id", get(get_model))
}

#[derive(Debug, Deserialize)]
struct CurrentModelRequest {
    model: Option<String>,
    #[serde(default)]
    model_key: Option<ModelKey>,
}

fn resolve_default_model(active_model: Option<&str>) -> Option<String> {
    active_model
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(ToOwned::to_owned)
}

/// Force-refresh live `/models` catalogs for every configured dynamic provider
/// and immediately return the updated catalog list.
async fn refresh_models(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
) -> Result<Json<ModelsListResponse>, AppError> {
    refresh_model_catalogs(
        &state.model_registry,
        &state.credential_store,
        state.db_path.as_ref().as_path(),
        false,
    )
    .await;
    list_models(State(state), user).await
}

/// Resolve providers that currently have an active credential (stored API key,
/// OAuth token, or environment variable).
fn resolve_configured_providers(
    store: &mitsuro_core::storage::CredentialStore,
    oauth_store: &mitsuro_core::auth::OAuthTokenStore,
) -> Vec<ProviderId> {
    ProviderId::all()
        .iter()
        .copied()
        .filter(|id| {
            if id.is_local() {
                store.has_endpoint(id)
            } else {
                store.has_key(id)
                    || crate::routes::credentials::has_provider_oauth(*id, oauth_store, store)
                    || !mitsuro_core::ai::catalog::credentials_for_dynamic_models(*id, store)
                        .is_empty()
            }
        })
        .collect()
}

/// List all available models from configured providers only
async fn list_models(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
) -> Result<Json<ModelsListResponse>, AppError> {
    let configured_providers: Vec<ProviderId> = {
        let store = state.credential_store.read().await;
        let oauth_store = mitsuro_core::auth::OAuthTokenStore::load().unwrap_or_default();
        resolve_configured_providers(&store, &oauth_store)
    };

    let (recent_models, models_by_provider) = state
        .model_registry
        .get_organized_models(&configured_providers)
        .await;

    let mut models: Vec<ModelResponse> = Vec::new();

    for m in recent_models {
        if !configured_providers.contains(&m.provider) {
            continue;
        }
        models.push(ModelResponse::from_metadata(
            &m,
            crate::utils::providers::provider_display_name(m.provider).to_string(),
        ));
    }

    for provider_id in &configured_providers {
        if let Some(provider_models) = models_by_provider.get(provider_id) {
            for m in provider_models {
                if models.iter().any(|existing| existing.key == m.key()) {
                    continue;
                }
                models.push(ModelResponse::from_metadata(
                    m,
                    crate::utils::providers::provider_display_name(m.provider).to_string(),
                ));
            }
        }
    }

    let user_id = user
        .as_ref()
        .and_then(|current_user| current_user.0.user_id.as_deref());
    let default_model = resolve_default_model(
        resolve_preferred_model(state.db_path.as_ref().as_path(), user_id).as_deref(),
    );
    let default_model_key = resolve_preferred_model_key(state.db_path.as_ref().as_path(), user_id);

    Ok(Json(ModelsListResponse {
        models,
        default_model,
        default_model_key,
    }))
}

async fn set_current_model(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
    Json(req): Json<CurrentModelRequest>,
) -> Result<Json<SimpleOkResponse>, AppError> {
    let user_id = user
        .as_ref()
        .and_then(|current_user| current_user.0.user_id.as_deref());
    let next_model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty());

    if let Some(key) = req.model_key.as_ref() {
        if next_model.is_some_and(|model| model != key.model_id) {
            return Err(AppError::BadRequest(format!(
                "Model '{}' does not match provider-aware key '{}'",
                next_model.unwrap_or_default(),
                key.model_id
            )));
        }
        if state.model_registry.get_model_by_key(key).await.is_none() {
            return Err(AppError::BadRequest(format!(
                "Model key {:?} is not available",
                key
            )));
        }
        persist_current_model_key_selection(
            &state.model_registry,
            state.db_path.as_ref().as_path(),
            user_id,
            key,
        )
        .await?;
    } else if let Some(model_id) = next_model {
        state
            .model_registry
            .resolve_legacy_key(model_id)
            .await
            .map_err(model_lookup_error)?;
        persist_current_model_selection(
            &state.model_registry,
            state.db_path.as_ref().as_path(),
            user_id,
            model_id,
        )
        .await?;
    } else {
        clear_current_model_preference(state.db_path.as_ref().as_path(), user_id)?;
    }

    Ok(Json(SimpleOkResponse { ok: true }))
}

/// Get a specific model by ID
async fn get_model(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<ModelResponse>, AppError> {
    let key = state
        .model_registry
        .resolve_legacy_key(&id)
        .await
        .map_err(model_lookup_error)?;
    if let Some(model) = state.model_registry.get_model_by_key(&key).await {
        let provider = crate::utils::providers::provider_display_name(model.provider).to_string();
        return Ok(Json(ModelResponse::from_metadata(&model, provider)));
    }

    Err(AppError::NotFound(format!("Model {} not found", id)))
}

fn model_lookup_error(error: ModelLookupError) -> AppError {
    match error {
        ModelLookupError::NotFound { model_id } => {
            AppError::NotFound(format!("Model {model_id} not found"))
        }
        ModelLookupError::Ambiguous {
            model_id,
            candidates,
        } => AppError::BadRequest(format!(
            "Model '{model_id}' is ambiguous; submit one of these provider-aware keys: {candidates:?}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_default_model;
    use crate::types::ModelResponse;
    use mitsuro_core::ai::models::ModelMetadata;
    use mitsuro_core::ai::providers::{
        FastMode, ProviderId, ReasoningControl, ReasoningEffort, ReasoningFormat,
    };

    #[test]
    fn resolve_default_model_prefers_active_model() {
        let default_model = resolve_default_model(Some("claude-opus-4.6"));
        assert_eq!(default_model.as_deref(), Some("claude-opus-4.6"));
    }

    #[test]
    fn resolve_default_model_returns_none_when_no_model_is_selected() {
        assert_eq!(resolve_default_model(None), None);
    }

    #[test]
    fn model_response_preserves_reasoning_and_fast_capabilities() {
        let model = ModelMetadata::new("gpt-test", "GPT Test", ProviderId::OpenAI)
            .with_thinking(ReasoningFormat::OpenAI)
            .with_reasoning_levels(
                vec![
                    ReasoningEffort::None,
                    ReasoningEffort::Low,
                    ReasoningEffort::Ultra,
                ],
                Some(ReasoningEffort::Low),
                false,
            )
            .with_reasoning_control(ReasoningControl::OpenAiEffort)
            .with_fast_mode(FastMode::Priority);

        let response = ModelResponse::from_metadata(&model, "OpenAI".to_string());
        assert!(response.supports_thinking);
        assert_eq!(
            response.reasoning_control,
            Some(ReasoningControl::OpenAiEffort)
        );
        assert_eq!(
            response.supported_reasoning_levels,
            vec![ReasoningEffort::None, ReasoningEffort::Low]
        );
        assert_eq!(response.default_reasoning_level, Some(ReasoningEffort::Low));
        assert!(!response.reasoning_is_mandatory);
        assert!(response.supports_fast_mode);
        assert_eq!(response.fast_mode, Some(FastMode::Priority));
    }

    #[test]
    fn model_response_marks_output_only_reasoning_as_non_controllable() {
        let model = ModelMetadata::new("grok-test", "Grok Test", ProviderId::Grok)
            .with_thinking(ReasoningFormat::OpenAI)
            .with_reasoning_control(ReasoningControl::OutputOnly);

        let response = ModelResponse::from_metadata(&model, "Grok".to_string());

        assert!(response.supports_thinking);
        assert_eq!(
            response.reasoning_control,
            Some(ReasoningControl::OutputOnly)
        );
        assert!(response.supported_reasoning_levels.is_empty());
    }
}
