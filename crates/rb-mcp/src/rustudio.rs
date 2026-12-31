//! Send an exported model into Rustudio (or any Roblox Studio MCP bridge) — 0.4.0.
//!
//! Rustudio's `import_asset` takes `{"name": "<file>.fbx|.glb", "data": "<base64>"}` (at most 20 MiB
//! decoded) and runs the editor's own importer, so meshes come in as MeshParts with UVs, textures,
//! bones and skinning. Older bridges without it get the best mesh-import tool they have, or the
//! mesh rebuilt with EditableMesh Luau through a code-run tool.
use crate::{McpClient, RemoteServer, ToolDef};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct SendResult {
    pub tool: String,
    pub message: String,
    pub attempts: u32,
    pub result: Option<Value>,
}

/// A failure that will likely go away on its own (Rustudio starting, network blip, relay waking).
pub fn transient(e: &str) -> bool {
    let l = e.to_ascii_lowercase();
    ["connection refused", "connection reset", "dns", "resolve", "temporarily", "http 502", "http 503", "http 504", "http 429", "timed out", "timeout", "unexpected eof", "broken pipe", "network is unreachable", "no route"].iter().any(|k| l.contains(k))
}

/// Did the request certainly not reach the server? (only then is it safe to send an import again)
fn not_delivered(e: &str) -> bool {
    let l = e.to_ascii_lowercase();
    ["connection refused", "dns", "resolve", "http 502", "http 503", "http 429", "network is unreachable", "no route"].iter().any(|k| l.contains(k))
}

/// Turn an error into what the person should do about it.
pub fn explain(e: &str, server: &str) -> String {
    let l = e.to_ascii_lowercase();
    if l.contains("http 401") || l.contains("http 403") || l.contains("wrong token") || l.contains("unauthorized") {
        format!("{server} refused the token. In Rustudio open the MCP panel, copy its URL and token again and paste them in Settings › Remote MCP servers ({server}).")
    } else if l.contains("http 404") {
        format!("{server}: that URL doesn't exist. Copy the MCP URL again from Rustudio's MCP panel (it looks like https://web.rustudio.org/__mcp/<id>).")
    } else if l.contains("http 413") || l.contains("too large") || l.contains("20 mib") {
        format!("{server}: the file is too big (Rustudio takes at most 20 MiB). Turn on fixes, use smaller textures or export fewer objects.")
    } else if transient(e) || l.contains("http 5") || l.contains("no window") || l.contains("not open") || l.contains("not running") || l.contains("no place") {
        format!("Couldn't reach {server}. Open Rustudio (web.rustudio.org or the app), open a place, make sure MCP is on, then tap Retry. ({})", crate::truncate(e, 160))
    } else if l.contains("play") && l.contains("refused") {
        format!("{server} is in Play mode; stop the playtest and tap Retry.")
    } else {
        format!("{server}: {}", crate::truncate(e, 300))
    }
}

/// Choose the import tool: Rustudio's `import_asset` first, then a generic mesh/model import.
pub fn pick_import_tool(tools: &[ToolDef]) -> Option<&ToolDef> {
    if let Some(t) = tools.iter().find(|t| t.name == "import_asset") {
        return Some(t);
    }
    crate::find_mesh_insert_tool(tools)
}

fn with_retries<T>(what: &str, attempts: u32, log: &mut dyn FnMut(String), mut f: impl FnMut() -> Result<T, String>, retry_if: fn(&str) -> bool) -> (Result<T, String>, u32) {
    let mut last = String::new();
    for k in 0..attempts {
        if k > 0 {
            let wait = 1u64 << (k - 1); // 1 s, 2 s, 4 s
            log(format!("{what}: {}; retrying in {wait} s", crate::truncate(&last, 120)));
            std::thread::sleep(Duration::from_secs(wait));
        }
        match f() {
            Ok(v) => return (Ok(v), k + 1),
            Err(e) => {
                let again = retry_if(&e);
                last = e;
                if !again {
                    return (Err(last), k + 1);
                }
            }
        }
    }
    (Err(last), attempts)
}

/// Send `bytes` (an .fbx or .glb named `file_name`) to `server`. `luau` builds EditableMesh code for
/// servers that can only run Luau (None when the mesh is too big for that path).
pub fn send_file(server: &RemoteServer, file_name: &str, bytes: &[u8], luau: Option<String>, log: &mut dyn FnMut(String)) -> Result<SendResult, String> {
    if server.url.trim().is_empty() {
        return Err("No Rustudio server set up. In Rustudio open the MCP panel and copy its URL and token into Settings › Remote MCP servers.".into());
    }
    if bytes.len() > rb_core::roblox::RUSTUDIO_MAX_BYTES {
        return Err(explain("file too large (20 MiB)", &server.name));
    }
    let mut client = McpClient::new(&server.url, &server.token);
    log(format!("connecting to {}…", server.name));
    let (tools, mut attempts) = with_retries("connect", 4, log, || client.list_tools().map_err(|e| e.to_string()), transient);
    let tools = tools.map_err(|e| explain(&e, &server.name))?;
    use base64::Engine;
    if let Some(t) = pick_import_tool(&tools) {
        let props = t.schema.get("properties").and_then(|p| p.as_object()).cloned().unwrap_or_default();
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        let args = if t.name == "import_asset" || (props.contains_key("data") && props.contains_key("name")) {
            json!({"name": file_name, "data": b64})
        } else {
            let mut a = serde_json::Map::new();
            for key in props.keys() {
                let lk = key.to_ascii_lowercase();
                let v = if lk.contains("base64") || lk == "data" || lk.contains("content") || lk == "bytes" {
                    json!(b64)
                } else if lk.contains("format") || lk == "type" || lk.contains("extension") {
                    json!(file_name.rsplit('.').next().unwrap_or("fbx"))
                } else if lk.contains("name") || lk.contains("file") {
                    json!(file_name)
                } else {
                    continue;
                };
                a.insert(key.clone(), v);
            }
            Value::Object(a)
        };
        log(format!("importing {file_name} ({:.1} MB) with {}…", bytes.len() as f64 / 1e6, t.name));
        let (r, n) = with_retries("import", 3, log, || client.call_tool(&t.name, args.clone()).map_err(|e| e.to_string()), not_delivered);
        attempts += n;
        return match r {
            Ok((txt, false)) => Ok(SendResult { tool: t.name.clone(), message: summarize(&txt), attempts, result: serde_json::from_str(&txt).ok() }),
            Ok((txt, true)) => Err(explain(&txt, &server.name)),
            Err(e) if e.to_ascii_lowercase().contains("timed out") => Err(format!("{} didn't answer in time. The import may still have worked: check Rustudio's Explorer before tapping Retry (to avoid importing twice).", server.name)),
            Err(e) => Err(explain(&e, &server.name)),
        };
    }
    let runner = tools.iter().find(|t| {
        let n = t.name.to_ascii_lowercase();
        n.contains("luau") || n.contains("run_code") || n.contains("execute") || n.contains("run_script") || n.contains("eval")
    });
    match (runner, luau) {
        (Some(t), Some(code)) => {
            let key = t.schema.get("properties").and_then(|p| p.as_object()).and_then(|o| o.keys().find(|k| ["code", "source", "script", "luau"].iter().any(|c| k.to_ascii_lowercase().contains(c))).cloned()).unwrap_or("code".into());
            log(format!("{} has no import tool; rebuilding the mesh with EditableMesh via {}…", server.name, t.name));
            let (r, n) = with_retries("run", 3, log, || client.call_tool(&t.name, json!({ key.clone(): code.clone() })).map_err(|e| e.to_string()), not_delivered);
            attempts += n;
            match r {
                Ok((txt, false)) => Ok(SendResult { tool: t.name.clone(), message: summarize(&txt), attempts, result: None }),
                Ok((txt, true)) => Err(explain(&txt, &server.name)),
                Err(e) => Err(explain(&e, &server.name)),
            }
        }
        (Some(_), None) => Err(format!("{} can only run Luau, and the mesh is too big for that (max 5,000 triangles). Update Rustudio (it has import_asset), or save the file and import it there.", server.name)),
        (None, _) => Err(format!("{} has no import or code-run tool ({} tools). Is this a Rustudio / Roblox Studio MCP URL?", server.name, tools.len())),
    }
}

fn summarize(txt: &str) -> String {
    // Rustudio answers with the inserted instances' paths
    if let Ok(v) = serde_json::from_str::<Value>(txt) {
        let paths: Vec<String> = v.get("inserted").or_else(|| v.get("instances")).and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.get("path").and_then(|p| p.as_str()).or(x.as_str()).map(|s| s.to_string())).collect()).unwrap_or_default();
        if !paths.is_empty() {
            return format!("inserted {}", crate::truncate(&paths.join(", "), 200));
        }
    }
    crate::truncate(txt, 300)
}

/// The remote server to use for Rustudio: `name` if given, else the first enabled one whose name or
/// URL mentions rustudio, else the first enabled one.
pub fn choose_server<'a>(servers: &'a [RemoteServer], name: Option<&str>) -> Option<&'a RemoteServer> {
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        return servers.iter().find(|s| s.name.eq_ignore_ascii_case(n));
    }
    servers
        .iter()
        .filter(|s| s.enabled)
        .find(|s| s.name.to_ascii_lowercase().contains("rustudio") || s.url.to_ascii_lowercase().contains("rustudio"))
        .or_else(|| servers.iter().find(|s| s.enabled))
}
