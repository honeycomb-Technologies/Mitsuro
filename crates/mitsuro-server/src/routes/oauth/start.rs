use std::time::Instant;

use axum::{extract::State, http::HeaderMap, Json};
use serde::{Deserialize, Serialize};

use mitsuro_core::ai::providers::ProviderId;
use mitsuro_core::auth::{
    anthropic_oauth_config, force_grok_browser_login, grok_auth_token_to_oauth_data,
    openai_oauth_config, BrowserOAuthFlow, HostedBrowserOAuthFlow, OAuthTokenStore,
    OpenAIDeviceAuthFlow, OpenAIDeviceCodeResponse, PasteCodeOAuthFlow,
};

use super::{parse_provider, OAuthFlowKind, OAuthFlowState, FLOW_TTL_SECS};
use crate::ai_bootstrap::{
    invalidate_provider_model_catalog, refresh_provider_model_catalog, CatalogRefreshOutcome,
};
use crate::error::AppError;
use crate::AppState;

#[derive(Serialize)]
pub(super) struct OAuthStartResponse {
    auth_url: String,
    provider: String,
    flow_type: String,
    paste_code: bool,
    device_code: Option<OAuthDeviceCodeResponsePayload>,
}

#[derive(Serialize)]
struct OAuthDeviceCodeResponsePayload {
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: u64,
}

#[derive(Deserialize)]
pub(super) struct OAuthStartRequest {
    provider: String,
    #[serde(default)]
    flow_type: Option<String>,
}

pub(super) async fn start_oauth(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OAuthStartRequest>,
) -> Result<Json<OAuthStartResponse>, AppError> {
    let provider_id = parse_provider(&req.provider)?;

    if !provider_id.supports_oauth() {
        return Err(AppError::BadRequest(format!(
            "Provider {} does not support OAuth",
            req.provider
        )));
    }

    {
        let flows = state.oauth_flows.lock().await;
        if let Some(existing) = flows.get(provider_id.storage_key()) {
            if existing.is_active(std::time::Duration::from_secs(FLOW_TTL_SECS)) {
                return Err(AppError::Conflict(
                    "OAuth flow already in progress for this provider".to_string(),
                ));
            }
        }
    }

    match (provider_id, req.flow_type.as_deref()) {
        (ProviderId::OpenAI, Some("device")) => start_openai_device_oauth(state, provider_id).await,
        (ProviderId::OpenAI, Some("browser")) => {
            start_openai_local_browser_oauth(state, provider_id).await
        }
        (ProviderId::OpenAI, Some("browser_callback") | Some("callback")) => {
            start_openai_oauth(state, provider_id, &headers).await
        }
        (ProviderId::OpenAI, _) => start_openai_device_oauth(state, provider_id).await,
        (ProviderId::Anthropic, Some("device")) => Err(AppError::BadRequest(
            "Anthropic does not support device-code OAuth".to_string(),
        )),
        (ProviderId::Anthropic, _) => start_anthropic_oauth(state, provider_id).await,
        (ProviderId::Grok, Some("device")) => Err(AppError::BadRequest(
            "xAI/Grok does not support device-code OAuth".to_string(),
        )),
        (ProviderId::Grok, _) => start_grok_browser_oauth(state, provider_id).await,
        _ => Err(AppError::BadRequest(
            "OAuth not implemented for this provider".to_string(),
        )),
    }
}

async fn start_openai_oauth(
    state: AppState,
    provider_id: ProviderId,
    headers: &HeaderMap,
) -> Result<Json<OAuthStartResponse>, AppError> {
    match try_start_openai_browser_oauth(state.clone(), provider_id, headers).await {
        Ok(response) => Ok(response),
        Err(error) => {
            tracing::warn!(
                "Falling back to OpenAI device auth for {}: {}",
                provider_id,
                error
            );
            start_openai_device_oauth(state, provider_id).await
        }
    }
}

async fn try_start_openai_browser_oauth(
    state: AppState,
    provider_id: ProviderId,
    headers: &HeaderMap,
) -> anyhow::Result<Json<OAuthStartResponse>> {
    let public_base_url = crate::utils::public_url::resolve_public_base_url(headers)?;
    let redirect_uri = format!(
        "{}/auth/oauth/callback/{}",
        public_base_url,
        provider_id.storage_key()
    );
    let flow = HostedBrowserOAuthFlow::new(openai_oauth_config(), redirect_uri.clone());
    let (auth_url, verifier, state_token) = flow.get_auth_url()?;

    {
        let mut flows = state.oauth_flows.lock().await;
        flows.insert(
            provider_id.storage_key().to_string(),
            OAuthFlowState {
                started_at: Instant::now(),
                provider_id,
                kind: OAuthFlowKind::BrowserCallback {
                    state: state_token,
                    verifier_str: verifier.as_str().to_string(),
                    redirect_uri,
                },
            },
        );
    }

    Ok(Json(OAuthStartResponse {
        auth_url,
        provider: provider_id.storage_key().to_string(),
        flow_type: "browser_callback".to_string(),
        paste_code: false,
        device_code: None,
    }))
}

async fn start_openai_local_browser_oauth(
    state: AppState,
    provider_id: ProviderId,
) -> Result<Json<OAuthStartResponse>, AppError> {
    mark_spawned_oauth_flow(&state, provider_id).await;

    let oauth_flows = state.oauth_flows.clone();
    let model_registry = state.model_registry.clone();
    let credential_store = state.credential_store.clone();
    let db_path = state.db_path.clone();
    tokio::spawn(async move {
        let result = BrowserOAuthFlow::new(openai_oauth_config()).run().await;
        let outcome = match result {
            Ok(token_data) => {
                if let Err(error) = OAuthTokenStore::set_persisted(provider_id, token_data) {
                    tracing::error!("Failed to save OpenAI OAuth token: {}", error);
                    OAuthFlowKind::Failed {
                        message: format!("Failed to save OpenAI token: {error}"),
                    }
                } else {
                    tracing::info!("OpenAI browser OAuth token stored successfully");
                    refresh_provider_models(
                        model_registry.clone(),
                        credential_store.clone(),
                        db_path.clone(),
                        provider_id,
                    )
                    .await;
                    OAuthFlowKind::Completed
                }
            }
            Err(error) => {
                tracing::warn!("OpenAI browser OAuth failed: {}", error);
                OAuthFlowKind::Failed {
                    message: format!("OpenAI sign-in failed: {error}"),
                }
            }
        };

        oauth_flows.lock().await.insert(
            provider_id.storage_key().to_string(),
            OAuthFlowState {
                started_at: Instant::now(),
                provider_id,
                kind: outcome,
            },
        );
    });

    Ok(Json(OAuthStartResponse {
        auth_url: String::new(),
        provider: provider_id.storage_key().to_string(),
        flow_type: "browser_process".to_string(),
        paste_code: false,
        device_code: None,
    }))
}

async fn start_grok_browser_oauth(
    state: AppState,
    provider_id: ProviderId,
) -> Result<Json<OAuthStartResponse>, AppError> {
    mark_spawned_oauth_flow(&state, provider_id).await;

    let oauth_flows = state.oauth_flows.clone();
    let model_registry = state.model_registry.clone();
    let credential_store = state.credential_store.clone();
    let db_path = state.db_path.clone();
    tokio::spawn(async move {
        let result = force_grok_browser_login().await;
        let outcome = match result {
            Ok(token) => {
                if let Err(error) = OAuthTokenStore::set_persisted(
                    provider_id,
                    grok_auth_token_to_oauth_data(&token),
                ) {
                    tracing::error!("Failed to save xAI/Grok OAuth token: {}", error);
                    OAuthFlowKind::Failed {
                        message: format!("Failed to save xAI/Grok token: {error}"),
                    }
                } else {
                    tracing::info!("xAI/Grok browser OAuth token stored successfully");
                    refresh_provider_models(
                        model_registry.clone(),
                        credential_store.clone(),
                        db_path.clone(),
                        provider_id,
                    )
                    .await;
                    OAuthFlowKind::Completed
                }
            }
            Err(error) => {
                tracing::warn!("xAI/Grok browser OAuth failed: {}", error);
                OAuthFlowKind::Failed {
                    message: format!("xAI/Grok sign-in failed: {error}"),
                }
            }
        };

        oauth_flows.lock().await.insert(
            provider_id.storage_key().to_string(),
            OAuthFlowState {
                started_at: Instant::now(),
                provider_id,
                kind: outcome,
            },
        );
    });

    Ok(Json(OAuthStartResponse {
        auth_url: String::new(),
        provider: provider_id.storage_key().to_string(),
        flow_type: "browser_process".to_string(),
        paste_code: false,
        device_code: None,
    }))
}

async fn mark_spawned_oauth_flow(state: &AppState, provider_id: ProviderId) {
    let mut flows = state.oauth_flows.lock().await;
    flows.insert(
        provider_id.storage_key().to_string(),
        OAuthFlowState {
            started_at: Instant::now(),
            provider_id,
            kind: OAuthFlowKind::DeviceFlow {
                flow_id: "browser-process".to_string(),
            },
        },
    );
}

async fn start_openai_device_oauth(
    state: AppState,
    provider_id: ProviderId,
) -> Result<Json<OAuthStartResponse>, AppError> {
    let flow = OpenAIDeviceAuthFlow::new(openai_oauth_config());
    let code_response = flow
        .request_code()
        .await
        .map_err(|e| AppError::BadGateway(e.to_string()))?;

    {
        let mut flows = state.oauth_flows.lock().await;
        flows.insert(
            provider_id.storage_key().to_string(),
            OAuthFlowState {
                started_at: Instant::now(),
                provider_id,
                kind: OAuthFlowKind::DeviceFlow {
                    flow_id: code_response.device_auth_id.clone(),
                },
            },
        );
    }

    let oauth_flows = state.oauth_flows.clone();
    let model_registry = state.model_registry.clone();
    let credential_store = state.credential_store.clone();
    let db_path = state.db_path.clone();
    let device_auth_id = code_response.device_auth_id.clone();
    let user_code = code_response.user_code.clone();
    let poll_interval = code_response.interval;
    let expires_in = code_response.expires_in;
    tokio::spawn(async move {
        match OpenAIDeviceAuthFlow::new(openai_oauth_config())
            .poll_for_token(&device_auth_id, &user_code, poll_interval, expires_in)
            .await
        {
            Ok(token_data) => {
                let flow_still_active = oauth_flows
                    .lock()
                    .await
                    .contains_key(provider_id.storage_key());

                if !flow_still_active {
                    tracing::info!("Discarding OpenAI OAuth token for canceled flow");
                    return;
                }

                if let Err(error) = OAuthTokenStore::set_persisted(provider_id, token_data) {
                    tracing::error!("Failed to save OAuth token: {}", error);
                } else {
                    tracing::info!("OpenAI OAuth token stored successfully");
                    refresh_provider_models(
                        model_registry.clone(),
                        credential_store.clone(),
                        db_path.clone(),
                        provider_id,
                    )
                    .await;
                }
            }
            Err(error) => {
                tracing::warn!("OpenAI device-code auth failed: {}", error);
            }
        }

        oauth_flows.lock().await.remove(provider_id.storage_key());
    });

    let auth_url = code_response
        .verification_uri_complete
        .clone()
        .unwrap_or_else(|| code_response.verification_uri.clone());

    Ok(Json(OAuthStartResponse {
        auth_url,
        provider: provider_id.storage_key().to_string(),
        flow_type: "device".to_string(),
        paste_code: false,
        device_code: Some(device_code_response(&code_response)),
    }))
}

async fn start_anthropic_oauth(
    state: AppState,
    provider_id: ProviderId,
) -> Result<Json<OAuthStartResponse>, AppError> {
    let flow = PasteCodeOAuthFlow::new(anthropic_oauth_config());
    let (auth_url, verifier, _state) = flow
        .get_auth_url()
        .map_err(|e| AppError::Internal(e.to_string()))?;

    {
        let mut flows = state.oauth_flows.lock().await;
        flows.insert(
            provider_id.storage_key().to_string(),
            OAuthFlowState {
                started_at: Instant::now(),
                provider_id,
                kind: OAuthFlowKind::PkceVerifier {
                    verifier_str: verifier.as_str().to_string(),
                },
            },
        );
    }

    Ok(Json(OAuthStartResponse {
        auth_url,
        provider: provider_id.storage_key().to_string(),
        flow_type: "paste_code".to_string(),
        paste_code: true,
        device_code: None,
    }))
}

fn device_code_response(code: &OpenAIDeviceCodeResponse) -> OAuthDeviceCodeResponsePayload {
    OAuthDeviceCodeResponsePayload {
        user_code: code.user_code.clone(),
        verification_uri: code.verification_uri.clone(),
        verification_uri_complete: code.verification_uri_complete.clone(),
        expires_in: code.expires_in,
    }
}

pub(super) async fn refresh_provider_models(
    registry: mitsuro_core::ai::models::SharedModelRegistry,
    credentials: std::sync::Arc<tokio::sync::RwLock<mitsuro_core::storage::CredentialStore>>,
    db_path: std::sync::Arc<std::path::PathBuf>,
    provider: ProviderId,
) {
    if let Err(error) =
        invalidate_provider_model_catalog(&registry, db_path.as_path(), provider).await
    {
        tracing::warn!(%provider, %error, "Failed to invalidate model catalog after OAuth");
        return;
    }

    match refresh_provider_model_catalog(
        &registry,
        &credentials,
        db_path.as_path(),
        provider,
        false,
    )
    .await
    {
        Ok(CatalogRefreshOutcome::Refreshed(count)) => {
            tracing::info!(%provider, count, "Refreshed model catalog after OAuth");
        }
        Ok(CatalogRefreshOutcome::SkippedNoCredentials) => {
            tracing::debug!(%provider, "No catalog credential available after OAuth");
        }
        Ok(CatalogRefreshOutcome::Superseded) => {
            tracing::debug!(%provider, "OAuth catalog refresh was superseded");
        }
        Ok(CatalogRefreshOutcome::SkippedFresh) => {}
        Err(error) => tracing::warn!(%provider, %error, "Failed to refresh models after OAuth"),
    }
}
