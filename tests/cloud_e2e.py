#!/usr/bin/env python3
"""End-to-end test of the cloud relay with the official Python MCP client (pip install mcp).

usage: python3 tests/cloud_e2e.py <public MCP link>   e.g. https://rust-blender-relay.onrender.com/mcp/<pairing>/<key>
Run `rb-cli cloud-serve <relay> <pairing> <key> <secret>` first (or have the phone app connected).
Exercises Streamable HTTP and the legacy SSE transport: initialize, tools/list, create_primitive,
list_objects, screenshot (image content), connected_ais + the connected-AIs resource (0.4.0), the
relay's /clients endpoint and a wrong-key request.
"""
import asyncio
import base64
import sys
import urllib.error
import urllib.request
import json

from mcp import ClientSession
from mcp.client.sse import sse_client
try:  # mcp >= 2
    from mcp.client.streamable_http import streamable_http_client as _http

    def http_client(url):
        return _http(url)
except ImportError:  # mcp 1.x
    from mcp.client.streamable_http import streamablehttp_client as _http

    def http_client(url):
        return _http(url, timeout=120, sse_read_timeout=300)


def g(obj, camel, snake):
    """mcp 1.x uses camelCase attributes, mcp 2.x snake_case."""
    return getattr(obj, snake, None) if hasattr(obj, snake) else getattr(obj, camel)


async def exercise(session: ClientSession, tag: str, name: str) -> list[str]:
    out = []
    init = await session.initialize()
    out.append(f"{tag} initialize: server={g(init, 'serverInfo', 'server_info').name} {g(init, 'serverInfo', 'server_info').version} protocol={g(init, 'protocolVersion', 'protocol_version')}")
    tools = await session.list_tools()
    out.append(f"{tag} tools/list: {len(tools.tools)} tools")
    r = await session.call_tool("create_primitive", {"type": "cube", "name": name, "size": 1.5})
    out.append(f"{tag} create_primitive: isError={g(r, 'isError', 'is_error')} {r.content[0].text[:90]}")
    r = await session.call_tool("list_objects", {})
    out.append(f"{tag} list_objects has {name}: {name in r.content[0].text}")
    r = await session.call_tool("screenshot", {"width": 320, "height": 240})
    img = [c for c in r.content if c.type == "image"]
    ok = bool(img) and base64.b64decode(img[0].data)[:8] == b"\x89PNG\r\n\x1a\n"
    out.append(f"{tag} screenshot: image content={bool(img)} png={ok} bytes={len(base64.b64decode(img[0].data)) if img else 0}")
    if img:
        open(f"cloud_screenshot_{tag}.png", "wb").write(base64.b64decode(img[0].data))
    # 0.4.0: this client shows up in the connected-AIs list (relay -> app push)
    await asyncio.sleep(6)
    await session.call_tool("scene_info", {})
    await asyncio.sleep(1)
    r = await session.call_tool("connected_ais", {})
    data = json.loads(r.content[0].text)
    mine = [c for c in data.get("clients", []) if c.get("via") == "cloud" and c.get("transport") == tag]
    out.append(f"{tag} connected_ais has this {tag} client: {bool(mine)} ({[(c.get('label'), c.get('version'), c.get('calls')) for c in mine]})")
    res = await session.list_resources()
    out.append(f"{tag} resources has connected-ais: {any(str(x.uri) == 'rustblender://connected-ais' for x in res.resources)}")
    return out


async def main(url: str) -> int:
    lines = []
    async with http_client(url) as streams:
        rd, wr = streams[0], streams[1]
        async with ClientSession(rd, wr) as s:
            lines += await exercise(s, "http", "HttpCube")
    sse = url.replace("/mcp/", "/sse/")
    async with sse_client(sse, timeout=120, sse_read_timeout=300) as streams:
        rd, wr = streams[0], streams[1]
        async with ClientSession(rd, wr) as s:
            lines += await exercise(s, "sse", "SseCube")
    # relay's own list
    base, rest = url.split("/mcp/")
    with urllib.request.urlopen(f"{base}/clients/{rest}", timeout=60) as resp:
        cl = json.loads(resp.read())
    lines.append(f"/clients endpoint: {len(cl.get('clients', []))} client(s), relay {cl.get('relay')}")
    # wrong key must be refused
    req = urllib.request.Request(url + "x", data=json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).encode(),
                                 headers={"Content-Type": "application/json"})
    try:
        urllib.request.urlopen(req, timeout=60)
        lines.append("wrong key: NOT refused")
    except urllib.error.HTTPError as e:
        lines.append(f"wrong key: HTTP {e.code}")
    for l in lines:
        print(l)
    ok = all(("True" in l or "png=True" in l) for l in lines if "has " in l or "screenshot" in l) and "wrong key: HTTP 401" in lines
    print("[PASS]" if ok else "[FAIL]", "cloud relay end to end via", url.split("/mcp/")[0])
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(asyncio.run(main(sys.argv[1])))
