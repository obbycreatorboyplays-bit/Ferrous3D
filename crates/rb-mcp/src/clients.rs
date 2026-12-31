//! Which AI clients are connected (0.4.0): the LAN server records each MCP session's `clientInfo`
//! from `initialize`; the cloud relay pushes its list over the WebSocket. Both end up here.
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// A LAN client is listed while it has been active in the last 30 minutes.
pub const LAN_IDLE_S: u64 = 1800;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct AiClient {
    pub id: String,
    /// Friendly name: ChatGPT, Claude, Gemini, Grok, Hark, Cursor, …
    pub label: String,
    pub name: String,
    pub version: String,
    /// "cloud" (through the relay) or "lan" (this device's MCP server)
    pub via: String,
    /// "http" (Streamable HTTP) or "sse" (legacy HTTP+SSE)
    pub transport: String,
    pub protocol: String,
    /// Unix seconds.
    pub first_seen: u64,
    pub last_seen: u64,
    pub calls: u64,
    pub last_tool: String,
    #[serde(skip)]
    pub user_agent: String,
}

impl AiClient {
    pub fn idle_s(&self) -> u64 {
        now().saturating_sub(self.last_seen)
    }
    /// Active = did something in the last 2 minutes.
    pub fn active(&self) -> bool {
        self.idle_s() < 120
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

const KNOWN: &[(&str, &str)] = &[
    ("openai", "ChatGPT"),
    ("chatgpt", "ChatGPT"),
    ("claude-code", "Claude Code"),
    ("claude code", "Claude Code"),
    ("claude", "Claude"),
    ("anthropic", "Claude"),
    ("gemini", "Gemini"),
    ("google", "Gemini"),
    ("grok", "Grok"),
    ("xai", "Grok"),
    ("hark", "Hark"),
    ("cursor", "Cursor"),
    ("copilot", "GitHub Copilot"),
    ("vscode", "VS Code"),
    ("visual studio code", "VS Code"),
    ("windsurf", "Windsurf"),
    ("codeium", "Windsurf"),
    ("cline", "Cline"),
    ("continue", "Continue"),
    ("zed", "Zed"),
    ("le chat", "Mistral Le Chat"),
    ("mistral", "Mistral Le Chat"),
    ("perplexity", "Perplexity"),
    ("goose", "Goose"),
    ("n8n", "n8n"),
    ("inspector", "MCP Inspector"),
    ("rust-blender", "Rust Blender"),
    ("python", "Python MCP client"),
];

/// "openai-mcp" -> "ChatGPT", "claude-ai" -> "Claude", "gemini-cli-mcp-client" -> "Gemini", …
pub fn friendly_label(name: &str, user_agent: &str) -> String {
    for hay in [name.to_ascii_lowercase(), user_agent.to_ascii_lowercase()] {
        if hay.is_empty() {
            continue;
        }
        for (k, label) in KNOWN {
            if hay.contains(k) {
                return label.to_string();
            }
        }
    }
    if name.is_empty() { "Unknown client".into() } else { name.to_string() }
}

static LAN: Mutex<Vec<AiClient>> = Mutex::new(Vec::new());
static CLOUD: Mutex<Vec<AiClient>> = Mutex::new(Vec::new());

/// LAN server: a client sent `initialize` on session `sid`.
pub fn lan_initialize(sid: &str, params: &Value, user_agent: &str) {
    let ci = params.get("clientInfo").cloned().unwrap_or(json!({}));
    let name = ci.get("name").and_then(|x| x.as_str()).unwrap_or("").chars().take(80).collect::<String>();
    let title = ci.get("title").and_then(|x| x.as_str()).unwrap_or("");
    let t = now();
    let c = AiClient {
        id: sid.chars().take(8).collect(),
        label: friendly_label(if title.is_empty() { &name } else { title }, user_agent),
        name,
        version: ci.get("version").and_then(|x| x.as_str()).unwrap_or("").chars().take(40).collect(),
        via: "lan".into(),
        transport: "http".into(),
        protocol: params.get("protocolVersion").and_then(|x| x.as_str()).unwrap_or("").into(),
        first_seen: t,
        last_seen: t,
        calls: 0,
        last_tool: String::new(),
        user_agent: user_agent.chars().take(160).collect(),
    };
    if let Ok(mut l) = LAN.lock() {
        l.retain(|x| x.id != c.id);
        l.push(c);
        if l.len() > 64 {
            l.remove(0);
        }
    }
}

/// LAN server: activity on session `sid` (a tool call when `tool` is set). Unknown sessions (clients
/// that skipped `initialize`, or connected before a restart) are added from their user agent.
pub fn lan_touch(sid: &str, tool: Option<&str>, user_agent: &str) {
    let id: String = sid.chars().take(8).collect();
    if let Ok(mut l) = LAN.lock() {
        let t = now();
        if !l.iter().any(|x| x.id == id) {
            l.push(AiClient { id: id.clone(), label: friendly_label("", user_agent), name: String::new(), version: String::new(), via: "lan".into(), transport: "http".into(), protocol: String::new(), first_seen: t, last_seen: t, calls: 0, last_tool: String::new(), user_agent: user_agent.chars().take(160).collect() });
        }
        if let Some(c) = l.iter_mut().find(|x| x.id == id) {
            c.last_seen = t;
            if let Some(tl) = tool {
                c.calls += 1;
                c.last_tool = tl.chars().take(64).collect();
            }
        }
    }
}

pub fn lan_remove(sid: &str) {
    let id: String = sid.chars().take(8).collect();
    if let Ok(mut l) = LAN.lock() {
        l.retain(|x| x.id != id);
    }
}

/// Cloud link: the relay's `{"type":"clients","clients":[...]}` message.
pub fn set_cloud_from_relay(list: &Value) {
    let t = now();
    let out: Vec<AiClient> = list
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| {
                    let s = |k: &str| c.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let u = |k: &str| c.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                    let name = s("name");
                    let ua = s("user_agent");
                    let label = {
                        let l = s("label");
                        if l.is_empty() { friendly_label(&name, &ua) } else { l }
                    };
                    AiClient { id: s("id"), label, name, version: s("version"), via: "cloud".into(), transport: if s("transport").is_empty() { "http".into() } else { s("transport") }, protocol: s("protocol"), first_seen: t.saturating_sub(u("connected_s")), last_seen: t.saturating_sub(u("idle_s")), calls: u("calls"), last_tool: s("last_tool"), user_agent: ua }
                })
                .collect()
        })
        .unwrap_or_default();
    if let Ok(mut c) = CLOUD.lock() {
        *c = out;
    }
}

/// The cloud link went down: nobody can reach the app through it now.
pub fn clear_cloud() {
    if let Ok(mut c) = CLOUD.lock() {
        c.clear();
    }
}

/// Everyone connected now, most recently active first.
pub fn list() -> Vec<AiClient> {
    let t = now();
    let mut out: Vec<AiClient> = vec![];
    if let Ok(mut l) = LAN.lock() {
        l.retain(|c| t.saturating_sub(c.last_seen) < LAN_IDLE_S);
        out.extend(l.iter().cloned());
    }
    if let Ok(c) = CLOUD.lock() {
        out.extend(c.iter().cloned());
    }
    out.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
    out
}

/// JSON for the `connected_ais` tool and the `rustblender://connected-ais` resource.
pub fn to_json() -> Value {
    let t = now();
    let l = list();
    json!({
        "count": l.len(),
        "active": l.iter().filter(|c| c.active()).count(),
        "clients": l.iter().map(|c| json!({
            "label": c.label, "name": c.name, "version": c.version, "via": c.via, "transport": c.transport,
            "protocol": c.protocol, "connected_s": t.saturating_sub(c.first_seen), "idle_s": t.saturating_sub(c.last_seen),
            "active": c.active(), "calls": c.calls, "last_tool": c.last_tool,
        })).collect::<Vec<_>>(),
    })
}

pub const RESOURCE_URI: &str = "rustblender://connected-ais";

/// Hook rb-core's `connected_ais` command (Python `rb.call`, AI chat) up to this registry.
pub fn install_hook() {
    let _ = rb_core::commands::CLIENTS_HOOK.set(to_json);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels() {
        assert_eq!(friendly_label("openai-mcp", ""), "ChatGPT");
        assert_eq!(friendly_label("claude-ai", ""), "Claude");
        assert_eq!(friendly_label("gemini-cli-mcp-client", ""), "Gemini");
        assert_eq!(friendly_label("", "Grok/1.0"), "Grok");
        assert_eq!(friendly_label("hark-agent", ""), "Hark");
        assert_eq!(friendly_label("my-bot", ""), "my-bot");
    }
}
