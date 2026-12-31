"""Rust Blender cloud relay.

Gives the phone app ONE public HTTPS MCP URL that any cloud AI can use.

  AI client  --HTTPS-->  relay  <--WSS (outbound from phone)--  Rust Blender app

Endpoints
  POST /mcp/{pairing}/{key}         Streamable HTTP MCP (spec 2025-06-18), key in the URL path
  POST /mcp/{pairing}               same, key as "Authorization: Bearer <key>" or ?key=
  GET  /sse/{pairing}/{key}         legacy HTTP+SSE transport (2024-11-05); POSTs go to /messages/...
  WS   /device/{pairing}?secret=..  the app connects here (outbound), relay forwards JSON-RPC
  POST /files/{pairing}/{key}?name=x.fbx   (0.4.0) the app parks a file for 15 min -> {"url": ...}
  GET  /files/{token}/{name}        download a parked file (public, unguessable token)
  GET  /clients/{pairing}/{key}     (0.4.0) the AI clients using this link
  GET  /                            status page;  GET /healthz

Connected AIs (0.4.0): the relay remembers each MCP session's clientInfo (from `initialize`),
transport, first/last activity and tool calls, and pushes the list to the app over the WebSocket
as {"type":"clients","clients":[...]} (older apps ignore it).

Security model: the pairing id + access key are random secrets generated on the phone.
The app sends only sha256(access key) in its hello, and the first device to claim a pairing
id fixes sha256(device secret) for it. State lives in memory; when the relay restarts the app
simply reconnects and claims its pairing again. No OAuth (clients connect with "No auth").
"""
import asyncio
import hashlib
import hmac
import json
import os
import re
import secrets
import time
from typing import Any, Optional

from fastapi import FastAPI, Request, WebSocket, WebSocketDisconnect
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import HTMLResponse, JSONResponse, Response, StreamingResponse

VERSION = "0.4.0"
LATEST = "2025-06-18"
SUPPORTED = {"2025-06-18", "2025-03-26", "2024-11-05"}
CALL_TIMEOUT = float(os.environ.get("RELAY_CALL_TIMEOUT", "150"))
MAX_PAIRINGS = int(os.environ.get("RELAY_MAX_PAIRINGS", "5000"))
ID_RE = re.compile(r"^[A-Za-z0-9_-]{8,64}$")
SESSION_IDLE = float(os.environ.get("RELAY_SESSION_IDLE", "1800"))  # forget a client after 30 min idle
MAX_SESSIONS = 64  # per pairing
FILE_TTL = float(os.environ.get("RELAY_FILE_TTL", "900"))
FILE_MAX = 20 * 1024 * 1024
FILES_MAX_TOTAL = int(os.environ.get("RELAY_FILES_MAX_TOTAL", str(200 * 1024 * 1024)))
CLIENTS_URI = "rustblender://connected-ais"
OFFLINE = ("Rust Blender is not open. Open the Rust Blender app on your phone, keep it in the "
           "foreground and turn on Settings > MCP > Connect to cloud, then try again.")
INSTRUCTIONS = ("Rust Blender 3D modeling app on the user's phone, reached through a cloud relay. "
                "Coordinates are Z-up meters (or studs if units=studs). Use list_objects first. "
                "If a call says the app is not open, ask the user to open Rust Blender.")


def sha(s: str) -> str:
    return hashlib.sha256(s.encode()).hexdigest()


class Pairing:
    def __init__(self, pid: str, device_hash: str):
        self.pid = pid
        self.device_hash = device_hash
        self.access_hash: Optional[str] = None
        self.ws: Optional[WebSocket] = None
        self.pending: dict[str, asyncio.Future] = {}
        self.tools: Optional[list] = None
        self.app_version = ""
        self.last_seen = time.time()
        self.send_lock = asyncio.Lock()
        self.sessions: dict[str, "Session"] = {}
        self.last_push = 0.0
        self.push_dirty = False

    @property
    def online(self) -> bool:
        return self.ws is not None


KNOWN = [  # (substring of clientInfo.name or user agent, friendly label)
    ("openai", "ChatGPT"), ("chatgpt", "ChatGPT"), ("claude-code", "Claude Code"), ("claude code", "Claude Code"),
    ("claude", "Claude"), ("anthropic", "Claude"), ("gemini", "Gemini"), ("google", "Gemini"), ("grok", "Grok"),
    ("xai", "Grok"), ("hark", "Hark"), ("cursor", "Cursor"), ("copilot", "GitHub Copilot"), ("vscode", "VS Code"),
    ("visual studio code", "VS Code"), ("windsurf", "Windsurf"), ("codeium", "Windsurf"), ("cline", "Cline"),
    ("continue", "Continue"), ("zed", "Zed"), ("le chat", "Mistral Le Chat"), ("mistral", "Mistral Le Chat"),
    ("perplexity", "Perplexity"), ("goose", "Goose"), ("n8n", "n8n"), ("mcp-inspector", "MCP Inspector"),
    ("inspector", "MCP Inspector"), ("rust-blender", "Rust Blender"), ("python", "Python MCP client"),
]


def friendly(name: str, ua: str = "") -> str:
    for hay in (name.lower(), ua.lower()):
        if not hay:
            continue
        for k, label in KNOWN:
            if k in hay:
                return label
    return name or "Unknown client"


class Session:
    def __init__(self, sid: str, transport: str, ua: str):
        now = time.time()
        self.sid = sid
        self.transport = transport
        self.ua = ua[:160]
        self.name = ""
        self.version = ""
        self.title = ""
        self.protocol = ""
        self.first = now
        self.last = now
        self.calls = 0
        self.last_tool = ""
        self.open_stream = transport == "sse"

    def info(self, now: float) -> dict:
        label = friendly(self.title or self.name, self.ua)
        return {"id": self.sid[:8], "label": label, "name": self.name or None, "version": self.version or None,
                "title": self.title or None, "transport": self.transport, "protocol": self.protocol or None,
                "connected_s": int(now - self.first), "idle_s": int(now - self.last), "calls": self.calls,
                "last_tool": self.last_tool or None, "user_agent": self.ua or None}


pairings: dict[str, Pairing] = {}
parked: dict[str, tuple[float, str, bytes, str]] = {}  # token -> (expires, name, data, pairing)
sse_sessions: dict[str, asyncio.Queue] = {}
started = time.time()

app = FastAPI(title="Rust Blender relay", version=VERSION, docs_url=None, redoc_url=None, openapi_url=None)
app.add_middleware(CORSMiddleware, allow_origins=["*"], allow_methods=["*"], allow_headers=["*"],
                   expose_headers=["Mcp-Session-Id"])


def prune():
    if len(pairings) < MAX_PAIRINGS:
        return
    stale = sorted((p for p in pairings.values() if not p.online), key=lambda p: p.last_seen)
    for p in stale[: max(1, len(stale) // 4)]:
        pairings.pop(p.pid, None)


# ---------------------------------------------------------------- device side

@app.websocket("/device/{pid}")
async def device(ws: WebSocket, pid: str):
    secret = ws.query_params.get("secret") or ws.headers.get("authorization", "").removeprefix("Bearer ").strip()
    if not ID_RE.match(pid) or len(secret) < 16:
        await ws.close(code=4400)
        return
    h = sha(secret)
    p = pairings.get(pid)
    if p and not hmac.compare_digest(p.device_hash, h):
        await ws.accept()
        await ws.send_text(json.dumps({"type": "error", "error": "pairing id is owned by another device"}))
        await ws.close(code=4003)
        return
    await ws.accept()
    try:
        hello = json.loads(await asyncio.wait_for(ws.receive_text(), 20))
    except Exception:
        await ws.close(code=4400)
        return
    ak = str(hello.get("access_key_sha256", ""))
    if hello.get("type") != "hello" or not re.match(r"^[0-9a-f]{64}$", ak):
        await ws.close(code=4400)
        return
    if p is None:
        prune()
        p = pairings[pid] = Pairing(pid, h)
    old = p.ws
    p.ws = ws
    p.access_hash = ak
    p.app_version = str(hello.get("version", ""))[:32]
    if isinstance(hello.get("tools"), list):
        p.tools = hello["tools"]
    p.last_seen = time.time()
    if old is not None:
        try:
            await old.close(code=4001)
        except Exception:
            pass
    await ws.send_text(json.dumps({"type": "welcome", "relay": VERSION, "pairing": pid, "features": ["clients", "files"]}))
    await push_clients(p, force=True)
    try:
        while True:
            m = json.loads(await ws.receive_text())
            p.last_seen = time.time()
            t = m.get("type")
            if t == "rpc_result":
                fut = p.pending.pop(str(m.get("rid")), None)
                if fut and not fut.done():
                    fut.set_result(m.get("msg"))
            elif t == "tools":
                if isinstance(m.get("tools"), list):
                    p.tools = m["tools"]
            elif t == "ping":
                async with p.send_lock:
                    await ws.send_text('{"type":"pong"}')
    except (WebSocketDisconnect, RuntimeError, json.JSONDecodeError):
        pass
    finally:
        if p.ws is ws:
            p.ws = None
            for fut in p.pending.values():
                if not fut.done():
                    fut.set_result(None)
            p.pending.clear()


async def forward(p: Pairing, msg: dict) -> Optional[dict]:
    """Send one JSON-RPC message to the app and await its response (None = offline/lost)."""
    ws = p.ws
    if ws is None:
        return None
    rid = secrets.token_hex(8)
    fut = asyncio.get_running_loop().create_future()
    p.pending[rid] = fut
    try:
        async with p.send_lock:
            await ws.send_text(json.dumps({"type": "rpc", "rid": rid, "msg": msg}))
        return await asyncio.wait_for(fut, CALL_TIMEOUT)
    except asyncio.TimeoutError:
        return {"jsonrpc": "2.0", "id": msg.get("id"),
                "error": {"code": -32002, "message": "Timed out waiting for Rust Blender (is it still in the foreground?)"}}
    except Exception:
        return None
    finally:
        p.pending.pop(rid, None)


# ---------------------------------------------------------------- connected clients

def clients_list(p: Optional[Pairing]) -> list:
    if p is None:
        return []
    now = time.time()
    return [x.info(now) for x in sorted(p.sessions.values(), key=lambda x: -x.last)]


async def push_clients(p: Pairing, force: bool = False):
    """Tell the app who is connected (immediately on joins/leaves, at most every 5 s for activity)."""
    now = time.time()
    if not force and now - p.last_push < 5:
        p.push_dirty = True
        return
    ws = p.ws
    p.push_dirty = False
    p.last_push = now
    if ws is None:
        return
    try:
        async with p.send_lock:
            await ws.send_text(json.dumps({"type": "clients", "clients": clients_list(p), "relay": VERSION}))
    except Exception:
        pass


def session_for(p: Optional[Pairing], req: Request, transport: str, sid: Optional[str], create: bool) -> Optional[Session]:
    if p is None:
        return None
    if sid and sid in p.sessions:
        return p.sessions[sid]
    ua = req.headers.get("user-agent", "")
    if not create:
        # clients that send no session id: one pseudo-session per user agent
        key = "ua-" + hashlib.sha256(ua.encode()).hexdigest()[:16]
        if key in p.sessions:
            return p.sessions[key]
        sid = key
    if len(p.sessions) >= MAX_SESSIONS:
        oldest = min(p.sessions.values(), key=lambda x: x.last)
        p.sessions.pop(oldest.sid, None)
    sess = Session(sid or secrets.token_hex(12), transport, ua)
    p.sessions[sess.sid] = sess
    return sess


def note_message(sess: Optional[Session], m: Any) -> bool:
    """Update a session from one JSON-RPC message; True when it changed who is connected."""
    if sess is None or not isinstance(m, dict):
        return False
    sess.last = time.time()
    method = m.get("method")
    if method == "initialize":
        params = m.get("params") or {}
        ci = params.get("clientInfo") or {}
        sess.name = str(ci.get("name", ""))[:80]
        sess.version = str(ci.get("version", ""))[:40]
        sess.title = str(ci.get("title", ""))[:80]
        sess.protocol = str(params.get("protocolVersion", ""))[:20]
        return True
    if method == "tools/call":
        sess.calls += 1
        sess.last_tool = str((m.get("params") or {}).get("name", ""))[:64]
    return False


async def janitor():
    while True:
        await asyncio.sleep(10)
        now = time.time()
        for tok in [t for t, v in parked.items() if v[0] < now]:
            parked.pop(tok, None)
        for p in list(pairings.values()):
            gone = [k for k, x in p.sessions.items() if not x.open_stream and now - x.last > SESSION_IDLE]
            for k in gone:
                p.sessions.pop(k, None)
            if gone or p.push_dirty:
                await push_clients(p, force=True)


@app.on_event("startup")
async def _start_janitor():
    asyncio.create_task(janitor())


# ---------------------------------------------------------------- MCP logic

def auth(pid: str, key: str) -> tuple[Optional[Pairing], Optional[Response]]:
    if not ID_RE.match(pid) or not key:
        return None, JSONResponse({"error": "invalid pairing link"}, status_code=404)
    p = pairings.get(pid)
    if p is None or p.access_hash is None:
        return None, None  # unknown since relay start: app has not connected yet
    if not hmac.compare_digest(p.access_hash, sha(key)):
        return None, JSONResponse({"error": "unauthorized"}, status_code=401)
    return p, None


def rpc_err(id_: Any, code: int, msg: str) -> dict:
    return {"jsonrpc": "2.0", "id": id_, "error": {"code": code, "message": msg}}


async def handle(p: Optional[Pairing], m: Any) -> Optional[dict]:
    if not isinstance(m, dict):
        return rpc_err(None, -32600, "invalid request")
    if "id" not in m or m.get("id") is None:
        return None  # notification (notifications/initialized, cancelled, ...)
    if "method" not in m:
        return None  # a response from the client; nothing to do
    id_, method = m["id"], m.get("method")
    if method == "initialize":
        want = (m.get("params") or {}).get("protocolVersion")
        return {"jsonrpc": "2.0", "id": id_, "result": {
            "protocolVersion": want if want in SUPPORTED else LATEST,
            "capabilities": {"tools": {"listChanged": False}, "resources": {}},
            "serverInfo": {"name": "rust-blender", "title": "Rust Blender", "version": (p.app_version if p and p.app_version else VERSION)},
            "instructions": INSTRUCTIONS}}
    if method == "ping":
        return {"jsonrpc": "2.0", "id": id_, "result": {}}
    online = p is not None and p.online
    if online:
        r = await forward(p, m)
        if r is not None:
            if method == "tools/list" and isinstance(r.get("result"), dict):
                p.tools = r["result"].get("tools", p.tools)
            # 0.2/0.3 apps don't know resources: answer those here
            if not (method.startswith("resources/") and isinstance(r.get("error"), dict) and r["error"].get("code") == -32601):
                return r
    if method == "resources/list":
        return {"jsonrpc": "2.0", "id": id_, "result": {"resources": [{"uri": CLIENTS_URI, "name": "Connected AIs", "mimeType": "application/json",
                "description": "AI clients using this Rust Blender link right now"}]}}
    if method == "resources/read":
        uri = (m.get("params") or {}).get("uri")
        if uri == CLIENTS_URI:
            return {"jsonrpc": "2.0", "id": id_, "result": {"contents": [{"uri": CLIENTS_URI, "mimeType": "application/json",
                    "text": json.dumps({"clients": [dict(c, via="cloud") for c in clients_list(p)], "app_online": online})}]}}
        return rpc_err(id_, -32002, f"unknown resource {uri}")
    if method == "tools/list":
        if p is not None and p.tools:
            return {"jsonrpc": "2.0", "id": id_, "result": {"tools": p.tools}}
        return rpc_err(id_, -32001, OFFLINE)
    if method == "tools/call":
        return {"jsonrpc": "2.0", "id": id_, "result": {"content": [{"type": "text", "text": OFFLINE}], "isError": True}}
    if method == "resources/templates/list":
        return {"jsonrpc": "2.0", "id": id_, "result": {"resourceTemplates": []}}
    if method == "prompts/list":
        return {"jsonrpc": "2.0", "id": id_, "result": {"prompts": []}}
    return rpc_err(id_, -32001, OFFLINE)


async def handle_body(p: Optional[Pairing], body: Any) -> Optional[Any]:
    if isinstance(body, list):
        outs = [o for o in await asyncio.gather(*(handle(p, x) for x in body)) if o is not None]
        return outs or None
    return await handle(p, body)


def bearer(req: Request) -> str:
    a = req.headers.get("authorization", "")
    return a[7:].strip() if a.lower().startswith("bearer ") else (req.query_params.get("key") or "")


async def mcp_post(req: Request, pid: str, key: str) -> Response:
    p, bad = auth(pid, key)
    if bad:
        return bad
    try:
        body = json.loads(await req.body())
    except Exception as e:
        return JSONResponse(rpc_err(None, -32700, f"parse error: {e}"), status_code=400)
    msgs = body if isinstance(body, list) else [body]
    is_init = any(isinstance(x, dict) and x.get("method") == "initialize" for x in msgs)
    hsid = req.headers.get("mcp-session-id")
    sess = session_for(p, req, "http", None if is_init else hsid, create=is_init or bool(hsid))
    changed = (sess is not None and sess.calls == 0 and sess.first == sess.last)
    for x in msgs:
        changed |= note_message(sess, x)
    sid = sess.sid if sess else (hsid or secrets.token_hex(12))
    if p is not None:
        await push_clients(p, force=changed)
    out = await handle_body(p, body)
    hdr = {"Mcp-Session-Id": sid}
    if out is None:
        return Response(status_code=202, headers=hdr)
    return JSONResponse(out, headers=hdr)


@app.post("/mcp/{pid}/{key}")
async def mcp_path(req: Request, pid: str, key: str):
    return await mcp_post(req, pid, key)


@app.post("/mcp/{pid}")
async def mcp_bearer(req: Request, pid: str):
    return await mcp_post(req, pid, bearer(req))


@app.get("/mcp/{pid}/{key}")
@app.get("/mcp/{pid}")
async def mcp_get(req: Request, pid: str, key: str = ""):
    # Streamable HTTP lets a server refuse the optional GET stream; clients then use POST only.
    return JSONResponse({"error": "Method Not Allowed: POST JSON-RPC to this URL (Streamable HTTP). Legacy SSE clients use /sse/<pairing>/<key>."},
                        status_code=405, headers={"Allow": "POST, DELETE"})


@app.delete("/mcp/{pid}/{key}")
@app.delete("/mcp/{pid}")
async def mcp_delete(req: Request, pid: str, key: str = ""):
    p, bad = auth(pid, key or bearer(req))
    if p is not None and not bad:
        sid = req.headers.get("mcp-session-id")
        if sid and p.sessions.pop(sid, None) is not None:
            await push_clients(p, force=True)
    return Response(status_code=200)


# ---------------------------------------------------------------- legacy SSE transport

async def sse_stream(req: Request, pid: str, key: str):
    p, bad = auth(pid, key)
    if bad:
        return bad
    sid = secrets.token_hex(12)
    q: asyncio.Queue = asyncio.Queue()
    sse_sessions[sid] = q
    endpoint = f"/messages/{pid}/{key}?session_id={sid}"
    sess = None
    if p is not None:
        sess = Session(sid, "sse", req.headers.get("user-agent", ""))
        p.sessions[sid] = sess
        await push_clients(p, force=True)

    async def gen():
        try:
            yield f"event: endpoint\ndata: {endpoint}\n\n"
            while True:
                if await req.is_disconnected():
                    break
                try:
                    msg = await asyncio.wait_for(q.get(), 15)
                    yield f"event: message\ndata: {json.dumps(msg)}\n\n"
                except asyncio.TimeoutError:
                    yield ": keepalive\n\n"
        finally:
            sse_sessions.pop(sid, None)
            pp = pairings.get(pid)
            if pp is not None and pp.sessions.pop(sid, None) is not None:
                await push_clients(pp, force=True)

    return StreamingResponse(gen(), media_type="text/event-stream",
                             headers={"Cache-Control": "no-cache", "X-Accel-Buffering": "no"})


@app.get("/sse/{pid}/{key}")
async def sse_path(req: Request, pid: str, key: str):
    return await sse_stream(req, pid, key)


@app.get("/sse/{pid}")
async def sse_bearer(req: Request, pid: str):
    return await sse_stream(req, pid, bearer(req))


@app.post("/messages/{pid}/{key}")
async def sse_post(req: Request, pid: str, key: str):
    p, bad = auth(pid, key)
    if bad:
        return bad
    q = sse_sessions.get(req.query_params.get("session_id", ""))
    if q is None:
        return JSONResponse({"error": "unknown or expired session_id"}, status_code=404)
    try:
        body = json.loads(await req.body())
    except Exception as e:
        return JSONResponse(rpc_err(None, -32700, f"parse error: {e}"), status_code=400)

    sid = req.query_params.get("session_id", "")
    pp = pairings.get(pid) or p
    if pp is not None and sid in pp.sessions:
        sess = pp.sessions[sid]
        changed = False
        for x in (body if isinstance(body, list) else [body]):
            changed |= note_message(sess, x)
        await push_clients(pp, force=changed)

    async def run():
        out = await handle_body(pairings.get(pid) or p, body)
        if out is not None:
            await q.put(out)

    asyncio.create_task(run())
    return Response(status_code=202, content="Accepted")


# ---------------------------------------------------------------- misc

@app.get("/healthz")
async def healthz():
    return {"ok": True, "version": VERSION, "uptime_s": int(time.time() - started),
            "pairings": len(pairings), "online": sum(1 for p in pairings.values() if p.online),
            "clients": sum(len(p.sessions) for p in pairings.values()), "parked_files": len(parked)}


@app.get("/status/{pid}/{key}")
async def status(pid: str, key: str):
    p, bad = auth(pid, key)
    if bad:
        return bad
    return {"online": bool(p and p.online), "app_version": p.app_version if p else None,
            "tools": len(p.tools) if p and p.tools else 0, "clients": len(p.sessions) if p else 0}


@app.get("/clients/{pid}/{key}")
async def clients(pid: str, key: str):
    p, bad = auth(pid, key)
    if bad:
        return bad
    return {"online": bool(p and p.online), "clients": clients_list(p), "relay": VERSION}


SAFE_NAME = re.compile(r"[^A-Za-z0-9._-]")


@app.post("/files/{pid}/{key}")
async def park_file(req: Request, pid: str, key: str):
    """The app parks an exported file here for 15 minutes and gets a public https URL back
    (for tools that fetch a model from a URL, e.g. Rustudio's upload_asset)."""
    p, bad = auth(pid, key)
    if bad:
        return bad
    if p is None:
        return JSONResponse({"error": "connect the app to this relay first"}, status_code=409)
    data = await req.body()
    if not data:
        return JSONResponse({"error": "empty body"}, status_code=400)
    if len(data) > FILE_MAX:
        return JSONResponse({"error": f"file is {len(data)} bytes; the limit is {FILE_MAX}"}, status_code=413)
    now = time.time()
    for tok in [t for t, v in parked.items() if v[0] < now]:
        parked.pop(tok, None)
    while parked and sum(len(v[2]) for v in parked.values()) + len(data) > FILES_MAX_TOTAL:
        parked.pop(min(parked, key=lambda t: parked[t][0]), None)
    name = SAFE_NAME.sub("_", req.query_params.get("name", "model.fbx"))[:80] or "model.fbx"
    tok = secrets.token_urlsafe(18)
    ctype = req.headers.get("content-type") or "application/octet-stream"
    parked[tok] = (now + FILE_TTL, name, data, pid)
    proto = req.headers.get("x-forwarded-proto", req.url.scheme)
    host = req.headers.get("x-forwarded-host", req.headers.get("host", req.url.netloc))
    return {"url": f"{proto}://{host}/files/{tok}/{name}", "name": name, "bytes": len(data), "expires_in": int(FILE_TTL), "content_type": ctype}


@app.get("/files/{tok}/{name}")
async def get_file(tok: str, name: str):
    v = parked.get(tok)
    if v is None or v[0] < time.time() or v[1] != name:
        return JSONResponse({"error": "not found or expired"}, status_code=404)
    ext = name.rsplit(".", 1)[-1].lower()
    mt = {"glb": "model/gltf-binary", "gltf": "model/gltf+json", "fbx": "application/octet-stream", "obj": "text/plain",
          "png": "image/png", "jpg": "image/jpeg", "zip": "application/zip"}.get(ext, "application/octet-stream")
    return Response(content=v[2], media_type=mt, headers={"Content-Disposition": f'attachment; filename="{name}"', "Cache-Control": "no-store"})


@app.get("/", response_class=HTMLResponse)
async def index():
    return f"""<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width">
<title>Rust Blender relay</title><body style="font-family:system-ui;max-width:640px;margin:40px auto;padding:0 16px">
<h1>Rust Blender MCP relay</h1><p>Version {VERSION}. This relay connects AI assistants to the Rust Blender
app on your phone. In the app, open <b>Settings &rsaquo; MCP &rsaquo; Connect to cloud</b> and copy your personal MCP link
(<code>https://&lt;this host&gt;/mcp/&lt;pairing&gt;/&lt;key&gt;</code>) into ChatGPT, Claude, Gemini CLI or any MCP client.</p>
<p>Devices online: {sum(1 for p in pairings.values() if p.online)}</p></body>"""
