use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(super) struct ModelsResponse {
    #[serde(default)]
    pub data: Vec<ZaiModel>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ZaiModel {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}
