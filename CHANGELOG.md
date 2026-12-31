# Changelog

All notable changes to Rust Blender are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed
- Project renamed **Ferrous3D** (home-screen name) and published as open source under the MIT license. The bundle id stays `com.rustblender.app`, so updates still install over your existing app and keep your files.

## [0.5.0] - 2026-12-28

An in-place update of 0.4.0: same bundle id (`com.rustblender.app`), so it installs over 0.4.0 and keeps your files, projects and settings. Projects and `settings.json` from 0.2.0–0.4.0 open unchanged (everything new is stored in optional fields; a 0.4.0 project was re-opened and re-exported with this build).

### Added
- **Open Blender and USD files**: `.blend` import (read-only, through the file's own SDNA, so Blender 2.80–4.x files work, plus gzip- and zstd-compressed files and the 5.x large-block-header layout): meshes with UVs, material slots and smooth flags, Principled materials from the node tree, packed Base Color textures, object transforms and parenting, cameras, lights and empties. **USD** (`.usda` text): export of the hierarchy, meshes with UVs and per-material GeomSubsets, UsdPreviewSurface materials with textures, cameras, UsdLux lights and animation (transforms and deforming meshes as time samples); import of the usda subset DCC tools write. `.blend`, `.usda` and `.usd` files show an Import button in the Files list.
- **Sculpting**: Clay, Clay Strips, Layer, Pinch, Snake Hook, Scrape, Mask and Elastic Deform brushes; X/Y/Z symmetry; masks (fill, clear, invert, grow, shrink, smooth, from selection, cavity); auto-masking (topology, face set, boundary); face sets; mesh filters (smooth, inflate, randomize, sphere, scale); multires-lite; **voxel remesh** (and a "blocks" mode). MCP tools `remesh`, `sculpt_stroke`, `sculpt_tools`.
- **Fluids**: smoke and fire (stable-fluids grid with buoyancy, vorticity and fuel burning, rendered as a volume by the path tracer) and liquid (FLIP, surfaced per frame into a mesh sequence that replaces the domain; export as OBJ files). Domains, flows (inflow or geometry) and obstacles. MCP tool `fluid`.
- **Hair / fur**: guide strands grown from a mesh, interpolated children with clump and roughness, comb, strand dynamics (gravity, force fields, collision with the emitter) baked per frame; strands render and export as thin tubes, or convert to a mesh. MCP tool `hair`.
- **Force fields** (wind, vortex, turbulence, force, drag) acting on particles, hair, smoke and liquid; **rigid-body constraints** (fixed, point, hinge, with breaking threshold); **dynamic paint** (lite: canvas vertex colors and wet maps from brush objects). MCP tools `force_field`, `rigid_constraint`, `dynamic_paint`.
- **Rendering ("Cycles-lite 2")**: Principled extras (coat, sheen, subsurface approximation, anisotropy, transmission with IOR, rough glass, volumes inside meshes), **procedural textures** (noise, voronoi, gradient, checker, wave, rings… with a color ramp), **render passes** (combined, denoised, albedo, normal, depth, AO, emission, alpha, object IDs, mattes) with an edge-aware denoiser, **texture baking** (AO, tangent-space normals high→low, curvature, combined, diffuse), and a **compositor** (Render Layers, Image, Blur, Glare, Color Balance, Curves-lite, Exposure, Mix, Alpha Over, Denoise, Cryptomatte-lite, Viewer/Composite). MCP tools `render_passes`, `bake_texture`, `procedural_texture`, `principled`, `compositor`.
- **Modifiers**: Remesh, Shrinkwrap, Displace (with procedural textures), Lattice, Screw, Wireframe, Data Transfer (colors, UVs) and Ocean (FFT, animated, tiles seamlessly).
- **Modeling**: edge slide, vertex slide, dissolve (verts/edges/faces), grid fill, rip, **separate** (selected, loose parts, by material), rotation-aware UV island packing and UDIM tiles. New object types: **metaballs**, **NURBS** curves and surfaces, **point clouds** and **lattices**. MCP tools `separate`, `uv_pack`, `metaball`, `nurbs`, `point_cloud`, `lattice`; `edit_mesh` ops `edge_slide`, `vertex_slide`, `dissolve`, `grid_fill`, `rip`.
- **Rigging & animation**: constraints Child Of, Damped Track, Stretch To, Copy Transforms, Limit Rotation, Limit Scale, Floor, Follow Path; F-curve modifiers (Noise, Cycles, Generator, Stepped); NLA blend modes (replace, add, multiply); pose library; motion paths; dope sheet (list and move keys). MCP tools `fcurve_modifier`, `pose_library`, `nla_blend`, `motion_path`, `dope_sheet`.
- **Geometry nodes**: curve nodes (Curve Line/Circle, Resample, Curve to Mesh, Mesh to Curve, Fill Curve), Mesh Boolean, volumes (Mesh/Points to Volume, Volume to Mesh, Voxel Remesh), Delete/Separate Geometry, Switch, Compare, Boolean Math, Map Range, Noise/Voronoi Texture, Raycast, Geometry Proximity, Sample Index, Capture/Store/Named Attribute, Scene Time, **repeat and simulation zones** and **node groups**.
- **Blender-style Python**: a `bpy` compatibility subset (plus `mathutils` and `bmesh`) on top of `rb`, so simple Blender scripts run: `bpy.data`, `bpy.context`, common `bpy.ops` (primitives, delete/select, modifiers, lights, cameras, transform, import/export incl. USD and `.blend`, render), objects, meshes (`from_pydata`), materials with the Principled node's inputs, `Vector`/`Matrix`/`Euler`/`Quaternion`, and basic `bmesh`.
- New **FX / Sim** panel with buttons for all of the above (every button runs the same command as its MCP tool), the new brushes in Sculpt mode, and settings for the new modifiers.
- `rb-cli bench [--quick]`: timings for voxel remesh, smoke, FLIP and the path tracer.

### Changed
- Version 0.5.0 (`CFBundleShortVersionString` 0.5.0, `CFBundleVersion` 5). The MCP server and cloud link offer 85 tools (was 61): 24 new tools, plus new `edit_mesh` ops, `add_modifier` types and `add_constraint` types.
- The heavy new kernels (remesh, fluids, hair, sculpt brushes, path tracer rows, compositor filters, ocean FFT) run in parallel on all cores.

### Fixed
Found while testing this release, in code that is new in 0.5.0 (none of these affected 0.4.0):
- Ray casts (Raycast node, and the shared triangle BVH used by remesh, shrinkwrap and baking) missed rays that run exactly along a bounding-box face or hit a shared vertex, such as a ray straight down onto a UV sphere's pole.
- Hair dynamics barely moved: every point was pulled back to the groomed shape at full strength; the pull now fades from root to tip, so strands sag and swing under gravity and fields.
- USD import of meshes whose materials are bound per GeomSubset (the way third-party tools write them) put every face in the first slot.
- USD export of animated scenes wrote transforms and deforming points only as time samples, with no default value, so readers that look at the default time (Pixar's usd-core `Get()`, many importers) saw skinned meshes with no points. The current pose is now always written as the default value too.

### Known gaps
- Nothing has run on a real iPhone or iPad yet: the app is built and ad-hoc signed on Linux and tested headlessly. The new FX / Sim panel and sculpt brushes have no automated UI test.
- Lite implementations: multires is Catmull-Clark levels with stored displacement (no per-level sculpting history); Elastic Deform is the grab mode of regularized Kelvinlets only (fixed Poisson ratio 0.4; no twist, scale or smooth modes); FLIP liquid surfacing is coarse at low resolution and volume is only roughly conserved (within 35% in tests); smoke and liquid run on the CPU only (on the 2-core Linux build machine a 64³ grid takes about 0.17 s per frame for smoke and 0.18 s for FLIP; phones will differ); dynamic paint only writes vertex colors and wet maps; subsurface is an approximation; the compositor has a fixed node set; caches (fluid, hair, dynamic paint) are not saved in the project — re-bake after opening.
- `bpy` is a subset: simple scripts work, but most of Blender's API (operators beyond the ones listed, `bpy.types` subclassing, add-ons, drivers via Python, UI) is not there; `join` is not supported.
- `.blend` import skips modifiers, armatures and animation, curves, particles, geometry nodes and linked libraries; the 5.x layout is tested with a synthetic file only. USD: text `.usda` only (no `.usdc`/`.usdz`), no references/payloads/variants, no UsdSkel import (deforming meshes export as point caches). Exported `.usda` files are checked with Pixar's usd-core but have not been opened in Blender yet (the Blender build on the test machine has no USD importer).
- Hair renders as 3-sided tubes (no dedicated strand shading); point clouds and metaballs are not exported as their own types (they export as meshes).

## [0.4.0] - 2026-12-27

An in-place update of 0.3.0: same bundle id (`com.rustblender.app`), so it installs over 0.3.0 and keeps your files, projects and settings. Projects and `settings.json` from 0.2.0 and 0.3.0 open unchanged (everything new is optional).

### Added
- **Export to Rustudio** (Roblox panel): one tap fixes a copy of the scene for Roblox (decimates meshes over 20,000 triangles, shrinks textures over 1024 px, renames objects Roblox would rename), writes one self-contained FBX in studs (bones, skin weights, R15 rig, animation and textures inside; or GLB) and imports it into the place open in your Rustudio window through Rustudio's `import_asset` tool. Progress, a clear message for each failure (wrong token, Rustudio not open, file too big, Play mode) and a **Retry** button; it retries by itself (1 s, 2 s, 4 s) when Rustudio is unreachable. **Save file only** keeps the file in Files; **Copy download link** parks it on your cloud relay for 15 minutes. If no Rustudio is set up yet, the panel asks for its MCP URL and token in place.
- MCP tool `export_rustudio` (and `rb.export_rustudio()` in Python), so AIs can do the same: it returns the file (and, with `include_data`, its base64 for Rustudio's `import_asset`); in the app, `send` imports it into a named Rustudio server and `upload` returns a temporary https link.
- **Connected AIs**: Settings › MCP lists every AI using the app right now (ChatGPT, Claude, Gemini, Grok, Hark, Cursor, … from the name each client sends), with version, cloud link or local network, HTTP or SSE, when it connected, last activity and its tool calls. A 🤖 badge in the top bar shows how many are connected (green while one is active) and opens the list. AIs can ask too: MCP tool `connected_ais`, resource `rustblender://connected-ais`, Python `rb.connected_ais()`.
- Cloud relay 0.4.0: tracks each MCP session's client name/version from `initialize`, its transport, activity and tool calls, and pushes the list to the app over the existing WebSocket; `GET /clients/<pairing>/<key>`; temporary file links (`POST /files/<pairing>/<key>`, 20 MiB, 15 minutes). Older apps keep working with it.
- **FBX import**: binary (FBX 7.x with 32- and 64-bit records and compressed arrays) and ASCII FBX 7.x: meshes with UVs, vertex colors and material slots, materials with embedded or side-by-side textures, the node hierarchy with the full FBX transform (pre/post rotation, pivots, rotation order, geometric transforms), skeletons, skin weights with the bind pose, and the first animation take; axes and units (UnitScaleFactor) are converted. FBX files show an Import button in the Files list.
- **glTF skin and animation import**: skins become armatures with weighted, Armature-modified meshes; node animations become object keys, joint animations become pose keys (linear, step and cubic-spline samplers), morph targets become shape keys (with their weight animation). Extra animations are kept as actions.
- **Freehand knife**: in Edit mode the Knife follows the path you draw (〰 Freehand / ／ Straight toggle); a nearly straight stroke still makes the straight cut-through. MCP: `edit_mesh` op `knife_path`.
- **Snapping**: Snap › "to …" now cycles Increment, Vertex, Edge, Edge Center and Face, and Rotate and Scale snap too (rotate until the dragged point lines up with the target, scale until it reaches it; axis lock respected).
- **Viewport ambient occlusion** (SSAO from the depth buffer, blurred, on in Solid and Material shading) and **shadows from up to 4 lights** in the live viewport. Toggles under Scene › Render (with an AO strength slider).
- **.hdr (Radiance) and .exr (OpenEXR) HDRIs**: World › HDRI keeps their full radiance (stored compactly as RGBE in the project), so bright skies light the scene properly in renders.

### Changed
- Version 0.4.0 (`CFBundleShortVersionString` 0.4.0, `CFBundleVersion` 4). The MCP server and cloud link offer 61 tools (was 59).
- "Send active mesh → <server>" now uses Rustudio's `import_asset` (full FBX with UVs and textures) in the background with retries, instead of picking the first tool with "model" in its name; it never uses `insert_model` (takes .rbxm only) or `upload_asset` (publishes to your Roblox account). Servers that can only run Luau still get the EditableMesh fallback (up to 5,000 triangles).
- FBX exports now declare metres (`UnitScaleFactor` 100). Export for Roblox writes studs with that setting, which Roblox's importer and Rustudio read as one stud per unit.
- FBX skin clusters now store the mesh's bind matrix in `Transform` the way the FBX SDK, Roblox, Rustudio and Assimp read it.

### Fixed
- The viewport's Material shading wrote linear colors straight to the screen (no sRGB encoding), which made every side not facing a light look nearly black (e.g. the camera-facing sides in the GPU smoke render); it now uses the same tone map and sRGB output as the renderer.
- FBX exports were read 100× too small by Blender and other apps (they said centimetres while the numbers were metres).
- Rigged FBX exports could come into Rustudio / Roblox with misplaced bones because the cluster `Transform` was written relative to the bone.
- The knife no longer leaves T-junctions next to the faces it cuts.
- FBX import no longer drops a mesh that shares its name with a bone when the file links the bone's skin cluster to the mesh (Assimp's FBX exporter does this, looking bones up by name). Found by re-importing an Assimp re-save of the smoke scene, where the "Head" mesh (960 triangles) went missing: 12 meshes / 1,326 triangles instead of 13 / 2,286. The link now goes to the same-named bone; covered by a new test.

### Known gaps
- Nothing has run on a real iPhone or iPad yet: the app is built and ad-hoc signed on Linux and tested headlessly. **Export to Rustudio was tested against a stand-in server with Rustudio's tool names and schema, not against your Rustudio window** (its MCP answered 401 during this build, so nothing was sent to your places).
- FBX import: cameras and lights come in as empties; blend shapes, NURBS/patches, multiple UV sets beyond the first, constraints and animation layers' blend modes are ignored; animation is resampled per frame with linear keys. FBX 6 ASCII files are refused.
- glTF import: a mesh attached to a bone as a child node is placed where it is at rest but does not follow the bone.
- The freehand knife cuts whole faces along the path (the cut ends at the edges of the first and last face it crosses, it doesn't stop mid-face) and cuts through hidden faces too.
- SSAO is screen-space (no AO from objects off screen) and is applied to the whole shaded color; viewport shadows cover point/spot lights outside the scene bounds only.
- FBX import of files re-saved by Assimp: Assimp's exporter also attaches that same-named bone's animation curves to the mesh, so in such files the mesh can pick up the bone's motion. Assimp itself reports 0 animations when it reads its own FBX back, while Rust Blender imports the 9 actions it wrote; Assimp counts meshes it shares between objects once (7 meshes / 2,166 triangles for the smoke scene), Rust Blender counts each object (13 / 2,286), so the two tools' totals don't match even when nothing is lost.
- Fluids and hair are still not implemented.

## [0.3.0] - 2026-12-27

An in-place update of 0.2.0: same bundle id (`com.rustblender.app`), so it installs over 0.2.0 and keeps your files, projects and settings. Projects saved by 0.2.0 open unchanged; everything new is stored in optional fields that older files simply don't have.

### Added
- **Physics**: rigid bodies (active/passive, box/sphere/convex hull/mesh shapes, mass, friction, bounciness, damping, animated passive bodies), cloth with pinned vertices, soft bodies (springs + shape goal + pressure) and colliders. **Simulate** plays the result back on the timeline from a cache; **Bake to keyframes** turns rigid bodies into ordinary keyframes that export to glTF/FBX. New Physics panel and MCP tools `rigid_body`, `cloth`, `soft_body`, `collision`, `physics`.
- **Geometry nodes** modifier with a node graph: mesh primitives, Transform, Set Position, Join Geometry, Distribute Points on Faces, Instance on Points, Realize Instances, Mesh to Points, Subdivide, Subdivision Surface, Extrude Mesh, Merge by Distance, Math, Vector Math, Random Value, Position, Normal, Index, Value, Vector, Combine/Separate XYZ. Fields are evaluated per element like in Blender. MCP tool `geometry_nodes`.
- **Grease pencil**: draw 3D strokes with your finger or Apple Pencil (pressure), layers (visible/locked/opacity), colors, thickness, fills and per-frame drawings; strokes show in the viewport and renders and convert to mesh for export. MCP tool `grease_pencil`.
- **Touch node canvas** for the shader node editor and geometry nodes: drag nodes, drag from a socket to link, pinch to zoom.
- **Rendering**: ray-traced shadows, ambient occlusion and anti-aliasing (1–3× supersampling) in the CPU renderer; a **path tracer** ("Cycles-lite": samples, bounces, emissive surfaces, environment light) that runs in the background; **World** settings with an HDRI/panorama image (strength, rotation, show as background). MCP tools `world`, `render_settings`.
- Viewport shadow map (first light) in the live viewport.
- **Graph editor**: select and drag keys and Bezier handles, handle types (auto clamped, auto, vector, aligned, free), interpolation and extrapolation (constant, linear, cyclic). MCP tool `fcurve`.
- **Drivers**: drive location/rotation/scale or a shape key with a Python expression and variables that read other objects' transforms or the distance between two objects. MCP tool `driver`.
- **Bevel with segments and profile** (round, flat chamfer or anything in between), in Edit mode and in the Bevel modifier.
- **Region inset**: inset the selected faces as one region (with depth), keeping the mesh closed.
- **UV editor tools**: tap to select UV vertices, select linked islands, move by dragging, rotate 90°, scale, flip, pin/unpin (LSCM unwrap keeps pinned UVs in place), stitch, pack islands. MCP tool `uv_edit`.
- **Snap to vertex / face**: with Snap on, the new "to …" button switches Move between increment, vertex (nearest vertex under your finger) and face (surface under your finger) snapping.
- The MCP server and cloud link now offer 59 tools (was 47).

### Changed
- Version 0.3.0 (`CFBundleShortVersionString` 0.3.0, `CFBundleVersion` 3).
- The UV editor's drag now moves the UVs selected in the UV editor (or the selected faces' UVs when nothing is picked there), instead of always moving whole faces.
- F-curves made in 0.2.0 (auto-clamped handles) play back exactly as before; the graph editor only changes a curve when you edit it.

### Fixed
Both found while testing 0.3.0, before release:
- The viewport no longer crashes when shadows are on: the shadow pass bound the shadow map as a texture while drawing into it, which wgpu rejects.
- Bevel with a flat profile (0) now puts the middle segment points exactly on the chamfer plane instead of bulging slightly outward.

### Known gaps
- Nothing has run on a real iPhone or iPad yet: the app is built and ad-hoc signed on Linux and tested headlessly.
- Viewport ambient occlusion is partial: AO is in renders only, not in the live viewport. Viewport shadows come from the first light only.
- HDRI loads PNG and JPG panoramas only (no `.hdr` or `.exr`).
- The knife is still a straight cut (no freehand path).
- Vertex/face snapping works for Move only (not rotate/scale, edges or edge midpoints) and has no automated test yet.
- FBX import, and skins/animations in glTF import, are not started.
- Fluids, hair, and geometry-node types beyond the list above are not implemented.

## [0.2.0] - 2026-12-25

An in-place update of 0.1.0: same bundle id (`com.rustblender.app`), so it installs over 0.1.0 and keeps your files, projects and settings.

### Added
- **Connect to cloud** (Settings › MCP): the app connects outward over WebSocket (`wss://<relay>/device/<pairing>`) to a public relay and gets one private HTTPS MCP link, `https://<relay>/mcp/<pairing>/<key>`, that cloud AIs (ChatGPT, Claude, Gemini CLI, Claude Code, Grok and other MCP clients) can use without being on your Wi-Fi.
- Pairing id, access key and device secret are generated randomly on the device (OS RNG) the first time you turn it on and kept in `settings.json`. **New link…** replaces them, which turns the old link off.
- Public link with **Copy link** (uses the iOS clipboard), **Copy SSE link** for older clients, and a QR code.
- Short per-AI setup steps in the app for ChatGPT (Plugins › + › Add custom MCP server), Claude (Customize › Connectors › + Add › Add custom connector), Gemini CLI, Claude Code and other clients.
- Online / Connecting / Offline status with the next retry time, **Reconnect now**, a tool-call counter and a short link log.
- Automatic reconnect with exponential backoff (1 s up to 30 s) while the app is open; the relay host is prefilled (`https://rust-blender-relay.onrender.com`) and can be changed.
- Cloud relay server (`relay/`, Python FastAPI + uvicorn, Dockerfile): Streamable HTTP MCP (spec 2025-06-18, also accepts 2025-03-26 and 2024-11-05) at `/mcp/<pairing>/<key>` or `/mcp/<pairing>` with `Authorization: Bearer <key>`, the legacy HTTP+SSE transport at `/sse/<pairing>/<key>`, no OAuth, many pairings at once, only hashes of the secrets kept and only in memory.
- When the app is closed, the link answers with a clear error, "Rust Blender is not open…", and `tools/list` falls back to the last tool list the app sent.
- `rb-cli cloud-serve` (headless app connected to a relay) and `rb-cli cloud-test` (end-to-end check through the public link), plus `tests/cloud_e2e.py`, which tests both transports with the official Python `mcp` client.
- About / Changelog section at the bottom of Settings, showing this file.

### Changed
- Version 0.2.0 (`CFBundleShortVersionString` 0.2.0, `CFBundleVersion` 2).
- The MCP request handler is shared by the LAN server and the cloud link, so both offer the same 47 tools and return screenshots as MCP image content.
- The settings screen redraws while the cloud link is on, so cloud tool calls run without touching the screen.

### Fixed
- Settings saved by 0.1.0 load correctly in 0.2.0: settings that are missing now take their defaults instead of resetting the whole settings file.

## [0.1.0] - 2026-12-25

First release: a touch-first 3D modeling and animation app for iPhone and iPad, written in Rust (egui + wgpu/Metal via eframe), built and ad-hoc signed on Linux.

### Added
- Modeling in Edit mode: primitives, vertex/edge/face select, move/rotate/scale with axis lock, proportional editing, extrude, inset, bevel, loop cut, knife, bisect, bridge, spin, fill, merge, subdivide and more.
- Modifier stack: mirror, subdivision surface, array, solidify, boolean, decimate, bevel, armature, triangulate, smooth, weld.
- Sculpt (draw, smooth, grab, inflate, crease, flatten, dyntopo-lite), vertex/texture/weight paint.
- UV tools (smart/cube/cylinder/sphere projection, LSCM unwrap with seams, UV editor), PBR materials, image textures and shader nodes.
- Rigging (armatures, R15 template, automatic weights, IK), keyframe animation with interpolation, NLA, shape keys, constraints, particles.
- Lights, cameras, curves and text; CPU renderer and wgpu viewport (solid, material, flat, wireframe, X-ray).
- Import/export: glTF/GLB, FBX, OBJ and the `.rblend` project format; files appear in the Files app.
- Roblox helpers: studs units, triangle meter, validation, Export for Roblox (FBX/GLB), LODs, send a mesh to Studio through a remote MCP server.
- Embedded Python (RustPython) with the `rb` module.
- MCP server on the local network (Streamable HTTP, JSON-RPC 2.0, protocol 2025-06-18, optional bearer token, 47 tools including `run_python` and `screenshot`).
- MCP client for remote servers and an AI chat that uses the app's tools with any OpenAI-compatible provider (OpenRouter, Groq, …).
