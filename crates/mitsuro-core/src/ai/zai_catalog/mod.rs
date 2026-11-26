//! Z.ai (GLM) live `/models` catalog discovery.

mod api;
mod mapping;
mod types;

pub use api::{fetch_models, fetch_models_with_client};
