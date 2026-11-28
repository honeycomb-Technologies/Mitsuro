//! OpenCode Go & OpenCode Console live `/models` catalog discovery and protocol routing.
//!
//! OpenCode Console exposes protocol-split managed inference endpoints under two billing
//! namespaces:
//! - OpenCode Go subscription: `https://opencode.ai/inference/go`
//! - OpenCode Console pay-as-you-go: `https://opencode.ai/inference`

mod api;
mod mapping;
mod types;

pub use api::{
    default_gateway_root, endpoint_url_for_format, fetch_models, fetch_models_with_client,
    gateway_root_for_provider, non_streaming_google_url,
};
pub use mapping::detect_opencode_api_format;
