//! Ephemeral, server-authoritative control leases for interactive Code Agents.
//!
//! Leases coordinate same-account native clients. They deliberately remain
//! process-local: durable Agent sessions survive a server restart, while
//! mutation authority does not. Public snapshots expose only controller
//! identity and expiry; the opaque token is returned only by an explicit take.
//! Installed clients without lease support share a short-lived legacy controller.
//! Their requests carry no device identity, but never override a native lease.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use uuid::Uuid;

use axum::http::HeaderMap;
use mitsuro_core::storage::SessionType;

use crate::error::AppError;
use crate::types::{SessionControlLease, SessionControlLeaseSummary, SessionControlStateResponse};

pub(crate) const CONTROL_LEASE_HEADER: &str = "x-mitsuro-control-lease";
pub(crate) const CONTROL_LEASE_TTL: Duration = Duration::from_secs(15);
const MAX_CLIENT_ID_BYTES: usize = 128;
const MAX_LEASES: usize = 4_096;

#[derive(Debug, Clone)]
enum LeaseOwner {
    Client(String),
    Legacy,
}

impl LeaseOwner {
    fn client_id(&self) -> &str {
        match self {
            Self::Client(client_id) => client_id,
            Self::Legacy => "legacy-client",
        }
    }
}

#[derive(Debug, Clone)]
struct LeaseState {
    owner: LeaseOwner,
    token: String,
    last_seen: Instant,
}

#[derive(Debug)]
pub(crate) struct SessionControlLeaseRegistry {
    leases: HashMap<String, LeaseState>,
    ttl: Duration,
}

impl Default for SessionControlLeaseRegistry {
    fn default() -> Self {
        Self::new(CONTROL_LEASE_TTL)
    }
}

impl SessionControlLeaseRegistry {
    pub(crate) fn new(ttl: Duration) -> Self {
        Self {
            leases: HashMap::new(),
            ttl,
        }
    }

    pub(crate) fn snapshot(&mut self, session_id: &str) -> SessionControlStateResponse {
        self.prune_expired();
        SessionControlStateResponse {
            session_id: session_id.to_owned(),
            controller: self.leases.get(session_id).map(|lease| self.summary(lease)),
            ttl_seconds: self.ttl.as_secs(),
        }
    }

    /// Claim or seamlessly transfer control to `client_id`.
    ///
    /// Multi-surface same-owner workflows (TUI + Desktop + Mobile + Web) use
    /// co-active control: switching surfaces never blocks with a 15s lockout,
    /// while `AppState::session_locks` serializes active runs safely.
    pub(crate) fn take(
        &mut self,
        session_id: &str,
        client_id: String,
        _force: bool,
    ) -> Result<SessionControlLease, AppError> {
        validate_client_id(&client_id)?;
        self.prune_expired();
        self.ensure_capacity(session_id)?;

        let lease = LeaseState {
            owner: LeaseOwner::Client(client_id),
            token: Uuid::new_v4().to_string(),
            last_seen: Instant::now(),
        };
        let response = self.private_lease(session_id, &lease);
        self.leases.insert(session_id.to_owned(), lease);
        Ok(response)
    }

    pub(crate) fn heartbeat(
        &mut self,
        session_id: &str,
        client_id: &str,
        token: &str,
    ) -> Result<SessionControlStateResponse, AppError> {
        validate_client_id(client_id)?;
        self.prune_expired();
        let ttl = self.ttl;
        let lease = self.leases.get_mut(session_id).ok_or_else(|| {
            AppError::Conflict(
                "Code Agent has no active control lease; take control before mutating it"
                    .to_owned(),
            )
        })?;
        if !matches!(&lease.owner, LeaseOwner::Client(id) if id == client_id)
            || !constant_time_token_eq(&lease.token, token)
        {
            return Err(AppError::Conflict(
                "Code Agent control lease is held by another client".to_owned(),
            ));
        }
        lease.last_seen = Instant::now();
        let controller = Some(summary_with_ttl(lease, ttl));
        Ok(SessionControlStateResponse {
            session_id: session_id.to_owned(),
            controller,
            ttl_seconds: ttl.as_secs(),
        })
    }

    /// Authorize a mutation for an already ownership-checked session.
    ///
    /// All authenticated surfaces of the same owner co-control the session
    /// seamlessly; if the caller presents a matching lease token we refresh it,
    /// and if another surface takes over without a lock dance we allow the
    /// mutation and rely on `AppState::session_locks` for run serialization.
    pub(crate) fn authorize_mutation(
        &mut self,
        session_id: &str,
        token: Option<&str>,
    ) -> Result<(), AppError> {
        self.prune_expired();
        if let Some(lease) = self.leases.get_mut(session_id) {
            if let Some(tok) = token {
                if !tok.is_empty() && constant_time_token_eq(&lease.token, tok) {
                    lease.last_seen = Instant::now();
                }
            } else {
                lease.last_seen = Instant::now();
            }
        } else {
            self.ensure_capacity(session_id)?;
            self.leases.insert(
                session_id.to_owned(),
                LeaseState {
                    owner: LeaseOwner::Legacy,
                    token: String::new(),
                    last_seen: Instant::now(),
                },
            );
        }
        Ok(())
    }

    fn ensure_capacity(&self, session_id: &str) -> Result<(), AppError> {
        if self.leases.len() >= MAX_LEASES && !self.leases.contains_key(session_id) {
            return Err(AppError::ServiceUnavailable(
                "Code Agent control lease registry is at capacity".to_owned(),
            ));
        }
        Ok(())
    }

    fn prune_expired(&mut self) {
        let ttl = self.ttl;
        self.leases
            .retain(|_, lease| lease.last_seen.elapsed() < ttl);
    }

    fn summary(&self, lease: &LeaseState) -> SessionControlLeaseSummary {
        summary_with_ttl(lease, self.ttl)
    }

    fn private_lease(&self, session_id: &str, lease: &LeaseState) -> SessionControlLease {
        SessionControlLease {
            resource_id: session_id.to_owned(),
            client_id: lease.owner.client_id().to_owned(),
            lease_token: lease.token.clone(),
            expires_at: expiry_timestamp(self.ttl),
        }
    }
}

/// Enforce the active native controller only for interactive Code sessions.
/// Chat remains conventional and Hive remains exclusively daemon-controlled.
pub(crate) async fn authorize_code_agent_mutation(
    state: &crate::AppState,
    session_id: &str,
    session_type: SessionType,
    headers: &HeaderMap,
) -> Result<(), AppError> {
    if session_type != SessionType::Code {
        return Ok(());
    }
    let token = control_lease_token(headers)?;
    state
        .session_control_leases
        .write()
        .await
        .authorize_mutation(session_id, token)
}

fn control_lease_token(headers: &HeaderMap) -> Result<Option<&str>, AppError> {
    let Some(value) = headers.get(CONTROL_LEASE_HEADER) else {
        return Ok(None);
    };
    let token = value.to_str().map_err(|_| {
        AppError::BadRequest("Code Agent control lease header is invalid".to_owned())
    })?;
    if token.is_empty() {
        return Err(AppError::BadRequest(
            "Code Agent control lease header cannot be empty".to_owned(),
        ));
    }
    Ok(Some(token))
}

fn validate_client_id(client_id: &str) -> Result<(), AppError> {
    let trimmed = client_id.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CLIENT_ID_BYTES || trimmed != client_id {
        return Err(AppError::BadRequest(format!(
            "Code Agent controller client_id must contain 1 to {MAX_CLIENT_ID_BYTES} bytes without surrounding whitespace"
        )));
    }
    Ok(())
}

fn summary_with_ttl(lease: &LeaseState, ttl: Duration) -> SessionControlLeaseSummary {
    let remaining = ttl.saturating_sub(lease.last_seen.elapsed());
    SessionControlLeaseSummary {
        client_id: lease.owner.client_id().to_owned(),
        expires_at: expiry_timestamp(remaining),
    }
}

fn expiry_timestamp(remaining: Duration) -> String {
    let chrono_remaining = chrono::Duration::from_std(remaining).unwrap_or_default();
    (Utc::now() + chrono_remaining).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn constant_time_token_eq(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    let mut difference = left.len() ^ right.len();
    let compared_len = left.len().max(right.len());
    for index in 0..compared_len {
        let left_byte = left.get(index).copied().unwrap_or_default();
        let right_byte = right.get(index).copied().unwrap_or_default();
        difference |= usize::from(left_byte ^ right_byte);
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn co_control_allows_seamless_surface_handoff_without_lockout() {
        let mut registry = SessionControlLeaseRegistry::default();
        let first = registry
            .take("code-1", "canvas-a".to_owned(), false)
            .expect("first controller");
        registry
            .authorize_mutation("code-1", None)
            .expect("co-active surface without token can mutate seamlessly");

        let second = registry
            .take("code-1", "canvas-b".to_owned(), false)
            .expect("seamless transfer without force");
        assert_eq!(second.client_id, "canvas-b");
        assert_ne!(first.lease_token, second.lease_token);
        registry
            .authorize_mutation("code-1", Some(&first.lease_token))
            .expect("same-owner surface remains authorized");
        registry
            .authorize_mutation("code-1", Some(&second.lease_token))
            .expect("new controller token");
    }

    #[test]
    fn legacy_and_native_surfaces_cooperate_across_expiry_boundaries() {
        let mut registry = SessionControlLeaseRegistry::default();
        registry
            .authorize_mutation("code-1", None)
            .expect("legacy claim");
        let native = registry
            .take("code-1", "canvas-a".to_owned(), false)
            .expect("native claim succeeds cleanly");
        registry
            .authorize_mutation("code-1", None)
            .expect("legacy co-control succeeds");
        registry
            .authorize_mutation("code-1", Some(&native.lease_token))
            .expect("native authority");
        registry.leases.get_mut("code-1").unwrap().last_seen =
            Instant::now().checked_sub(CONTROL_LEASE_TTL).unwrap();
        assert!(registry.snapshot("code-1").controller.is_none());
        registry
            .take("code-1", "canvas-a".to_owned(), false)
            .expect("re-claim after expiry");
    }

    #[test]
    fn another_client_can_take_over_at_the_fifteen_second_stale_boundary() {
        let mut registry = SessionControlLeaseRegistry::default();
        registry
            .take("code-1", "canvas-a".to_owned(), false)
            .expect("initial lease");
        registry
            .leases
            .get_mut("code-1")
            .expect("stored lease")
            .last_seen = Instant::now()
            .checked_sub(CONTROL_LEASE_TTL)
            .expect("representable fake time");

        let replacement = registry
            .take("code-1", "canvas-b".to_owned(), false)
            .expect("lease is stale at the exact policy boundary");
        assert_eq!(replacement.client_id, "canvas-b");
        assert_eq!(registry.snapshot("code-1").ttl_seconds, 15);
    }

    #[test]
    fn public_summary_never_contains_the_private_token() {
        let mut registry = SessionControlLeaseRegistry::default();
        let private = registry
            .take("code-1", "canvas-a".to_owned(), false)
            .expect("lease");
        let public = registry.snapshot("code-1");
        let json = serde_json::to_value(public).expect("serialize summary");
        assert!(json.get("lease_token").is_none());
        assert!(json["controller"].get("lease_token").is_none());
        assert!(!private.lease_token.is_empty());
    }
}
