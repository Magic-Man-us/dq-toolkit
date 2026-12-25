//! Use the engine's serialized row types directly. The remaining envelopes
//! describe JSON assembled by the dispatcher without re-parsing each result.
#![allow(dead_code)]

use dq_sql::query::{Branch, Neighborhood, Passage, Ref, SearchHit, SearchMode};
pub(super) use dq_sql::query::{FullRecord, RepoInfo, Report, SchemaObject, SourceInfo};
use schemars::JsonSchema;

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct Rows<T> {
    results: Vec<T>,
    note: Option<String>,
}

#[derive(JsonSchema)]
pub(super) struct NoHandle {}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct Search {
    results: Vec<SearchHit>,
    total: i64,
    mode: SearchMode,
    note: Option<String>,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct Document {
    url: String,
    body: String,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct Definition {
    name: String,
    repo: String,
    path: String,
    lang: String,
    url: String,
    kind: String,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Reference {
    name: String,
    #[schemars(flatten)]
    location: Ref,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct References {
    results: Vec<Reference>,
    #[schemars(skip_serializing_if = "Option::is_none", with = "bool")]
    truncated: Option<bool>,
    note: Option<String>,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct Explore<T> {
    definitions: Vec<T>,
    references: Vec<Reference>,
    total_references: i64,
    note: Option<String>,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct Hit {
    repo: String,
    path: String,
    text: String,
    line: usize,
    col: usize,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
struct DocHit {
    repo: String,
    path: String,
    lang: String,
    signature: String,
    url: String,
    passage: Passage,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct Lookup {
    mode: String,
    scope: String,
    total: i64,
    branches: Vec<Branch>,
    results: Vec<DocHit>,
    graph: Option<Neighborhood>,
    #[schemars(skip_serializing_if = "Option::is_none", with = "String")]
    note: Option<String>,
}
