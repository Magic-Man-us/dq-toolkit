//! DQ's stdio server. rmcp owns the protocol, framing and lifecycle.
mod dq;
mod hints;
mod input;
mod output;
mod resources;
mod tools;

use dq_sql::session::Session;
use rmcp::{
    model::*, service::RequestContext, transport::stdio_pipes, RoleServer, ServerHandler,
    ServiceExt,
};
use serde_json::Value;
use std::sync::{Arc, OnceLock};
use tokio::sync::Mutex;

const INSTRUCTIONS: &str = "dq is a local code+docs index. Use `scan_index` for several queries, \
`resolve_records` for selected IDs and `get_citations` for sources. After reviewing evidence, \
`annotate_records` saves local ratings and labels. `recall_records` finds them again. \
`search_index` fuses BM25 full-text with \
semantic vectors over docs (mode='lexical' for exact names; kind='code'|'doc' to scope, site=<repo/set> to filter); `get_record` fetches a \
record's full body by url; `fetch_doc_page` re-fetches a doc record's live page (only a url already in \
the index, for a truncated or stale stored body); `goto_definition`/`find_references` are go-to-definition and \
find-references; `grep_source`/`ast_query` are regex and tree-sitter search over raw source; \
`list_repos`/`list_sources` list indexed repos and doc sets; `inspect_schema` inspects the store. Every \
result carries a `note` when a queried source is stale — relay it.";

struct Worker {
    session: Session,
    hints: Option<hints::Hints>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(hints) = &mut self.hints {
            hints.flush();
        }
    }
}

impl Worker {
    fn call(&mut self, name: &str, args: Value) -> Result<CallToolResult, dq::EngineError> {
        let start = std::time::Instant::now();
        let value = tools::dispatch(&mut self.session, name, &args)?;
        let structured = tools::reader_tool(name);
        if structured && !value.is_object() {
            return Err(dq::EngineError(format!("{name}: expected a result object")));
        }
        let text = tools::encode(&value)?;
        if let Some(hints) = &mut self.hints {
            hints.record(name, &value);
            hints.flush_due();
        }
        // Reuse the size-checked encoding for clients that consume text.
        let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
        result.structured_content = structured.then_some(value);
        let mut meta = MetaObject::new();
        meta.0.insert(
            "dq_worker_us".into(),
            (start.elapsed().as_micros() as u64).into(),
        );
        meta.0.insert(
            "dq_cache_hit".into(),
            (name == "search_index" && self.session.cache_hit()).into(),
        );
        result.meta = Some(meta);
        Ok(result)
    }
}

struct Dq {
    worker: Arc<Mutex<Worker>>,
    catalog: OnceLock<Vec<Tool>>,
}

impl Dq {
    fn tools(&self) -> &[Tool] {
        self.catalog.get_or_init(tools::definitions)
    }

    // SQLite, the embedding model and the live HTTP fetch are synchronous. Keep
    // a single warm session without blocking the SDK's I/O and cancellation loop.
    async fn run<T: Send + 'static>(
        &self,
        task: impl FnOnce(&mut Worker) -> Result<T, ErrorData> + Send + 'static,
    ) -> Result<T, ErrorData> {
        let mut worker = self.worker.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || task(&mut worker))
            .await
            .map_err(|_| ErrorData::internal_error("DQ worker failed", None))?
    }
}

impl ServerHandler for Dq {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().enable_resources().build())
            .with_server_info(Implementation::new("dq", env!("CARGO_PKG_VERSION")))
            .with_instructions(if tools::reader_mode() {
                "Search the shared index with search_index, search_pydantic and scan_pydantic. Follow section URLs with get_records and relay freshness notes."
            } else { INSTRUCTIONS })
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools().iter().find(|tool| tool.name == name).cloned()
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tools().to_vec()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.run(move |worker| {
            let args = Value::Object(request.arguments.unwrap_or_default());
            let result = worker
                .call(&request.name, args)
                .unwrap_or_else(|e| CallToolResult::error(vec![ContentBlock::text(e.0)]));
            Ok(result.into())
        })
        .await
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(resources::list()))
    }

    async fn list_resource_templates(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        Ok(ListResourceTemplatesResult::with_all_items(
            resources::templates(),
        ))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        self.run(move |worker| resources::read(&request.uri, &mut worker.session).map(Into::into))
            .await
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("{} {}", env!("CARGO_BIN_NAME"), env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if std::env::var_os("DQ_MCP_PROFILE").is_some() && !tools::reader_mode() {
        eprintln!("dq-mcp: unsupported DQ_MCP_PROFILE");
        std::process::exit(2);
    }
    let server = Dq {
        worker: Arc::new(Mutex::new(Worker {
            session: Session::default(),
            hints: tools::reader_mode().then(hints::Hints::local),
        })),
        catalog: OnceLock::new(),
    };
    // Keep initialization and tool discovery responsive while the local model loads.
    if tools::reader_mode() && std::env::var("DQ_MCP_WARM").as_deref() == Ok("1") {
        let worker = server.worker.clone();
        tokio::task::spawn_blocking(move || worker.blocking_lock().session.warm_reader());
    }
    server.serve(stdio_pipes()).await?.waiting().await?;
    Ok(())
}
