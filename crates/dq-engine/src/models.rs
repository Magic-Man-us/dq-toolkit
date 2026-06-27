use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocRecord {
    pub title: String,
    #[serde(default)]
    pub anchor: Option<String>,
    #[serde(default)]
    pub heading_level: i32,
    #[serde(default)]
    pub md_text: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub page: String,
    #[serde(default)]
    pub source_site: String,
    /// The `## Section` grouping this page falls under in its llms.txt index
    /// (e.g. "Api Python", "Examples"). `None` when the source has no sections.
    #[serde(default)]
    pub category: Option<String>,
}
