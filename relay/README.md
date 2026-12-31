---
title: Rust Blender Relay
emoji: 🧊
colorFrom: indigo
colorTo: blue
sdk: docker
app_port: 7860
pinned: false
short_description: Public MCP relay for the Rust Blender iPhone app
---

# Rust Blender MCP relay

Gives the Rust Blender iPhone app one public HTTPS MCP link for cloud AIs (ChatGPT, Claude, Gemini CLI, …).
The app connects *outward* to `wss://<host>/device/<pairing>`; AI clients call
`https://<host>/mcp/<pairing>/<key>` (Streamable HTTP, MCP 2025-06-18) or the legacy SSE transport at
`https://<host>/sse/<pairing>/<key>`. The pairing id and key are random secrets made on the phone; the relay
keeps only hashes, in memory. If the app is closed, calls return "Rust Blender is not open".

Run locally: `pip install -r requirements.txt && uvicorn app:app --port 7860`.
