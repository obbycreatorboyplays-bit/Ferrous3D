//! MCP server (Streamable HTTP, JSON-RPC 2.0), MCP client, and an OpenAI-compatible tool-calling agent.
use serde_json::{json, Value};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub mod clients;
pub mod cloud;
pub mod rustudio;
pub use cloud::{CloudConfig, CloudLink, CloudState, DEFAULT_RELAY};

pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// A tool call the server needs the app (main thread) to execute.
pub struct ToolRequest {
    pub name: String,
    pub args: Value,
    pub reply: Sender<Result<Value, String>>,
}

pub struct McpServer {
    pub port: u16,
    pub requests: Receiver<ToolRequest>,
    pub log: Arc<Mutex<Vec<String>>>,
    _thread: std::thread::JoinHandle<()>,
}

#[derive(Clone)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

impl ToolDef {
    pub fn to_mcp(&self) -> Value {
        json!({"name": self.name, "description": self.description, "inputSchema": self.schema})
    }
    pub fn to_openai(&self, prefix: &str) -> Value {
        json!({"type": "function", "function": {"name": format!("{prefix}{}", self.name), "description": self.description, "parameters": self.schema}})
    }
}

impl McpServer {
    /// Start listening on 0.0.0.0:`port` (port 0 picks a free one). `token` (if set) is required as Bearer.
    pub fn start(port: u16, tools: Vec<ToolDef>, token: Option<String>) -> anyhow::Result<McpServer> {
        clients::install_hook();
        let server = tiny_http::Server::http(("0.0.0.0", port)).map_err(|e| anyhow::anyhow!("bind failed: {e}"))?;
        let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(port);
        let (tx, rx) = channel::<ToolRequest>();
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        let th = std::thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let hdr = |name: &str| req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_string());
                let cors = [
                    tiny_http::Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap(),
                    tiny_http::Header::from_bytes("Access-Control-Allow-Headers", "Authorization, Content-Type, Accept, Mcp-Session-Id, Mcp-Protocol-Version").unwrap(),
                    tiny_http::Header::from_bytes("Access-Control-Expose-Headers", "Mcp-Session-Id").unwrap(),
                ];
                let respond = |req: tiny_http::Request, code: u16, body: String, extra: Vec<tiny_http::Header>| {
                    let mut r = tiny_http::Response::from_string(body).with_status_code(code).with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap());
                    for h in cors.iter().cloned().chain(extra) {
                        r.add_header(h);
                    }
                    let _ = req.respond(r);
                };
                if let Some(t) = &token {
                    let ok = hdr("authorization").map(|a| a == format!("Bearer {t}")).unwrap_or(false);
                    if !ok && req.method() != &tiny_http::Method::Options {
                        respond(req, 401, json!({"error": "unauthorized"}).to_string(), vec![]);
                        continue;
                    }
                }
                match req.method() {
                    tiny_http::Method::Options => {
                        respond(req, 204, String::new(), vec![]);
                        continue;
                    }
                    tiny_http::Method::Get => {
                        respond(req, 405, json!({"error": "SSE stream not supported; POST JSON-RPC to this URL"}).to_string(), vec![]);
                        continue;
                    }
                    tiny_http::Method::Delete => {
                        if let Some(sid) = hdr("mcp-session-id") {
                            clients::lan_remove(&sid);
                        }
                        respond(req, 200, "{}".into(), vec![]);
                        continue;
                    }
                    tiny_http::Method::Post => {}
                    _ => {
                        respond(req, 405, "{}".into(), vec![]);
                        continue;
                    }
                }
                let ua = hdr("user-agent").unwrap_or_default();
                let hsid = hdr("mcp-session-id");
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let msg: Value = match serde_json::from_str(&body) {
                    Ok(v) => v,
                    Err(e) => {
                        respond(req, 400, json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}}).to_string(), vec![]);
                        continue;
                    }
                };
                let batch = msg.is_array();
                let msgs: Vec<Value> = if batch { msg.as_array().cloned().unwrap_or_default() } else { vec![msg] };
                // 0.4.0: one session per `initialize`, so the app can list who is connected
                let session = match msgs.iter().find(|m| m.get("method").and_then(|x| x.as_str()) == Some("initialize")) {
                    Some(init) => {
                        let sid = format!("rb-{}", cloud::random_token(20));
                        clients::lan_initialize(&sid, init.get("params").unwrap_or(&Value::Null), &ua);
                        sid
                    }
                    None => hsid.clone().unwrap_or_else(|| format!("ua-{}", &cloud::sha256_hex(&ua)[..16])),
                };
                for m in &msgs {
                    if m.get("method").and_then(|x| x.as_str()) != Some("initialize") {
                        let tool = if m.get("method").and_then(|x| x.as_str()) == Some("tools/call") { m.pointer("/params/name").and_then(|x| x.as_str()) } else { None };
                        clients::lan_touch(&session, tool, &ua);
                    }
                }
                let mut outs = vec![];
                for m in msgs {
                    if let Some(r) = handle(&m, &tools, &tx, &log2) {
                        outs.push(r);
                    }
                }
                let sid = tiny_http::Header::from_bytes("Mcp-Session-Id", session.as_str()).unwrap();
                if outs.is_empty() {
                    respond(req, 202, String::new(), vec![sid]);
                } else {
                    let body = if batch { json!(outs).to_string() } else { outs.remove(0).to_string() };
                    respond(req, 200, body, vec![sid]);
                }
            }
        });
        Ok(McpServer { port, requests: rx, log, _thread: th })
    }

    /// Drain pending tool requests with `exec` (call from the main/UI thread every frame).
    pub fn pump(&self, mut exec: impl FnMut(&str, &Value) -> Result<Value, String>) -> usize {
        let mut n = 0;
        while let Ok(r) = self.requests.try_recv() {
            let out = exec(&r.name, &r.args);
            let _ = r.reply.send(out);
            n += 1;
        }
        n
    }
}

use std::io::Read;

pub(crate) fn handle(m: &Value, tools: &[ToolDef], tx: &Sender<ToolRequest>, log: &Arc<Mutex<Vec<String>>>) -> Option<Value> {
    let id = m.get("id").cloned();
    let method = m.get("method").and_then(|x| x.as_str()).unwrap_or("");
    let id = id?; // notifications get no response
    let ok = |r: Value| json!({"jsonrpc": "2.0", "id": id, "result": r});
    let err = |code: i64, msg: String| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}});
    Some(match method {
        "initialize" => ok(json!({
            "protocolVersion": m.pointer("/params/protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL_VERSION),
            "capabilities": {"tools": {"listChanged": false}, "resources": {}},
            "serverInfo": {"name": "rust-blender", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "Rust Blender 3D modeling app. Coordinates are Z-up meters (or studs if units=studs). Use list_objects first.",
        })),
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({"tools": tools.iter().map(|t| t.to_mcp()).collect::<Vec<_>>()})),
        "resources/list" => ok(json!({"resources": [{"uri": clients::RESOURCE_URI, "name": "Connected AIs", "mimeType": "application/json", "description": "AI clients connected to Rust Blender right now (cloud link and local network)"}]})),
        "resources/templates/list" => ok(json!({"resourceTemplates": []})),
        "resources/read" => {
            let uri = m.pointer("/params/uri").and_then(|v| v.as_str()).unwrap_or("");
            if uri != clients::RESOURCE_URI {
                return Some(err(-32002, format!("unknown resource {uri}")));
            }
            ok(json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": clients::to_json().to_string()}]}))
        }
        "prompts/list" => ok(json!({"prompts": []})),
        "tools/call" if m.pointer("/params/name").and_then(|v| v.as_str()) == Some("connected_ais") => {
            let v = clients::to_json();
            ok(json!({"content": [{"type": "text", "text": v.to_string()}], "structuredContent": v, "isError": false}))
        }
        "tools/call" => {
            let name = m.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let args = m.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            if !tools.iter().any(|t| t.name == name) {
                return Some(err(-32602, format!("unknown tool {name}")));
            }
            if let Ok(mut l) = log.lock() {
                l.push(format!("call {name}"));
                if l.len() > 200 {
                    l.remove(0);
                }
            }
            let (rtx, rrx) = channel();
            if tx.send(ToolRequest { name: name.clone(), args, reply: rtx }).is_err() {
                return Some(err(-32603, "app not running".into()));
            }
            match rrx.recv_timeout(Duration::from_secs(120)) {
                Ok(Ok(v)) => {
                    // images become MCP image content
                    if let Some(b64) = v.get("png_base64").and_then(|x| x.as_str()) {
                        ok(json!({"content": [{"type": "image", "data": b64, "mimeType": "image/png"}], "isError": false}))
                    } else {
                        ok(json!({"content": [{"type": "text", "text": v.to_string()}], "structuredContent": if v.is_object() { v.clone() } else { json!({"result": v}) }, "isError": false}))
                    }
                }
                Ok(Err(e)) => ok(json!({"content": [{"type": "text", "text": e}], "isError": true})),
                Err(_) => err(-32603, "timed out waiting for the app (is it in the foreground?)".into()),
            }
        }
        _ => err(-32601, format!("method not found: {method}")),
    })
}

// ---------------- client ----------------

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct RemoteServer {
    pub name: String,
    pub url: String,
    pub token: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

pub struct McpClient {
    pub url: String,
    pub token: String,
    session: Option<String>,
    agent: ureq::Agent,
    next_id: u64,
}

fn parse_body(content_type: &str, body: &str, id: u64) -> anyhow::Result<Value> {
    if content_type.contains("text/event-stream") || body.trim_start().starts_with("event:") || body.trim_start().starts_with("data:") {
        for line in body.lines().rev() {
            if let Some(d) = line.strip_prefix("data:") {
                if let Ok(v) = serde_json::from_str::<Value>(d.trim()) {
                    if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                        return Ok(v);
                    }
                }
            }
        }
        anyhow::bail!("no matching response in event stream");
    }
    Ok(serde_json::from_str(body)?)
}

impl McpClient {
    pub fn new(url: &str, token: &str) -> Self {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(120)).build();
        McpClient { url: url.into(), token: token.into(), session: None, agent, next_id: 1 }
    }

    fn post(&mut self, body: Value, expect_reply: bool) -> anyhow::Result<Value> {
        let mut r = self.agent.post(&self.url).set("Content-Type", "application/json").set("Accept", "application/json, text/event-stream").set("Mcp-Protocol-Version", PROTOCOL_VERSION);
        if !self.token.is_empty() {
            r = r.set("Authorization", &format!("Bearer {}", self.token));
        }
        if let Some(s) = &self.session {
            r = r.set("Mcp-Session-Id", s);
        }
        let id = body.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        let resp = match r.send_string(&body.to_string()) {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => anyhow::bail!("HTTP {code}: {}", r.into_string().unwrap_or_default()),
            Err(e) => anyhow::bail!("{e}"),
        };
        if let Some(s) = resp.header("mcp-session-id") {
            self.session = Some(s.to_string());
        }
        let ct = resp.content_type().to_string();
        let text = resp.into_string()?;
        if !expect_reply {
            return Ok(Value::Null);
        }
        let v = parse_body(&ct, &text, id)?;
        if let Some(e) = v.get("error") {
            anyhow::bail!("MCP error: {e}");
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }

    fn rpc(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        self.post(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}), true)
    }

    pub fn initialize(&mut self) -> anyhow::Result<Value> {
        let r = self.rpc("initialize", json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {}, "clientInfo": {"name": "rust-blender", "version": env!("CARGO_PKG_VERSION")}}))?;
        let _ = self.post(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), false);
        Ok(r)
    }

    pub fn list_tools(&mut self) -> anyhow::Result<Vec<ToolDef>> {
        if self.session.is_none() {
            self.initialize()?;
        }
        let r = self.rpc("tools/list", json!({}))?;
        Ok(r.get("tools").and_then(|t| t.as_array()).cloned().unwrap_or_default().iter().map(|t| ToolDef {
            name: t.get("name").and_then(|x| x.as_str()).unwrap_or("").into(),
            description: t.get("description").and_then(|x| x.as_str()).unwrap_or("").into(),
            schema: t.get("inputSchema").cloned().unwrap_or(json!({"type": "object"})),
        }).collect())
    }

    /// Call a tool; returns the text content joined (or the raw result if no text).
    pub fn call_tool(&mut self, name: &str, args: Value) -> anyhow::Result<(String, bool)> {
        if self.session.is_none() {
            self.initialize()?;
        }
        let r = self.rpc("tools/call", json!({"name": name, "arguments": args}))?;
        let is_err = r.get("isError").and_then(|x| x.as_bool()).unwrap_or(false);
        let text: Vec<String> = r.get("content").and_then(|c| c.as_array()).cloned().unwrap_or_default().iter().map(|c| match c.get("type").and_then(|t| t.as_str()) {
            Some("text") => c.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string(),
            Some(t) => format!("[{t} content]"),
            None => c.to_string(),
        }).collect();
        Ok((if text.is_empty() { r.to_string() } else { text.join("\n") }, is_err))
    }
}

// ---------------- AI chat (OpenAI-compatible) ----------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct AiConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        AiConfig { base_url: "https://openrouter.ai/api/v1".into(), api_key: String::new(), model: "openrouter/free".into() }
    }
}

pub const SYSTEM_PROMPT: &str = "You are the assistant inside Rust Blender, a 3D modeling and animation app for iPhone. \
Use the provided tools to inspect and change the scene. The scene is Z-up. Prefer small steps and check results with list_objects or get_object. \
Tools prefixed with mcp_<server>__ belong to remote MCP servers the user added. Keep replies short.";

pub fn chat_completion(cfg: &AiConfig, messages: &[Value], tools: &[Value]) -> anyhow::Result<Value> {
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let mut body = json!({"model": cfg.model, "messages": messages});
    if !tools.is_empty() {
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
    }
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(180)).build();
    let resp = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {}", cfg.api_key))
        .set("Content-Type", "application/json")
        .set("HTTP-Referer", "https://github.com/rust-blender")
        .set("X-Title", "Rust Blender")
        .send_string(&body.to_string());
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => anyhow::bail!("HTTP {code}: {}", r.into_string().unwrap_or_default()),
        Err(e) => anyhow::bail!("{e}"),
    };
    let v: Value = serde_json::from_str(&resp.into_string()?)?;
    v.pointer("/choices/0/message").cloned().ok_or_else(|| anyhow::anyhow!("unexpected response: {v}"))
}

/// Run a tool-calling loop. `exec(name, args)` executes a tool. Returns messages appended to `history`.
pub fn run_agent(cfg: &AiConfig, history: &mut Vec<Value>, tools: &[Value], exec: &mut dyn FnMut(&str, Value) -> Result<Value, String>, max_steps: usize, on_event: &mut dyn FnMut(String)) -> anyhow::Result<String> {
    if history.first().and_then(|m| m.get("role")).and_then(|r| r.as_str()) != Some("system") {
        history.insert(0, json!({"role": "system", "content": SYSTEM_PROMPT}));
    }
    for _ in 0..max_steps.max(1) {
        let msg = chat_completion(cfg, history, tools)?;
        history.push(msg.clone());
        let calls = msg.get("tool_calls").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        if calls.is_empty() {
            return Ok(msg.get("content").and_then(|c| c.as_str()).unwrap_or("").to_string());
        }
        for c in calls {
            let id = c.get("id").cloned().unwrap_or(json!(""));
            let name = c.pointer("/function/name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let args_s = c.pointer("/function/arguments").and_then(|x| x.as_str()).unwrap_or("{}");
            let args: Value = serde_json::from_str(args_s).unwrap_or(json!({}));
            on_event(format!("→ {name} {}", truncate(args_s, 200)));
            let out = match exec(&name, args) {
                Ok(mut v) => {
                    if let Some(o) = v.as_object_mut() {
                        if o.contains_key("png_base64") {
                            o.insert("png_base64".into(), json!("<image omitted>"));
                        }
                    }
                    truncate(&v.to_string(), 6000)
                }
                Err(e) => format!("ERROR: {e}"),
            };
            on_event(format!("← {}", truncate(&out, 200)));
            history.push(json!({"role": "tool", "tool_call_id": id, "content": out}));
        }
    }
    Ok("(stopped after max tool steps)".into())
}

pub fn truncate(s: &str, n: usize) -> String {
    if s.len() <= n {
        s.to_string()
    } else {
        let mut k = n;
        while !s.is_char_boundary(k) {
            k -= 1;
        }
        format!("{}…", &s[..k])
    }
}

/// Best-effort LAN IP (for showing the MCP URL in settings).
pub fn local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("8.8.8.8:80")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

pub fn tool_defs_from_specs(specs: Vec<rb_core::commands::ToolSpec>) -> Vec<ToolDef> {
    specs.into_iter().map(|s| ToolDef { name: s.name.into(), description: s.description.into(), schema: s.schema }).collect()
}

/// Choose a Rustudio/Roblox tool for inserting a mesh, if the remote server offers one.
/// Rustudio's `import_asset` wins; tools that only take .rbxm (`insert_model`) or that upload to
/// Roblox (`upload_asset`, which publishes to the account) are never picked.
pub fn find_mesh_insert_tool(tools: &[ToolDef]) -> Option<&ToolDef> {
    if let Some(t) = tools.iter().find(|t| t.name == "import_asset") {
        return Some(t);
    }
    let score = |t: &ToolDef| -> i32 {
        let n = t.name.to_ascii_lowercase();
        let d = t.description.to_ascii_lowercase();
        if n.contains("upload") || n.contains("publish") {
            return 0;
        }
        if (d.contains("rbxm") || n == "insert_model") && !(d.contains("fbx") || d.contains("glb") || d.contains(".obj")) {
            return 0;
        }
        let mut s = 0;
        for k in ["mesh", "model", "fbx", "glb", "obj"] {
            if n.contains(k) {
                s += 3;
            }
            if d.contains(k) {
                s += 1;
            }
        }
        for k in ["insert", "import", "upload", "create"] {
            if n.contains(k) {
                s += 2;
            }
        }
        s
    };
    tools.iter().filter(|t| score(t) >= 5).max_by_key(|t| score(t))
}
