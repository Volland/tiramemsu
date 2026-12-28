#![doc = include_str!("../README.md")]
// @lat: [[api#MCP Tools]]

mod branches;
mod config;
mod prompts;
mod resources;
pub mod tools;

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use serde_json::{json, Value as J};
use tiramemsu_json::Database;

pub use config::{
    parse_args, Budget, Command, Config, DEFAULT_MAX_BYTES, DEFAULT_MAX_ROWS, DEFAULT_TIMEOUT_MS,
    USAGE,
};
pub use resources::{RpcError, MAX_SUBSCRIPTIONS, RESOURCE_NOT_FOUND};
pub use tools::ToolError;

/// The MCP protocol revision this server implements.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Every revision a client may ask for; any other request gets
/// [`PROTOCOL_VERSION`], and the client decides whether to go on.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// JSON-RPC: the message is not JSON.
pub const PARSE_ERROR: i64 = -32700;
/// JSON-RPC: the message is not a request.
pub const INVALID_REQUEST: i64 = -32600;
/// JSON-RPC: the method does not exist.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC: the parameters are malformed (also an unknown tool).
pub const INVALID_PARAMS: i64 = -32602;

const INSTRUCTIONS: &str = "Tiramemsu is a bitemporal, never-forget memory: every fact is a \
statement (s, p, o) with its own id (eid), and an eid can be the subject or object of another \
statement, so sources, confidence and beliefs are layers on facts. Nothing is deleted: supersede \
corrects a fact and keeps the old one visible in asOf and history views. Terms are JSON: \
{\"iri\": \"urn:tiramemsu:v:alice\"} is v:alice in SPARQL and Cypher, a plain string is a string \
literal, and {\"stmt\": eid} names a statement. Use query for SPARQL or Cypher reads, text_search \
for recall by words, conflicts to see disagreeing values with their evidence, preview_bundle to \
see what an import would do, and assert, confirm, supersede and import_bundle to write. save_answer keeps \
an answer; check_answers says when it is stale or needs a recheck, and refresh_answer re-runs it. \
Each saved answer is also the resource tiramemsu://answers/<name>, whose pending flag says a check could \
mark it; subscribe to hear when it may have changed.";

/// A memory server over one database file: a JSON-RPC 2.0 message in, a message
/// out, with no transport of its own. [`Server::serve`] drives it over lines of
/// a reader and a writer (stdio for the binary).
#[derive(Debug)]
pub struct Server {
    db: Database,
    config: Config,
    /// The negotiated protocol revision; the newest until a client initializes.
    protocol: String,
    branches: branches::Branches,
    /// The client sent `notifications/initialized`; no notification goes out before.
    initialized: bool,
    /// Change detection for resources (subscriptions, heads, answer names).
    watch: resources::Watch,
    /// Notifications waiting to be written after the current response.
    outbox: Vec<J>,
    /// A request since the last detection may have changed the memory.
    changed: bool,
}

impl Server {
    /// Opens (creating if needed) the configured database.
    ///
    /// # Errors
    ///
    /// The bridge's error when the file cannot be opened, such as `ForeignFile`,
    /// `FormatVersion` or `Sqlite`.
    pub fn open(config: Config) -> Result<Server, ToolError> {
        let path = config
            .db
            .to_str()
            .ok_or_else(|| ToolError::new("InvalidArgument", "the database path is not UTF-8"))?;
        let db = Database::open(path, &json!({ "textIndex": config.text_index }))?;
        let server = Server {
            db,
            config,
            protocol: PROTOCOL_VERSION.to_string(),
            branches: branches::Branches::default(),
            initialized: false,
            watch: resources::Watch::default(),
            outbox: Vec::new(),
            changed: false,
        };
        // reclaim the files of forks discarded or expired long ago
        let _ = server.branches.prune(&server.db, &server.config);
        Ok(server)
    }

    /// The configuration the server runs with.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The MCP definitions of the tools this server offers (`tools/list`).
    pub fn tools(&self) -> Vec<J> {
        let mut defs = tools::definitions(&self.config);
        for d in &mut defs {
            if let Some(props) = d["inputSchema"]["properties"].as_object_mut() {
                props.insert("branch".into(), branches::branch_schema());
            }
        }
        defs.extend(branches::definitions(&self.config));
        defs
    }

    /// One tool call: the fork tools, or a memory tool on the main database or,
    /// with `branch`, on that fork (the response then names it).
    fn dispatch(&self, name: &str, args: &J) -> Option<Result<J, ToolError>> {
        if let Some(r) = branches::call(&self.branches, &self.db, &self.config, name, args) {
            return Some(r);
        }
        let (branch, rest) = match branches::split_branch(args) {
            Ok(v) => v,
            Err(e) => return Some(Err(e)),
        };
        let Some(branch) = branch else {
            return tools::call(&self.db, &self.config, name, &rest);
        };
        // an unknown tool stays unknown, with or without a branch
        if !tools::exists(&self.config, name) {
            return None;
        }
        Some(
            self.branches
                .with(&self.db, &self.config, &branch, |child, label| {
                    tools::call(child, &self.config, name, &rest).map(|r| {
                        r.map(|mut out| {
                            if let J::Object(m) = &mut out {
                                m.insert("branch".into(), json!(label));
                            }
                            out
                        })
                    })
                })
                .and_then(|r| r.unwrap_or_else(|| Err(ToolError::new("UnknownTool", name)))),
        )
    }

    /// Runs one tool and returns its structured result.
    ///
    /// # Errors
    ///
    /// The tool's [`ToolError`]; an unknown tool is `UnknownTool`.
    pub fn call_tool(&self, name: &str, args: &J) -> Result<J, ToolError> {
        self.dispatch(name, args)
            .unwrap_or_else(|| Err(ToolError::new("UnknownTool", format!("no tool {name:?}"))))
    }

    /// Handles one line of JSON-RPC text: a message or a batch. Returns the
    /// response text, or `None` when there is nothing to answer (notifications,
    /// responses, blank lines).
    pub fn handle(&mut self, line: &str) -> Option<String> {
        if line.trim().is_empty() {
            return None;
        }
        let out = match serde_json::from_str::<J>(line) {
            Ok(msg) => self.handle_value(msg)?,
            Err(e) => error_response(J::Null, PARSE_ERROR, &format!("not JSON: {e}")),
        };
        Some(out.to_string())
    }

    /// [`Server::handle`] on a parsed message or batch. Notifications the
    /// message causes are queued for [`Server::take_notifications`].
    pub fn handle_value(&mut self, msg: J) -> Option<J> {
        let out = self.handle_message_or_batch(msg);
        if self.initialized && std::mem::take(&mut self.changed) {
            self.detect(false);
        }
        out
    }

    /// The notifications queued since the last call, in order: write them after
    /// the response to the message that caused them.
    pub fn take_notifications(&mut self) -> Vec<J> {
        std::mem::take(&mut self.outbox)
    }

    /// One watch tick: looks for writes by other processes and queues the
    /// notifications they cause. Reads only, and only when a watched head moved.
    pub fn tick(&mut self) {
        if self.initialized {
            self.detect(true);
        }
    }

    fn detect(&mut self, tick: bool) {
        let found = self
            .watch
            .detect(&self.db, &self.branches, &self.config, tick);
        self.outbox.extend(found);
    }

    fn handle_message_or_batch(&mut self, msg: J) -> Option<J> {
        match msg {
            J::Array(batch) if batch.is_empty() => {
                Some(error_response(J::Null, INVALID_REQUEST, "an empty batch"))
            }
            J::Array(batch) => {
                let out: Vec<J> = batch.into_iter().filter_map(|m| self.message(m)).collect();
                (!out.is_empty()).then_some(J::Array(out))
            }
            m => self.message(m),
        }
    }

    /// One message: a request gets a response, a notification or a response from
    /// the client gets nothing.
    fn message(&mut self, msg: J) -> Option<J> {
        let J::Object(o) = &msg else {
            return Some(error_response(
                J::Null,
                INVALID_REQUEST,
                "a message is an object",
            ));
        };
        let id = o.get("id").cloned();
        if o.get("jsonrpc").and_then(J::as_str) != Some("2.0") {
            return Some(error_response(
                id.unwrap_or(J::Null),
                INVALID_REQUEST,
                "jsonrpc must be \"2.0\"",
            ));
        }
        let Some(method) = o.get("method").and_then(J::as_str) else {
            if o.contains_key("result") || o.contains_key("error") {
                return None; // a response; this server sends no requests
            }
            return Some(error_response(
                id.unwrap_or(J::Null),
                INVALID_REQUEST,
                "a request needs a method",
            ));
        };
        let params = o.get("params").cloned().unwrap_or(J::Null);
        let Some(id) = id else {
            // notifications (initialized, cancelled, ...) need no answer
            if method == "notifications/initialized" && !self.initialized {
                self.initialized = true;
                // record the current state, so only later changes notify
                self.detect(false);
                self.outbox.clear();
            }
            return None;
        };
        if !matches!(id, J::String(_) | J::Number(_)) {
            return Some(error_response(
                J::Null,
                INVALID_REQUEST,
                "id must be a string or a number",
            ));
        }
        if method == "tools/call" {
            self.changed = true;
        }
        Some(match self.request(method, &params) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(e) => {
                let mut r = error_response(id, e.code, &e.message);
                if let Some(d) = e.data {
                    r["error"]["data"] = d;
                }
                r
            }
        })
    }

    /// Whether `title` fields go out on resources and prompts (from 2025-06-18).
    fn titles(&self) -> bool {
        self.protocol.as_str() >= "2025-06-18"
    }

    /// The names of the tools `tools/list` returns.
    fn listed(&self) -> BTreeSet<String> {
        self.tools()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect()
    }

    /// The fork a prompt names: a reading prompt's `branch` must be a live
    /// fork, as for a tool; a prompt that may make the fork takes a label that
    /// is not a path.
    // @tg: implements:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy]]
    fn prompt_fork(&self, name: &str, args: &J) -> Result<(), RpcError> {
        let get = |k: &str| args.get(k).and_then(J::as_str).filter(|s| !s.is_empty());
        match name {
            "check-before-you-answer" | "review-a-merge" => {
                if let Some(b) = get("branch") {
                    branches::Branches::resolve(&self.db, b)?;
                }
            }
            _ => {
                for b in [get("branch"), get("label")].into_iter().flatten() {
                    if b.contains(['/', '\\']) || b.starts_with('.') {
                        return Err(RpcError::coded(
                            "PathNotAllowed",
                            format!("{b:?} is a path, not a fork label"),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn uri(params: &J) -> Result<&str, RpcError> {
        params
            .get("uri")
            .and_then(J::as_str)
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "the request needs a uri"))
    }

    fn request(&mut self, method: &str, params: &J) -> Result<J, RpcError> {
        match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(J::as_str);
                self.protocol = match asked {
                    Some(v) if SUPPORTED_PROTOCOL_VERSIONS.contains(&v) => v.to_string(),
                    _ => PROTOCOL_VERSION.to_string(),
                };
                Ok(json!({
                    "protocolVersion": self.protocol,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": true, "listChanged": true },
                        "prompts": { "listChanged": false },
                    },
                    "serverInfo": {
                        "name": "tiramemsu-mcp",
                        "title": "Tiramemsu memory",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": INSTRUCTIONS,
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": self.tools() })),
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(J::as_str)
                    .ok_or_else(|| RpcError::new(INVALID_PARAMS, "tools/call needs a tool name"))?;
                let args = params.get("arguments").unwrap_or(&J::Null);
                match self.dispatch(name, args) {
                    None => Err(RpcError::new(
                        INVALID_PARAMS,
                        format!("unknown tool {name:?}"),
                    )),
                    Some(r) => Ok(self.tool_result(r)),
                }
            }
            "resources/list" => resources::list(&self.db, self.titles()),
            "resources/templates/list" => Ok(resources::templates(self.titles())),
            "resources/read" => {
                resources::read(&self.db, &self.branches, &self.config, Self::uri(params)?)
            }
            "resources/subscribe" => {
                let uri = Self::uri(params)?;
                self.watch
                    .subscribe(&self.db, &self.branches, &self.config, uri)?;
                Ok(json!({}))
            }
            "resources/unsubscribe" => {
                self.watch.unsubscribe(Self::uri(params)?)?;
                Ok(json!({}))
            }
            "prompts/list" => Ok(prompts::list(self.config.read_only, self.titles())),
            "prompts/get" => {
                let name = params.get("name").and_then(J::as_str).ok_or_else(|| {
                    RpcError::new(INVALID_PARAMS, "prompts/get needs a prompt name")
                })?;
                let args = params.get("arguments").unwrap_or(&J::Null);
                self.prompt_fork(name, args)?;
                prompts::get(name, args, &self.listed(), self.config.read_only)
            }
            other => Err(RpcError::new(
                METHOD_NOT_FOUND,
                format!("method {other:?} not found"),
            )),
        }
    }

    /// A tool outcome as an MCP tool result: the JSON as text, plus
    /// `structuredContent` from revision 2025-06-18 on; a failure sets `isError`.
    fn tool_result(&self, r: Result<J, ToolError>) -> J {
        let (body, is_error) = match r {
            Ok(j) => (j, false),
            Err(e) => (e.to_json(), true),
        };
        let mut out = json!({
            "content": [{ "type": "text", "text": body.to_string() }],
            "isError": is_error,
        });
        if self.protocol.as_str() >= "2025-06-18" {
            out["structuredContent"] = body;
        }
        out
    }

    /// Serves newline-delimited JSON-RPC from `input` to `output` until `input`
    /// ends. A failing request is answered with an error and the next one is
    /// served; only an I/O error on the streams stops the loop. Notifications
    /// a request causes are written after its response.
    ///
    /// # Errors
    ///
    /// The I/O error that ended the loop.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            self.answer(&line?, &mut output)?;
        }
        Ok(())
    }

    /// [`Server::serve`] that also runs [`Server::tick`] every `watch_ms`
    /// milliseconds while no message arrives (`--watch-ms`), so writes by
    /// another process to the same file notify subscribers. `input` is read on
    /// its own thread; the server itself stays on this one. With `watch_ms`
    /// 0 it is [`Server::serve`].
    ///
    /// # Errors
    ///
    /// The I/O error that ended the loop.
    // @tg: implements:: [[openspec:mcp-memory-adapter#Resource change notifications]]
    pub fn serve_watching(
        &mut self,
        input: impl BufRead + Send + 'static,
        mut output: impl Write,
        watch_ms: u64,
    ) -> std::io::Result<()> {
        if watch_ms == 0 {
            return self.serve(input, output);
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in input.lines() {
                let end = line.is_err();
                if tx.send(line).is_err() || end {
                    return;
                }
            }
        });
        let every = Duration::from_millis(watch_ms);
        loop {
            match rx.recv_timeout(every) {
                Ok(line) => self.answer(&line?, &mut output)?,
                Err(RecvTimeoutError::Timeout) => {
                    self.tick();
                    self.flush_notifications(&mut output)?;
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }

    /// Handles one line and writes its response, then its notifications.
    fn answer(&mut self, line: &str, output: &mut impl Write) -> std::io::Result<()> {
        if let Some(out) = self.handle(line) {
            writeln!(output, "{out}")?;
        }
        self.flush_notifications(output)
    }

    fn flush_notifications(&mut self, output: &mut impl Write) -> std::io::Result<()> {
        for n in self.take_notifications() {
            writeln!(output, "{n}")?;
        }
        output.flush()
    }
}

fn error_response(id: J, code: i64, message: &str) -> J {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
