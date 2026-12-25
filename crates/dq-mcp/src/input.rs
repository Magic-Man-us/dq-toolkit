//! Input contracts for SDK discovery. The engine validates the original
//! arguments so omissions and explicit nulls retain their distinct meanings.
#![allow(dead_code)]

use schemars::JsonSchema;

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct ScanPydantic {
    #[schemars(extend("maxItems" = 16, "minItems" = 1), inner(length(min = 1, max = 512)))]
    queries: Vec<String>,
    /// Maximum graph expansions for the whole batch. from indexes the parent result.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 0, "maximum" = 4, "minimum" = 0))]
    follow: Option<i64>,
    /// Maximum UTF-8 bytes in the returned JSON text.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 4096, "maximum" = 16384, "minimum" = 1024))]
    max_bytes: Option<i64>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("default" = "fast", "enum" = ["fast", "auto"]))]
    mode: Option<String>,
    /// Current docs by default. AI includes Graph, Harness and blog articles. Use blog for all Pydantic articles. Graph covers its guides and API. Harness covers its guides. Dev and archive are opt-in.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("default" = "all", "enum" = ["all", "ai", "blog", "graph", "harness", "validation", "settings", "logfire", "jiter", "monty", "httpx2", "dev", "archive"]))]
    scope: Option<String>,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct SearchPydantic {
    #[schemars(extend("maxLength" = 2048, "minLength" = 1))]
    query: String,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 5, "maximum" = 20, "minimum" = 1))]
    limit: Option<i64>,
    /// Use auto for paths and URLs. Exact returns no semantic guesses.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("default" = "auto", "enum" = ["auto", "exact", "hybrid", "lexical", "vector"]))]
    mode: Option<String>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 0, "maximum" = 4000, "minimum" = 0))]
    offset: Option<i64>,
    /// Rank connections for the first result in this scope. related_to and suggested_by are inferred. via lists supporting neighbor URLs.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 0, "maximum" = 12, "minimum" = 0))]
    related: Option<i64>,
    /// Current docs by default. AI includes Graph, Harness and blog articles. Use blog for all Pydantic articles. Graph covers its guides and API. Harness covers its guides. Dev and archive are opt-in.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("default" = "all", "enum" = ["all", "ai", "blog", "graph", "harness", "validation", "settings", "logfire", "jiter", "monty", "httpx2", "dev", "archive"]))]
    scope: Option<String>,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct ScanIndex {
    #[schemars(extend("maxItems" = 16, "minItems" = 1), inner(length(min = 1, max = 512)))]
    queries: Vec<String>,
    /// Experimental documentation-only page and section retrieval for prose questions. Returns a bounded candidate set.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "bool", extend("default" = false))]
    hierarchical: Option<bool>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("enum" = ["code", "doc"]))]
    kind: Option<String>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 4096, "maximum" = 16384, "minimum" = 1024))]
    max_bytes: Option<i64>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("default" = "lexical", "enum" = ["lexical", "hybrid", "vector"]))]
    mode: Option<String>,
    /// Experimental local ranking of the first 20 documentation candidates by heading, page and links.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "bool", extend("default" = false))]
    rerank: Option<bool>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("maxLength" = 512, "minLength" = 1, "pattern" = "\\S"))]
    site: Option<String>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("pattern" = "^[a-z0-9][a-z0-9_-]{0,63}$"))]
    task: Option<String>,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct ResolveRecords {
    #[schemars(extend("maxItems" = 16, "minItems" = 1), inner(regex(pattern = "^dq_[0-9a-f]{32}$")))]
    ids: Vec<String>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 4000, "maximum" = 100000, "minimum" = 1))]
    max_chars: Option<i64>,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct GetCitations {
    #[schemars(extend("maxItems" = 16, "minItems" = 1), inner(regex(pattern = "^dq_[0-9a-f]{32}$")))]
    ids: Vec<String>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("default" = "markdown", "enum" = ["markdown", "json"]))]
    format: Option<String>,
}

#[derive(JsonSchema)]
#[schemars(inline, deny_unknown_fields)]
pub(super) struct Annotation {
    #[schemars(extend("pattern" = "^dq_[0-9a-f]{32}$"))]
    id: String,
    #[schemars(extend("enum" = ["verified", "supporting", "unhelpful", "obsolete"]))]
    outcome: String,
    #[schemars(extend("pattern" = "^[0-9a-f]{32}$"))]
    revision: String,
    #[schemars(extend("maximum" = 5, "minimum" = 1))]
    usefulness: i64,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("pattern" = "^[a-z0-9][a-z0-9_-]{0,63}$"))]
    alias: Option<String>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "Vec<String>", extend("maxItems" = 8), inner(regex(pattern = "^[a-z0-9][a-z0-9_-]{0,63}$")))]
    tags: Option<Vec<String>>,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
pub(super) struct AnnotateRecords {
    #[schemars(extend("maxItems" = 16, "minItems" = 1))]
    records: Vec<Annotation>,
    #[schemars(extend("pattern" = "^[a-z0-9][a-z0-9_-]{0,63}$"))]
    task: String,
}

#[derive(JsonSchema)]
#[schemars(deny_unknown_fields, extend("anyOf" = [{"required": ["task"]}, {"required": ["tag"]}, {"required": ["alias"]}]))]
pub(super) struct RecallRecords {
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("pattern" = "^[a-z0-9][a-z0-9_-]{0,63}$"))]
    alias: Option<String>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("maximum" = 50, "minimum" = 1))]
    limit: Option<i64>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("pattern" = "^[a-z0-9][a-z0-9_-]{0,63}$"))]
    tag: Option<String>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("pattern" = "^[a-z0-9][a-z0-9_-]{0,63}$"))]
    task: Option<String>,
}

#[derive(JsonSchema)]
pub(super) struct SearchIndex {
    #[schemars(flatten)]
    search: ReaderSearch,
    /// Experimental documentation-only page and section retrieval for prose questions. Returns a bounded candidate set.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "bool", extend("default" = false))]
    hierarchical: Option<bool>,
    /// Experimental local ranking of the first 20 documentation candidates by heading, page and links.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "bool", extend("default" = false))]
    rerank: Option<bool>,
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("pattern" = "^[a-z0-9][a-z0-9_-]{0,63}$"))]
    task: Option<String>,
}

#[derive(JsonSchema)]
pub(super) struct ReaderSearch {
    /// Full-text query
    #[schemars(extend("minLength" = 1))]
    query: String,
    /// llms.txt section grouping (docs only)
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String")]
    category: Option<String>,
    /// Resolve each truncated hit's full body inline in the same search
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "bool", extend("default" = false))]
    full: Option<bool>,
    /// Scope to code symbols or doc records
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("enum" = ["code", "doc"]))]
    kind: Option<String>,
    /// Max results
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 5, "maximum" = 50, "minimum" = 1))]
    limit: Option<i64>,
    /// With full=true, cap each hydrated body to this many chars
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("minimum" = 1))]
    max_chars: Option<i64>,
    /// Ranking: BM25 + vectors fused, BM25 only, or vectors only
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("default" = "hybrid", "enum" = ["hybrid", "lexical", "vector"]))]
    mode: Option<String>,
    /// Leading matches to skip (page start)
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("default" = 0, "minimum" = 0))]
    offset: Option<i64>,
    /// Limit to one repo/doc set
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String")]
    site: Option<String>,
}

#[derive(JsonSchema)]
pub(super) struct GetRecord {
    /// Resolvable record URL / file#Lstart-Lend handle
    #[schemars(extend("minLength" = 1))]
    url: String,
}

#[derive(JsonSchema)]
pub(super) struct FetchDocPage {
    /// Exact doc-record url (from a search/get hit) to re-fetch live
    #[schemars(extend("minLength" = 1))]
    url: String,
}

#[derive(JsonSchema)]
pub(super) struct GotoDefinition {
    /// Exact symbol name
    #[schemars(extend("minLength" = 1))]
    name: String,
}

#[derive(JsonSchema)]
pub(super) struct FindReferences {
    /// Exact symbol name
    #[schemars(extend("minLength" = 1))]
    name: String,
    /// Read each call-site's source line into `text`
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "bool", extend("default" = false))]
    context: Option<bool>,
    /// Maximum references to return. Omit for all.
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("maximum" = u32::MAX, "minimum" = 1))]
    limit: Option<i64>,
    /// Limit to one repo/doc set
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String")]
    site: Option<String>,
}

#[derive(JsonSchema)]
pub(super) struct ExploreSymbol {
    /// Exact symbol name
    #[schemars(extend("minLength" = 1))]
    name: String,
    /// Read each reference's call-site source line into `text`
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "bool", extend("default" = false))]
    context: Option<bool>,
    /// Cap on returned references; null = all
    #[schemars(extend("default" = 50, "minimum" = 0))]
    max_refs: Option<i64>,
    /// Limit to one repo/doc set
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String")]
    site: Option<String>,
}

#[derive(JsonSchema)]
pub(super) struct GetRecords {
    /// Record urls to fetch full bodies for
    #[schemars(extend("maxItems" = 100, "minItems" = 1))]
    urls: Vec<String>,
    /// Cap each body to this many chars
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "i64", extend("minimum" = 1))]
    max_chars: Option<i64>,
}

#[derive(JsonSchema)]
pub(super) struct GrepSource {
    /// Regex pattern (raw source search)
    #[schemars(extend("minLength" = 1))]
    pattern: String,
    /// Language filter (rust|python|typescript|javascript|go|…)
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String")]
    lang: Option<String>,
    /// Limit to one repo/doc set
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String")]
    site: Option<String>,
}

#[derive(JsonSchema)]
pub(super) struct AstQuery {
    /// Language (python|rust|typescript|javascript|go)
    lang: String,
    /// Tree-sitter structural query
    #[schemars(extend("minLength" = 1))]
    query: String,
    /// Limit to one repo/doc set
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String")]
    site: Option<String>,
}

#[derive(JsonSchema)]
pub(super) struct Empty {}

#[derive(JsonSchema)]
pub(super) struct ListSources {
    /// Filter to doc sets or code repos
    #[schemars(default, skip_serializing_if = "Option::is_none", with = "String", extend("enum" = ["code", "doc"]))]
    kind: Option<String>,
}
