//! Output contracts for the tools shared by standalone DQ and the catalog reader.
//! Build these only during discovery. The hot path already has the result as JSON.

use serde_json::{json, Value};

fn object(properties: Value, optional: &[&str]) -> Value {
    let required: Vec<_> = properties
        .as_object()
        .unwrap()
        .keys()
        .filter(|key| !optional.contains(&key.as_str()))
        .collect();
    json!({"type":"object", "properties":properties, "required":required,
           "additionalProperties":false})
}

fn array(items: Value) -> Value {
    json!({"type":"array","items":items})
}

fn rows(item: Value) -> Value {
    object(
        json!({"results":array(item), "note":{"type":["string","null"]}}),
        &[],
    )
}

fn record(handles: bool) -> Value {
    let mut fields = json!({
        "repo":{"type":"string"}, "path":{"type":"string"}, "lang":{"type":"string"},
        "signature":{"type":"string"}, "url":{"type":"string"}, "body":{"type":"string"}
    });
    if handles {
        fields["id"] = json!({"type":"string"});
        fields["revision"] = json!({"type":"string"});
        fields["kind"] = json!({"type":"string"});
    }
    fields
}

fn definition() -> Value {
    object(
        json!({
            "name":{"type":"string"}, "repo":{"type":"string"}, "path":{"type":"string"},
            "lang":{"type":"string"}, "url":{"type":"string"}, "kind":{"type":"string"}
        }),
        &[],
    )
}

fn reference() -> Value {
    object(
        json!({
            "name":{"type":"string"}, "repo":{"type":"string"}, "path":{"type":"string"},
            "line":{"type":"integer"}, "col":{"type":"integer"}, "text":{"type":"string"}
        }),
        &["text"],
    )
}

fn relation() -> Value {
    json!({"type":"string", "enum":["inherits","defines","member_of","depends_on",
          "references","example","related_to","suggested_by"]})
}

fn lookup() -> Value {
    let passage = object(
        json!({
            "section_line":{"type":"integer"}, "matched_text":{"type":"boolean"},
            "text":{"type":"string"}, "clipped":{"type":"boolean"},
            "next_url":{"type":["string","null"]}
        }),
        &[],
    );
    let hit = object(
        json!({
            "repo":{"type":"string"}, "path":{"type":"string"}, "lang":{"type":"string"},
            "signature":{"type":"string"}, "url":{"type":"string"}, "passage":passage
        }),
        &[],
    );
    let branch = object(
        json!({"path":{"type":"string"},"sections":{"type":"integer"}}),
        &[],
    );
    let suggestion = object(
        json!({
            "relation":relation(), "signature":{"type":"string"}, "url":{"type":"string"},
            "via":array(json!({"type":"string"}))
        }),
        &[],
    );
    let graph = object(
        json!({
            "source_url":{"type":"string"}, "neighbors_used":{"type":"integer"},
            "suggestions":array(suggestion)
        }),
        &[],
    );
    object(
        json!({
            "mode":{"type":"string"}, "scope":{"type":"string"}, "total":{"type":"integer"},
            "branches":array(branch), "results":array(hit), "graph":{"anyOf":[graph,{"type":"null"}]},
            "note":{"type":"string"}
        }),
        &["note"],
    )
}

fn scan() -> Value {
    let check = object(
        json!({
            "mode":{"type":"string"}, "hit":{"type":"integer","minimum":0}, "total":{"type":"integer"}
        }),
        &["hit", "total"],
    );
    let hit = object(
        json!({
            "url":{"type":"string"}, "signature":{"type":"string"}, "lang":{"type":"string"},
            "from":{"type":"integer","minimum":0}, "relation":relation(), "preview":{"type":"string"}
        }),
        &["from", "relation", "preview"],
    );
    object(
        json!({
            "checks":array(check), "results":array(hit), "clipped":{"type":"boolean"},
            "note":{"type":["string","null"]}
        }),
        &[],
    )
}

/// Describe the actual response for this profile, including omitted vs. nullable fields.
pub(super) fn schema(name: &str, reader: bool) -> Value {
    match name {
        "search_index" => {
            let mut hit = record(true);
            hit["snippet"] = json!({"type":"string"});
            hit["truncated"] = json!({"type":"boolean"});
            hit["retrieve"] = json!({"type":"string"});
            object(
                json!({
                    "results":array(object(hit, &["body"])), "total":{"type":"integer"},
                    "mode":{"type":"string","enum":["lexical","hybrid","vector"]},
                    "note":{"type":["string","null"]}
                }),
                &[],
            )
        }
        "search_pydantic" => lookup(),
        "scan_pydantic" => scan(),
        "get_record" | "get_records" => rows(object(record(!reader), &[])),
        "fetch_doc_page" => rows(object(
            json!({"url":{"type":"string"},"body":{"type":"string"}}),
            &[],
        )),
        "goto_definition" => rows(definition()),
        "find_references" => object(
            json!({
                "results":array(reference()), "truncated":{"type":"boolean"},
                "note":{"type":["string","null"]}
            }),
            &["truncated"],
        ),
        "explore_symbol" => {
            // The standalone command hydrates bodies; the reader returns symbol locations.
            let def = if reader {
                definition()
            } else {
                object(record(true), &[])
            };
            object(
                json!({
                    "definitions":array(def), "references":array(reference()),
                    "total_references":{"type":"integer"}, "note":{"type":["string","null"]}
                }),
                &[],
            )
        }
        "grep_source" | "ast_query" => rows(object(
            json!({
                "repo":{"type":"string"}, "path":{"type":"string"}, "text":{"type":"string"},
                "line":{"type":"integer"}, "col":{"type":"integer"}
            }),
            &[],
        )),
        "list_sources" if reader => {
            // Source-specific freshness details are flattened into this object.
            let freshness = json!({
                "type":["object","null"],
                "properties":{
                    "status":{"type":"string"}, "verified_at":{"type":["integer","null"]},
                    "stale_after_seconds":{"type":["integer","null"]},
                    "applied_seq":{"type":["integer","null"]}
                },
                "required":["status","verified_at","stale_after_seconds","applied_seq"]
            });
            rows(object(
                json!({
                    "repo":{"type":"string"}, "symbols":{"type":"integer"}, "kind":{"type":"string"},
                    "indexed_at":{"type":"integer"}, "freshness":freshness
                }),
                &[],
            ))
        }
        "list_repos" | "list_sources" => rows(object(
            json!({
                "repo":{"type":"string"}, "symbols":{"type":"integer"}
            }),
            &[],
        )),
        "inspect_schema" => rows(object(
            json!({
                "type":{"type":"string","enum":["table","view"]}, "name":{"type":"string"},
                "columns":array(json!({"type":"string"}))
            }),
            &[],
        )),
        _ => unreachable!("missing reader output schema for {name}"),
    }
}
