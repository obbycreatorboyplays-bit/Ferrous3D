//! Cloud relay link: the app connects OUTWARD over WebSocket to a public relay
//! (`wss://<relay>/device/<pairing>`), which exposes one public HTTPS MCP URL
//! (`https://<relay>/mcp/<pairing>/<key>`) to cloud AIs. JSON-RPC requests arrive as
//! `{"type":"rpc","rid":..,"msg":{..}}` and are answered with `{"type":"rpc_result","rid":..,"msg":..}`,
//! using the same handler as the LAN server, so tools behave identically (including screenshot images).
use crate::{handle, ToolDef, ToolRequest};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The relay deployed for Rust Blender (Render, free tier; sleeps after ~15 min without traffic).
pub const DEFAULT_RELAY: &str = "https://rust-blender-relay.onrender.com";

#[derive(Clone, Debug)]
pub struct CloudConfig {
    pub relay: String,
    pub pairing: String,
    pub device_secret: String,
    pub access_key: String,
}

impl CloudConfig {
    /// The public MCP link (Streamable HTTP) to paste into an AI.
    pub fn mcp_url(&self) -> String {
        format!("{}/mcp/{}/{}", self.relay.trim_end_matches('/'), self.pairing, self.access_key)
    }
    /// Legacy HTTP+SSE link for older clients.
    pub fn sse_url(&self) -> String {
        format!("{}/sse/{}/{}", self.relay.trim_end_matches('/'), self.pairing, self.access_key)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CloudState {
    Connecting,
    /// Connected and registered with the relay.
    Online,
    /// Waiting before the next attempt.
    Retrying { at: Instant, error: String },
}

#[derive(Clone, Debug)]
pub struct CloudStatus {
    pub state: CloudState,
    pub calls: u64,
    pub log: Vec<String>,
    /// Relay version from its welcome (0.4.0+ relays also push connected AI clients).
    pub relay_version: String,
}

/// Random URL-safe token (`n` chars of [a-z0-9]) from the OS RNG.
pub fn random_token(n: usize) -> String {
    const A: &[u8] = b"abcdefghijkmnopqrstuvwxyz23456789"; // no l/0/1 lookalikes
    let mut out = String::with_capacity(n);
    let mut buf = [0u8; 64];
    while out.len() < n {
        getrandom::getrandom(&mut buf).expect("OS random");
        for b in buf {
            // rejection sampling keeps it uniform
            if (b as usize) < 256 - 256 % A.len() && out.len() < n {
                out.push(A[b as usize % A.len()] as char);
            }
        }
    }
    out
}

pub fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub struct CloudLink {
    pub config: CloudConfig,
    pub requests: Receiver<ToolRequest>,
    pub status: Arc<Mutex<CloudStatus>>,
    stop: Arc<AtomicBool>,
    wake: Arc<AtomicBool>,
}

impl Drop for CloudLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        crate::clients::clear_cloud();
    }
}

/// 0.4.0: park a file on the relay for ~15 minutes and get a public https URL for it (for tools
/// that fetch a model from a URL). Needs a 0.4.0+ relay and this pairing connected.
pub fn upload_temp(cfg: &CloudConfig, name: &str, bytes: &[u8]) -> anyhow::Result<String> {
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' { c } else { '_' }).collect();
    let url = format!("{}/files/{}/{}?name={}", cfg.relay.trim_end_matches('/'), cfg.pairing, cfg.access_key, safe);
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(120)).build();
    let resp = match agent.post(&url).set("Content-Type", "application/octet-stream").send_bytes(bytes) {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(405, _)) => anyhow::bail!("this relay is older than 0.4.0 and can't hold files"),
        Err(ureq::Error::Status(code, r)) => anyhow::bail!("HTTP {code}: {}", r.into_string().unwrap_or_default()),
        Err(e) => anyhow::bail!("{e}"),
    };
    let v: Value = serde_json::from_str(&resp.into_string()?)?;
    v.get("url").and_then(|u| u.as_str()).map(|s| s.to_string()).ok_or_else(|| anyhow::anyhow!("relay answered without a url: {v}"))
}

impl CloudLink {
    /// Start the background link. It reconnects with exponential backoff (1 s … 30 s) until dropped.
    pub fn start(config: CloudConfig, tools: Vec<ToolDef>) -> CloudLink {
        crate::clients::install_hook();
        let (tx, rx) = channel::<ToolRequest>();
        let status = Arc::new(Mutex::new(CloudStatus { state: CloudState::Connecting, calls: 0, log: vec![], relay_version: String::new() }));
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(AtomicBool::new(false));
        let (cfg, st, sp, wk) = (config.clone(), status.clone(), stop.clone(), wake.clone());
        std::thread::Builder::new()
            .name("rb-cloud".into())
            .spawn(move || {
                let tools = Arc::new(tools);
                let mut backoff = 1u64;
                while !sp.load(Ordering::SeqCst) {
                    set_state(&st, CloudState::Connecting);
                    let mut was_online = false;
                    let err = match run_once(&cfg, &tools, &tx, &st, &sp, &mut was_online) {
                        Ok(()) => "disconnected".to_string(),
                        Err(e) => e.to_string(),
                    };
                    crate::clients::clear_cloud();
                    if sp.load(Ordering::SeqCst) {
                        break;
                    }
                    if was_online {
                        backoff = 1;
                    }
                    push_log(&st, format!("link: {err}; retry in {backoff}s"));
                    let at = Instant::now() + Duration::from_secs(backoff);
                    set_state(&st, CloudState::Retrying { at, error: err });
                    while Instant::now() < at && !sp.load(Ordering::SeqCst) && !wk.swap(false, Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    backoff = (backoff * 2).min(30);
                }
            })
            .expect("spawn cloud thread");
        CloudLink { config, requests: rx, status, stop, wake }
    }

    /// Skip the current backoff wait and reconnect now.
    pub fn reconnect_now(&self) {
        self.wake.store(true, Ordering::SeqCst);
    }

    pub fn is_online(&self) -> bool {
        self.status.lock().map(|s| s.state == CloudState::Online).unwrap_or(false)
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

fn set_state(st: &Arc<Mutex<CloudStatus>>, s: CloudState) {
    if let Ok(mut g) = st.lock() {
        g.state = s;
    }
}

fn push_log(st: &Arc<Mutex<CloudStatus>>, s: String) {
    if let Ok(mut g) = st.lock() {
        g.log.push(s);
        if g.log.len() > 100 {
            g.log.remove(0);
        }
    }
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(b),
            Stream::Tls(s) => s.read(b),
        }
    }
}
impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(b),
            Stream::Tls(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}
impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Stream::Plain(s) => s,
            Stream::Tls(s) => s.get_ref(),
        }
    }
}

#[allow(deprecated)]
fn tls_config() -> Arc<rustls::ClientConfig> {
    static CFG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let c = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(c)
    })
    .clone()
}

/// Split "https://host[:port][/base]" into (tls, host, port, base path).
fn parse_relay(url: &str) -> anyhow::Result<(bool, String, u16, String)> {
    let url = url.trim().trim_end_matches('/');
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else if let Some(r) = url.strip_prefix("wss://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("ws://") {
        (false, r)
    } else {
        (true, url)
    };
    let (hostport, base) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, String::new()),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h.to_string(), p.parse()?),
        _ => (hostport.to_string(), if tls { 443 } else { 80 }),
    };
    anyhow::ensure!(!host.is_empty(), "relay URL has no host");
    Ok((tls, host, port, base))
}

fn is_timeout(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

fn run_once(cfg: &CloudConfig, tools: &Arc<Vec<ToolDef>>, tx: &Sender<ToolRequest>, st: &Arc<Mutex<CloudStatus>>, stop: &Arc<AtomicBool>, was_online: &mut bool) -> anyhow::Result<()> {
    let (tls, host, port, base) = parse_relay(&cfg.relay)?;
    let addr = (host.as_str(), port).to_socket_addrs()?.next().ok_or_else(|| anyhow::anyhow!("cannot resolve {host}"))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(15))?;
    tcp.set_nodelay(true).ok();
    // A sleeping free-tier relay can take ~30-60 s to answer the first request.
    tcp.set_read_timeout(Some(Duration::from_secs(90)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(30)))?;
    let stream = if tls {
        let name = rustls::pki_types::ServerName::try_from(host.clone())?;
        let conn = rustls::ClientConnection::new(tls_config(), name)?;
        Stream::Tls(Box::new(rustls::StreamOwned::new(conn, tcp)))
    } else {
        Stream::Plain(tcp)
    };
    let url = format!("{}://{}:{}{}/device/{}?secret={}", if tls { "wss" } else { "ws" }, host, port, base, cfg.pairing, cfg.device_secret);
    let (mut ws, _resp) = tungstenite::client(url, stream).map_err(|e| anyhow::anyhow!("websocket handshake: {e}"))?;
    let hello = json!({
        "type": "hello",
        "app": "rust-blender",
        "version": env!("CARGO_PKG_VERSION"),
        "access_key_sha256": sha256_hex(&cfg.access_key),
        "tools": tools.iter().map(|t| t.to_mcp()).collect::<Vec<_>>(),
    });
    ws.send(tungstenite::Message::text(hello.to_string()))?;
    ws.get_ref().tcp().set_read_timeout(Some(Duration::from_millis(150)))?;
    let (out_tx, out_rx) = channel::<String>();
    let mut last_ping = Instant::now();
    let mut last_rx = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
        // replies produced by worker threads
        while let Ok(s) = out_rx.try_recv() {
            ws.write(tungstenite::Message::text(s))?;
        }
        if last_ping.elapsed() > Duration::from_secs(20) {
            ws.write(tungstenite::Message::Ping(Vec::new().into()))?;
            last_ping = Instant::now();
        }
        match ws.flush() {
            Ok(()) => {}
            Err(e) if is_timeout(&e) => {}
            Err(e) => return Err(e.into()),
        }
        if last_rx.elapsed() > Duration::from_secs(75) {
            anyhow::bail!("relay stopped answering");
        }
        let msg = match ws.read() {
            Ok(m) => m,
            Err(e) if is_timeout(&e) => continue,
            Err(tungstenite::Error::ConnectionClosed) | Err(tungstenite::Error::AlreadyClosed) => anyhow::bail!("connection closed"),
            Err(e) => return Err(e.into()),
        };
        last_rx = Instant::now();
        match msg {
            tungstenite::Message::Text(t) => {
                let v: Value = match serde_json::from_str(t.as_str()) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                match v.get("type").and_then(|x| x.as_str()) {
                    Some("welcome") => {
                        *was_online = true;
                        set_state(st, CloudState::Online);
                        if let Ok(mut g) = st.lock() {
                            g.relay_version = v.get("relay").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        }
                        push_log(st, "link: online".into());
                    }
                    Some("clients") => {
                        crate::clients::set_cloud_from_relay(v.get("clients").unwrap_or(&Value::Null));
                    }
                    Some("error") => {
                        push_log(st, format!("relay: {}", v.get("error").and_then(|e| e.as_str()).unwrap_or("error")));
                    }
                    Some("rpc") => {
                        let rid = v.get("rid").cloned().unwrap_or(Value::Null);
                        let m = v.get("msg").cloned().unwrap_or(Value::Null);
                        let method = m.get("method").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        if method == "tools/call" {
                            if let Ok(mut g) = st.lock() {
                                g.calls += 1;
                            }
                            push_log(st, format!("cloud call {}", m.pointer("/params/name").and_then(|x| x.as_str()).unwrap_or("?")));
                        }
                        // Run on a worker so the socket keeps answering pings during long tool calls.
                        let (tools, tx, out_tx) = (tools.clone(), tx.clone(), out_tx.clone());
                        std::thread::spawn(move || {
                            let log = Arc::new(Mutex::new(Vec::new()));
                            let r = handle(&m, &tools, &tx, &log);
                            let _ = out_tx.send(json!({"type": "rpc_result", "rid": rid, "msg": r}).to_string());
                        });
                    }
                    _ => {}
                }
            }
            tungstenite::Message::Close(f) => anyhow::bail!("closed by relay{}", f.map(|f| format!(" ({} {})", u16::from(f.code), f.reason)).unwrap_or_default()),
            _ => {} // ping/pong handled by tungstenite
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relay_url_parsing() {
        assert_eq!(parse_relay("https://x.onrender.com/").unwrap(), (true, "x.onrender.com".into(), 443, String::new()));
        assert_eq!(parse_relay("http://127.0.0.1:7861").unwrap(), (false, "127.0.0.1".into(), 7861, String::new()));
        assert_eq!(parse_relay("https://h.example/relay").unwrap(), (true, "h.example".into(), 443, "/relay".into()));
    }
    #[test]
    fn tokens() {
        let a = random_token(24);
        assert_eq!(a.len(), 24);
        assert_ne!(a, random_token(24));
        assert_eq!(sha256_hex("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
