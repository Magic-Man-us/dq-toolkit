//! Read-only views over the existing offline tools. Resource URIs never resolve to files or network requests.
use crate::tools;
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use rmcp::model::{ErrorData, ReadResourceResult, Resource, ResourceContents, ResourceTemplate};
use serde_json::{json, Value};

const ROOT: &str = "dq://index/";

pub fn list() -> Vec<Resource> {
    vec![
        Resource::new("dq://index/code", "Code repositories")
            .with_description(
                "Repositories, symbol counts and revision status. Use the definition template for a symbol.",
            )
            .with_mime_type("application/json"),
        Resource::new("dq://index/docs", "Documentation sets")
            .with_description(
                "Indexed sets and refresh status. Use the docs template with a set name and query.",
            )
            .with_mime_type("application/json"),
        Resource::new("dq://index/pydantic", "Pydantic documentation")
            .with_description(
                "Browse the offline documentation tree. Follow resource_uri links for branches and sections.",
            )
            .with_mime_type("application/json"),
    ]
}

pub fn templates() -> Vec<ResourceTemplate> {
    vec![
        ResourceTemplate::new("dq://index/definition/{name}", "Code definitions")
            .with_description("Find definitions by symbol name across indexed repositories.")
            .with_mime_type("application/json"),
        ResourceTemplate::new("dq://index/docs/{site}/{query}", "Search documentation")
            .with_description("Search a documentation set by name and lexical query.")
            .with_mime_type("application/json"),
        ResourceTemplate::new("dq://index/pydantic/{query}", "Browse Pydantic")
            .with_description("Use a percent-encoded branch path such as docs%2Fai%2F or a topic.")
            .with_mime_type("application/json"),
        ResourceTemplate::new("dq://index/record/{url}", "Indexed record")
            .with_description("Read a code or doc result by its percent-encoded index URL.")
            .with_mime_type("application/json"),
    ]
}

fn parameter(raw: &str) -> Option<String> {
    if raw.len() > 12288 {
        return None;
    }
    let s = percent_decode_str(raw).decode_utf8().ok()?;
    (!s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .then(|| s.into_owned())
}

fn request(uri: &str) -> Option<(&'static str, Value)> {
    let tail = uri.strip_prefix(ROOT)?;
    if tail.contains(['?', '#']) {
        return None;
    }
    Some(match tail.split('/').collect::<Vec<_>>().as_slice() {
        ["code" | "docs"] => (
            "list_sources",
            json!({"kind": if tail=="code" {"code"} else {"doc"}}),
        ),
        ["pydantic"] => ("search_pydantic", json!({"query":"docs/"})),
        ["pydantic", query] => ("search_pydantic", json!({"query":parameter(query)?})),
        ["definition", name] => ("goto_definition", json!({"name":parameter(name)?})),
        ["docs", site, query] => (
            "search_index",
            json!({"site":parameter(site)?,"query":parameter(query)?,"mode":"lexical","kind":"doc"}),
        ),
        ["record", url] => ("get_record", json!({"url":parameter(url)?})),
        _ => return None,
    })
}

fn links(body: &mut Value) {
    for (group, key, route) in [
        ("branches", "path", "pydantic"),
        ("results", "url", "record"),
    ] {
        if let Some(rows) = body.get_mut(group).and_then(Value::as_array_mut) {
            for row in rows {
                if let Some(value) = row.get(key).and_then(Value::as_str) {
                    row["resource_uri"] = json!(format!(
                        "{ROOT}{route}/{}",
                        utf8_percent_encode(value, NON_ALPHANUMERIC)
                    ));
                }
            }
        }
    }
}

pub fn read(
    uri: &str,
    session: &mut dq_sql::session::Session,
) -> Result<ReadResourceResult, ErrorData> {
    let (tool, args) = request(uri)
        .ok_or_else(|| ErrorData::resource_not_found("Unknown index resource", None))?;
    let mut body = tools::dispatch(session, tool, &args)
        .map_err(|_| ErrorData::internal_error("Index read failed", None))?;
    links(&mut body);
    let text = tools::encode(&body)
        .map_err(|_| ErrorData::internal_error("Index resource too large", None))?;
    Ok(ReadResourceResult::new(vec![ResourceContents::text(
        text, uri,
    )
    .with_mime_type("application/json")]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_paths_and_urls_round_trip_once() {
        let mut body = json!({"branches":[{"path":"docs/ai/"}],"results":[{"url":"https://example.org/a%20b?q=2#§"}]});
        links(&mut body);
        for (key, field, arg) in [("branches", "path", "query"), ("results", "url", "url")] {
            let row = &body[key][0];
            let (_, args) = request(row["resource_uri"].as_str().unwrap()).unwrap();
            assert_eq!(args[arg], row[field]);
        }
    }

    #[test]
    fn only_index_queries_are_routable() {
        for uri in [
            "file:///etc/hosts",
            "dq://index/fetch_doc_page/url",
            "dq://index/record/",
            "dq://index/docs/x/%00",
            "dq://index/pydantic/x/y",
        ] {
            assert!(request(uri).is_none());
        }
        assert_eq!(
            request("dq://index/docs/ai/tool%20search").unwrap().1["query"],
            "tool search"
        );
    }
}
