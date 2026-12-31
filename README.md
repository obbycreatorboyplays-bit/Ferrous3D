# Ferrous3D (formerly "Rust Blender") 0.5.0

A touch-first 3D modeling and animation app for iPhone and iPad, written in Rust (egui + wgpu/Metal + winit via eframe 0.32), with an embedded Python interpreter (RustPython), an MCP server and client, an AI chat that can use the app's tools, and Roblox export helpers.

> Ferrous3D is an independent project. It is not affiliated with or endorsed by the Blender Foundation; "Blender" is a trademark of the Blender Foundation and is used here only to describe compatibility (.blend import, a `bpy`-style API).

* **Download:** the IPA is attached to each [GitHub Release](../../releases).
* **IPA:** `dist/RustBlender.ipa` (bundle id `com.rustblender.app`, version 0.5.0 (build 5), iOS 16.0+, iPhone + iPad, arm64, ad-hoc signed with `ldid`)
* **Feature checklist vs. Blender:** see [FEATURES.md](FEATURES.md) · **What changed:** [CHANGELOG.md](CHANGELOG.md)
* **Updating from 0.1.0–0.4.0:** install the new IPA over the old app (same bundle id). Your files, projects and settings stay.

> ⚠️ Built entirely on Linux (no Mac and no iPhone). The Mach-O binary is checked (arm64, platform iOS, minos 16.0, links UIKit/Metal, has a code signature) and the same code runs on desktop Linux, where it is unit- and smoke-tested. It has **never been launched on a device**, so expect first-run issues on the phone (touch details, keyboard, safe area).

## Install (sideload)
1. Copy `RustBlender.ipa` to your computer or phone.
2. Install it with **AltStore / SideStore** (open the IPA, "Install"), or **Sideloadly** (drag the IPA in, sign in with your Apple ID, Start). They re-sign the app with your Apple ID, so it runs for 7 days with a free account before you need to refresh it.
3. iPhone: Settings › General › VPN & Device Management › trust your Apple ID (first time only). On iOS 16+ also turn on Settings › Privacy & Security › Developer Mode.
4. Open **Rust Blender**. Your files appear in the Files app under **On My iPhone › Rust Blender** (put PNG/JPG/GLB/OBJ/.rblend files there to import them; exports land there too).

## Using it
* **Top bar:** mode (Object, Edit, Sculpt, Pose, Weight, Vertex Paint, Texture Paint), the 🤖 Connected AIs badge (how many AIs are using the app; tap it for the list), undo/redo, shading (Solid/Material/Flat), Wire, X-ray, frame selected, view presets, panels toggle.
* **Viewport:** one finger orbits (in View/Select tools) or runs the active tool (Move/Rotate/Scale drags, Box select, Knife path or line, brushes). Two fingers pinch to zoom and drag to pan. Tap selects. Double-tap the ground puts the 3D cursor there.
* **Bottom toolbar:** tools, axis lock X/Y/Z, Snap (to Increment, Vertex, Edge, Edge Center or Face; works for Move, Rotate and Scale), Extend, Knife Freehand/Straight; per-mode operators (Add menu, Extrude, Inset, Bevel, Loop cut, Merge, Bridge, Spin, Fill, Knife, brushes…). The timeline shows up when something is animated.
* **Panels** (side panel in landscape, bottom sheet in portrait): Outliner, Object (transform, parent, shape keys, light/camera/curve/text settings, constraints), Modifiers, Material (+ shader nodes), UV (projections, unwrap, UV editor), Rig, Animation (keys, interpolation, NLA), Particles, Scene/Render, FX / Sim (0.5.0: remesh & sculpt extras, fluids, hair, force fields, dynamic paint, shading/render passes/baking/compositor, constraints & animation tools, metaballs/NURBS/point clouds/lattices, slide/dissolve/grid fill/rip/separate, UV packing), Roblox, Files (import glTF, FBX, OBJ, USD `.usda` and Blender `.blend`), Python, AI Chat, Settings/MCP.

### Python
```python
import rb
cube = rb.add("cube", name="Box", size=2)
cube.edit("select_faces", indices=[1]); cube.edit("extrude", distance=0.5)
cube.modifier_add("subsurf", levels=2)
cube.material(color=(1, 0.3, 0.1, 1), roughness=0.4)
cube.key(1); cube.location = (0, 0, 3); cube.key(24)
rb.export("box.glb"); rb.export_roblox("Box", "fbx"); rb.export_rustudio("Box")
print(rb.connected_ais())       # which AIs are connected right now
print(rb.call("scene_info"))   # any MCP tool name works with rb.call
```

0.5.0: simple Blender scripts also run through a `bpy` subset (with `mathutils` and `bmesh`):
```python
import bpy
bpy.ops.mesh.primitive_cube_add(size=2, location=(0, 0, 1))
cube = bpy.context.active_object
cube.modifiers.new("Sub", 'SUBSURF').levels = 2
mat = bpy.data.materials.new("Red"); mat.use_nodes = True
mat.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (1, 0, 0, 1)
cube.data.materials.append(mat)
```

### MCP server (AI agents → the app)
Settings › MCP shows the endpoint, e.g. `http://192.168.1.20:8765/mcp` (Streamable HTTP, JSON-RPC 2.0, protocol 2025-06-18, optional bearer token). 85 tools: `list_objects`, `scene_info`, `get_object`, `create_primitive`, `create_mesh`, `transform`, `edit_mesh` (30 ops), `add_modifier`, `apply_modifier`, `set_material`, `load_texture`, `uv_unwrap`, `add_armature`, `add_r15_rig`, `parent_with_weights`, `pose_bone`, `add_keyframe`, `set_frame`, `add_particles`, `bake_particles`, `decimate`, `generate_lods`, `add_light`, `add_camera`, `add_curve`, `add_text`, `add_constraint`, `shape_key`, `sculpt`, `collection`, `nla`, `export`, `import`, `validate_roblox`, `export_for_roblox`, `render`, `screenshot`, `run_python`, 0.3.0: `rigid_body`, `cloth`, `soft_body`, `collision`, `physics`, `geometry_nodes`, `grease_pencil`, `world`, `render_settings`, `fcurve`, `driver`, `uv_edit`, 0.4.0: `export_rustudio`, `connected_ais` (also the resource `rustblender://connected-ais`), 0.5.0: `remesh`, `sculpt_stroke`, `sculpt_tools`, `fluid`, `hair`, `force_field`, `dynamic_paint`, `rigid_constraint`, `render_passes`, `bake_texture`, `procedural_texture`, `principled`, `compositor`, `fcurve_modifier`, `pose_library`, `nla_blend`, `motion_path`, `dope_sheet`, `metaball`, `nurbs`, `point_cloud`, `lattice`, `separate`, `uv_pack`, then `undo`, `redo`, … iOS pauses apps in the background, so keep Rust Blender open while an agent works.

### Cloud link: one public MCP URL for ChatGPT, Claude & co. (new in 0.2.0)
The LAN endpoint only works on your Wi-Fi. **Settings › MCP › Connect to cloud** makes the app connect *outward* to a relay, which gives you one private HTTPS link that any cloud AI can use:

```
https://rust-blender-relay.onrender.com/mcp/<pairing-id>/<key>      Streamable HTTP (MCP 2025-06-18)
https://rust-blender-relay.onrender.com/sse/<pairing-id>/<key>      legacy HTTP+SSE, for older clients
```
* The pairing id (20 chars) and key (32 chars) are random, made on the phone, and stored in `settings.json`. The link works like a password: anyone with it can drive the app while it is open. **New link…** replaces it and turns the old one off. Clients that can set headers may also use `https://<relay>/mcp/<pairing-id>` with `Authorization: Bearer <key>`.
* The screen shows the link with **Copy link** / **Copy SSE link**, a QR code, the status (Online / Connecting / Offline + retry time, **Reconnect now**) and short steps per AI:
  * **ChatGPT** (web): Plugins › + › Add custom MCP server › paste the link under Connection › No authentication › tick "I understand and want to continue" › Create as a plugin; then type @ in a chat. Older accounts: Settings › Apps & Connectors › Advanced settings › Developer mode › Create. OpenAI lists this for Business and Enterprise/Edu; check whether it shows on Plus/Pro. The mobile app can't add servers.
  * **Claude** (claude.ai / Desktop): Customize › Connectors › + Add › Add custom connector (or Custom › Web) › paste the link › sign-in: No sign-in › Add. Free plans allow one custom connector.
  * **Gemini CLI**: `~/.gemini/settings.json` → `{"mcpServers": {"rustblender": {"httpUrl": "<link>"}}}`
  * **Claude Code**: `claude mcp add --transport http rustblender <link>`
  * **Others** (Grok, Cursor, Hark, …): paste the link wherever a remote MCP server URL goes.
* (Menu names checked on 2026-12-25 against the OpenAI and Claude help centers; both change often.)
* **Limits:** iOS pauses apps in the background, so keep Rust Blender open in the foreground while an AI works; the link reconnects by itself (backoff 1 s → 30 s) when you come back. If the app is closed, calls answer "Rust Blender is not open…". The relay runs on Render's free tier, which **sleeps after ~15 minutes without traffic**; the first request after that takes roughly 30–60 s while it wakes (the app's open WebSocket keeps it awake while connected, and the app retries until the relay is up). A relay restart forgets pairings in memory; the app simply re-registers.

#### Connected AIs (new in 0.4.0)
Settings › MCP starts with **Connected AIs**: every AI using the app right now, by the name its MCP client sends (ChatGPT, Claude, Gemini, Grok, Hark, Cursor, …), with version, *Cloud link* or *Local network*, HTTP or SSE, when it connected, when it was last active, and how many tool calls it made. The 🤖 badge in the top bar shows the count (green while one is active). For cloud clients the relay (0.4.0+) tracks each session from its `initialize` and pushes the list to the app over the WebSocket; local-network clients are tracked by the app's own server. A client is listed for 30 minutes after its last request (or until its SSE stream closes).

#### The relay (`relay/`)
Python FastAPI + uvicorn (`relay/app.py`, `Dockerfile`). Device side: `wss://<host>/device/<pairing>?secret=<device secret>`, then a hello with `sha256(key)` and the tool list; requests are forwarded as `{"type":"rpc","rid","msg"}` and answered with `{"type":"rpc_result","rid","msg"}` (screenshot image content passes through). The first device to claim a pairing id fixes `sha256(device secret)` for it. `initialize`/`ping` are answered by the relay; `tools/list` falls back to the last list the app sent. 0.4.0: the relay keeps one record per MCP session (clientInfo, transport, activity, tool calls) and sends `{"type":"clients","clients":[…]}` to the app (older apps ignore it); `GET /clients/<pairing>/<key>` returns the same list; `POST /files/<pairing>/<key>?name=x.fbx` parks a file (≤ 20 MiB) for 15 minutes at `GET /files/<token>/<name>`. Health: `GET /healthz`.

Deployed at **https://rust-blender-relay.onrender.com** (Render free web service `rust-blender-relay`, image `python:3.12-slim`, Frankfurt). Its Docker command fetches `boot.py` from the public Hugging Face repo [scbedre/rust-blender-relay](https://huggingface.co/scbedre/rust-blender-relay), which installs FastAPI/uvicorn, downloads `app.py` and starts it on `$PORT`. To update the relay: upload a new `app.py` to that repo and press **Manual Deploy** on Render (or let it restart). (A Hugging Face Docker Space was the first choice, but free Docker Spaces now need HF PRO.) Run it yourself anywhere: `docker build -t rb-relay relay && docker run -p 7860:7860 rb-relay`, then put your host in the app's Relay field.

### Remote MCP servers + AI chat (the app → AI and other servers)
Settings › Remote MCP servers: add a name, URL and bearer token, then **Test**. Settings › AI chat: an OpenAI-compatible base URL, API key and model (presets for OpenRouter `openrouter/free` and Groq `openai/gpt-oss-120b`). The AI Chat panel gives the model all local tools plus the tools of every enabled remote server (`mcp_<name>__<tool>`).

### Roblox
Roblox panel: switch to studs, a triangle meter per mesh (20,000 limit) with "Decimate to fit", Validate, **Export for Roblox (FBX/GLB)** (writes `<name>_roblox.fbx` + textures to Documents, in studs, Y-up; FBX files declare one metre per unit, which Roblox and Rustudio read as one stud), the R15 rig template and LODs.

#### Export to Rustudio (new in 0.4.0)
1. Once: in Rustudio (web.rustudio.org or the app) open the **MCP** panel and copy the server URL (`https://web.rustudio.org/__mcp/<id>`) and token. Paste them in the Roblox panel (or Settings › Remote MCP servers).
2. Tap **⇪ Export to Rustudio**. Rust Blender fixes a *copy* of the scene for Roblox (meshes over 20,000 triangles decimated, textures over 1024 px shrunk, names Roblox would change renamed; skinned meshes are reported instead of decimated), writes one self-contained **FBX** (or GLB) in studs with bones, skin weights, R15 bone names, animation and textures inside, and sends it to Rustudio's `import_asset` tool (`{"name": "X.fbx", "data": <base64>}`, at most 20 MiB), which imports it into the open place as MeshParts, as Rustudio's own Import does. A copy is saved in Files as `<name>_rustudio.fbx`.
3. Progress and the result show below the button. If Rustudio isn't open (or MCP is off, or it's in Play mode, or the token is wrong) you get a plain message and a **Retry** button; unreachable servers are retried automatically (1 s, 2 s, 4 s). Imports are never re-sent after a timeout without asking, so nothing is imported twice.

Options: *Selected only*, *Fix limits*, FBX or GLB; **Save file only**; **Copy download link** (with the cloud link on, parks the file on your relay for 15 minutes). AIs can do the same with the MCP tool `export_rustudio` (`include_data: true` returns the base64 for Rustudio's `import_asset`; in the app, `send: "<server name>"` imports it, `upload: true` returns a link). **Active mesh → <server>** sends just the active mesh the same way; bridges that only run Luau get it rebuilt with `AssetService:CreateEditableMesh` (meshes up to 5,000 triangles).

## Building from source (Linux, no Mac)
Toolchain used here (all under `/workspace/tools`):
1. Rust stable + `rustup target add aarch64-apple-ios`
2. `apt install clang-19 lld-19 llvm-19 build-essential` (lld provides `ld64.lld`)
3. iOS SDK: `git clone --filter=blob:none --sparse https://github.com/theos/sdks && git sparse-checkout set iPhoneOS16.5.sdk`
4. Linker wrapper `tools/ios/clang-ios`: `clang-19 -target arm64-apple-ios16.0 -isysroot iPhoneOS16.5.sdk -fuse-ld=lld` (see `scripts/setup-toolchain.sh`)
5. `ldid` (ProcursusTeam static build) for ad-hoc signing
6. `ios/build_ipa.sh` builds `--target aarch64-apple-ios --release` and zips `Payload/RustBlender.app` into `dist/RustBlender.ipa`

`patches/` carries three tiny iOS fixes for crates used by RustPython 0.4 (wired in with `[patch.crates-io]`): `nix` 0.27 and `rustpython-stdlib` referenced macOS-only libc items (`sockaddr_ctl`, `SYSPROTO_*`), and `rustpython-vm` called `libc::system`, which iOS doesn't have.

Desktop: `cargo run --release --bin rust-blender` (the same UI, mouse: drag to orbit, Shift-drag to pan, wheel to zoom). Headless: `cargo run --release --bin rb-cli -- smoke out/`.

## Tests
* `cargo test --release --workspace`: unit and integration tests for the mesh operators (each result checked as a closed, consistently wound mesh), bevel, loop cut, knife, bridge, spin, fill, subdivision surface, mirror/array/solidify/boolean (volumes checked), decimation, UV/LSCM (distortion), rigging/skinning/IK, animation curves/NLA, particles, sculpt/paint, curves/text/nodes, glTF (parsed by the `gltf` crate and round-tripped), FBX structure, OBJ round trip, project save/load, commands/undo, Roblox validation, constraints, CPU render, Python bindings, and the MCP server/client.
* `rb-cli smoke`: builds a scene (modeling, modifiers, textures, LSCM, R15 rig + keys, particles, Python), validates it for Roblox, exports FBX/GLB/glTF/OBJ/.rblend, reloads the project, renders on the CPU and through the real wgpu viewport pipeline offscreen (Mesa lavapipe).
* `rb-cli mcp-test`: MCP server + client round trip (auth, tools/list, tools/call, run_python, screenshot image content, error path, connected_ais lists the client).
* `rb-cli cloud-test [relay]`: connects to the relay like the phone does, checks the offline error, then calls tools/list, create_primitive, list_objects and screenshot through the public link; `rb-cli cloud-serve [relay] [pairing key secret] [seconds]` runs a headless app on the relay and prints its link.
* `tests/cloud_e2e.py <link>`: the official Python `mcp` client over Streamable HTTP and legacy SSE (initialize, tools/list, create_primitive, list_objects, screenshot PNG, connected_ais + the connected-AIs resource) plus the relay's `/clients` endpoint and a wrong-key check.
* External validators: the Khronos glTF-Validator (npm `gltf-validator`) and Assimp (`assimp info`) on the exported files, and import round trips: our FBX/GLB and Assimp's re-saved binary FBX, ASCII FBX and GLB imported back by `rb-cli convert` (see `tests/validate_exports.sh`).
* 0.4.0 unit/integration tests (`crates/rb-core/tests/v040.rs`, `crates/rb-mcp/tests/mcp.rs`): FBX import (binary 7.4, 7.5 with compressed arrays, ASCII) and glTF skin/animation import compared vertex-for-vertex with the original at several frames, freehand knife, snapping, .hdr/.exr, Export to Rustudio against a stand-in server with Rustudio's tools (retry, token and offline errors), connected AIs on the LAN server.
* 0.5.0 tests (`crates/rb-core/tests/v050.rs`, `v050b.rs`, `crates/rb-script/tests/bpy.rs`): `.blend` import (Blender 4.3 files, gzip, zstd, legacy and 5.x layouts), USD round trip and third-party-style `.usda`, voxel remesh, sculpt brushes/symmetry/masks/face sets/filters/multires, metaballs, smoke/fire, FLIP liquid, hair, force fields, rigid-body constraints, dynamic paint, ocean, render passes/denoise/Principled extras, procedural textures and baking, compositor, new constraints/F-curve modifiers/NLA blend/pose library, new modifiers and edit ops, UV packing/UDIM, the new geometry nodes (incl. repeat/simulation zones and groups), every new MCP tool end to end, and a Blender-style `bpy` script. `tests/validate_exports.sh` also opens our `.usda` in Pixar's usd-core, imports a `.usda` written by usd-core, and imports `.blend` files (plain and zstd) saved by Blender 4.3; it opens our `.usda` in Blender too when that Blender build has USD support (the Linux package used here doesn't).
* `rb-cli bench [--quick]`: timings for voxel remesh, smoke, FLIP liquid and the path tracer.

## Layout
```
crates/rb-core    scene model, mesh ops, bevel, subsurf, CSG, decimate, UV/LSCM, rig, anim, particles,
                  sculpt/paint, curves/text, shader nodes, CPU renderer, glTF/FBX/OBJ IO (io_fbx_import.rs:
                  FBX import), snapping, HDR images, Roblox + Rustudio export, commands; src/v5/: 0.5.0 .blend/USD,
                  remesh, sculpt extras, fluids, hair, forces, shading, path tracer passes, compositor, ocean
crates/rb-script  RustPython embedding + the `rb` module + the 0.5.0 `bpy`/`mathutils`/`bmesh` subset (src/py/bpy.py)
crates/rb-mcp     MCP server (tiny_http), cloud relay link (src/cloud.rs: tungstenite + rustls), connected AIs
                  (src/clients.rs), Rustudio sender (src/rustudio.rs), MCP client +
                  OpenAI-compatible tool-calling agent (ureq/rustls)
relay/            cloud relay server (FastAPI, Dockerfile, boot.py for Render)
app/              eframe GUI (src/app.rs), wgpu viewport (src/viewport.rs), iOS glue (src/ios.rs), rb-cli
ios/              Info.plist, entitlements, icons, build_ipa.sh
patches/          iOS fixes for nix / rustpython-vm / rustpython-stdlib
dist/             RustBlender.ipa
```


## Building
Requires Rust stable. `cargo test --release --workspace` runs the tests on Linux; `ios/build_ipa.sh` cross-builds the unsigned/ad-hoc IPA (see the script for the toolchain it needs). CI runs the tests on every push.

## License
MIT. See [LICENSE](LICENSE).
