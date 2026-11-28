use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(super) struct ModelsResponse {
    #[serde(default)]
    pub data: Vec<OpenCodeModel>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct OpenCodeModel {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub owned_by: Option<String>,
    #[serde(default)]
    pub context_length: Option<usize>,
    #[serde(default)]
    pub context_window: Option<usize>,
    #[serde(default)]
    pub max_completion_tokens: Option<usize>,
    #[serde(default)]
    pub max_output_tokens: Option<usize>,
    #[serde(default)]
    pub limit: Option<ModelLimits>,
    #[serde(default)]
    pub input_modalities: Vec<String>,
    #[serde(default)]
    pub modalities: Option<ModelModalities>,
    #[serde(default)]
    pub supported_endpoints: Vec<String>,
    #[serde(default)]
    pub pricing: Option<ModelPricing>,
    #[serde(default)]
    pub reasoning: Option<bool>,
    #[serde(default)]
    pub tool_call: Option<bool>,
    #[serde(default)]
    pub requires_approved_access: Option<bool>,
    #[serde(default)]
    pub access_status: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct ModelLimits {
    #[serde(default)]
    pub context: Option<usize>,
    #[serde(default)]
    pub output: Option<usize>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct ModelModalities {
    #[serde(default)]
    pub input: Vec<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct ModelPricing {
    #[serde(default)]
    pub input: Option<f64>,
    #[serde(default)]
    pub output: Option<f64>,
}
