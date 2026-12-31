# Rust Blender 0.5.0 — feature checklist vs. Blender

Legend: ✅ works (covered by tests or the headless smoke test) · 🟡 partial / simplified · ❌ missing.
Everything here was built and tested on Linux. **Nothing has run on a real iPhone yet** (no device or Mac in the build sandbox). The iOS binary compiles, links against UIKit/Metal and is ad-hoc signed, but touch handling, the soft keyboard bridge and Metal rendering on a phone are untested.

## 1. Modeling (Edit mode)
| Feature | Status | Notes |
|---|---|---|
| Primitives: cube, UV sphere, ico sphere, cylinder, cone, plane, grid, torus | ✅ | All closed meshes have UVs (tests check they are watertight) |
| Vertex / edge / face select, select all/none, select linked, box select | ✅ | Tap to select, "+ Extend" toggles add mode; X-ray toggle selects hidden verts |
| Move / rotate / scale with X/Y/Z lock | ✅ | Drag with one finger in the viewport |
| Proportional editing (smooth falloff, radius) | ✅ | Edit mode "◎ Prop" |
| Snapping | ✅ | Increment (grid step, 15°, 0.1 scale); 0.4.0: Move, Rotate and Scale snap to the vertex, edge (closest point), edge center or face under your finger ("to …" button next to Snap), axis lock respected. Tested (finding vertex/edge/edge center/face targets, rotate angle, scale factor). No "snap with closest/active" options |
| Extrude (region, edges) | ✅ | |
| Inset | ✅ | Individual faces, or (0.3.0) the selection as one region with depth; mesh stays closed (tested) |
| Bevel (edge and vertex) | ✅ | 0.3.0: segments (up to 64) and profile (round, flat chamfer, in between); corners filled, mesh stays closed (tested) |
| Loop cut (N cuts) | ✅ | Walks quad rings, patches the neighbouring n-gons |
| Merge (at center), merge by distance | ✅ | |
| Delete verts / edges / faces / only faces | ✅ | |
| Subdivide | ✅ | Neighbours stay watertight |
| Knife | ✅ | 0.4.0 freehand: cuts along the path you draw (each stroke segment cuts the faces under it; tested to keep the mesh closed and to leave faces off the path whole). A straight stroke cuts straight through like Bisect. Cuts whole faces (the cut doesn't stop mid-face) and through hidden faces |
| Bisect | ✅ | |
| Bridge edge loops | ✅ | Needs equal vertex counts |
| Spin | ✅ | Around the 3D cursor, Z axis |
| Fill (F) | ✅ | Boundary loop, or verts sorted by angle |
| Edge slide, vertex slide, dissolve (verts/edges/faces), grid fill, rip | ✅ | 0.5.0, `edit_mesh` ops (MCP/Python, tested) and buttons in the FX / Sim panel with fixed amounts (slide 0.5, rip along +X); no interactive drag slide on the Edit-mode toolbar yet |
| Edge crease | ❌ | |
| Smooth vertices, duplicate, flip normals, triangulate, mark seams | ✅ | |
| Shade smooth / flat, auto smooth angle | ✅ | Normals split by angle |
| Join objects | ✅ | |
| Separate (selected, loose parts, by material) | ✅ | 0.5.0, MCP `separate` and the FX / Sim panel; tested |

## 2. Modifiers (non-destructive stack, reorder/apply/toggle)
| Modifier | Status |
|---|---|
| Mirror (X/Y/Z, merge) | ✅ |
| Subdivision surface (Catmull-Clark, boundary rules, up to 4 levels) | ✅ |
| Array (relative + constant offset, merge) | ✅ |
| Solidify | ✅ |
| Boolean (difference, union, intersect; BSP CSG) | ✅ volume-checked in tests; slow on dense meshes |
| Decimate (quadric) | ✅ |
| Bevel (angle limit, segments, profile) | ✅ |
| Armature (skinning) | ✅ |
| Triangulate, Smooth, Weld | ✅ |
| Geometry Nodes (0.3.0, see §15) | ✅ |
| 0.5.0: Remesh (voxel / blocks), Shrinkwrap (nearest / project), Displace (procedural textures), Lattice, Screw, Wireframe, Data Transfer (colors, UVs), Ocean (FFT) | ✅ tested |
| Others (Cast, Curve, Hook, Laplacian, Multires as a modifier, Skin, Weighted Normal, …) | ❌ |

## 3. Sculpt
| Feature | Status |
|---|---|
| Draw, Smooth, Grab, Inflate, Crease, Flatten brushes (radius, strength, invert) | ✅ |
| Dyntopo-lite (splits long edges under the brush) | 🟡 subdivide-only, no collapse, no detail by screen size |
| 0.5.0 brushes: Clay, Clay Strips, Layer, Pinch, Snake Hook, Scrape, Mask, Elastic Deform | ✅ tested through `sculpt_stroke`; 🟡 Elastic Deform is Kelvinlet-lite. Touch strokes untested on device |
| 0.5.0: X/Y/Z symmetry, masks (fill/clear/invert/grow/shrink/smooth/cavity), auto-masking (topology, face set, boundary), face sets, mesh filters | ✅ tested |
| 0.5.0: Voxel remesh (+ blocks mode) | ✅ tested (closed result); parallel |
| 0.5.0: Multires | 🟡 lite: Catmull-Clark levels with stored displacement, apply/level switch |
| Falloff curves, dyntopo collapse, cloth/pose/boundary brushes | ❌ |

## 4. UV
| Feature | Status |
|---|---|
| Smart UV project, cube, cylinder, sphere projection | ✅ |
| Unwrap (LSCM, uses seams), chart packing | ✅ distortion < 2% on a test grid |
| UV editor (0.3.0): tap-select UV vertices, select linked islands, drag to move, rotate 90°, scale, flip, pin/unpin, stitch, pack islands, texture behind | ✅ core ops tested; no box select or free rotate/scale gesture in the panel yet (box select is available through MCP `uv_edit`) |
| Pinned UVs kept by LSCM unwrap | ✅ |
| Mark / clear seams | ✅ |

## 5. Materials & textures
| Feature | Status |
|---|---|
| PBR: base color, metallic, roughness, emission (+strength), normal map, alpha, double-sided | ✅ (normal map is stored and exported; the viewport doesn't draw it) |
| Image textures (PNG/JPG from Documents), multiple material slots, assign to faces | ✅ |
| Shader nodes: Principled, Emission, RGB, Value, Image Texture, Mix Color, Math, Normal Map, Output | 🟡 the graph is folded into one Principled material for viewport/export; 0.3.0 edits it on a touch node canvas (drag nodes, drag sockets to link, pinch zoom) |
| Vertex paint | ✅ |
| Texture paint (paints into the base color image at the UV under your finger) | ✅ |
| 0.5.0 procedural textures (noise, voronoi, gradient, checker, wave, rings, …) with a color ramp, evaluated by the path tracer and bakeable to an image for the viewport/export | ✅ tested |
| 0.5.0 Principled extras: coat, sheen, subsurface, anisotropy, transmission/IOR, volume inside a mesh | 🟡 path tracer only; subsurface and anisotropy are approximations |
| 0.5.0 texture baking: AO, tangent-space normal (high→low), curvature, combined, diffuse | ✅ tested |
| Shader-to-RGB, light paths, OSL, EEVEE | ❌ |

## 6. Rigging
| Feature | Status |
|---|---|
| Armatures: add/extrude/delete bones, edit head/tail | ✅ |
| Parent with automatic weights (envelope/distance falloff, max 4 influences) | ✅ (not Blender's heat-diffusion weights) |
| Weight painting (add/subtract per bone, heat-map display) | ✅ |
| Pose mode (pick bone, rotate/move/scale, reset) | ✅ |
| IK constraint (CCD, chain length) | ✅ |
| R15 rig template (Roblox bone names + hierarchy, blocky body) | ✅ |
| 0.5.0 constraints: Child Of, Damped Track, Stretch To, Copy Transforms, Limit Rotation, Limit Scale, Floor, Follow Path | ✅ tested (object constraints) |
| 0.5.0 pose library (save / apply with factor / key) | ✅ tested |
| Bone roll editing, B-bones, bone constraints other than IK, custom shapes | ❌ |

## 7. Animation
| Feature | Status |
|---|---|
| Timeline, play/pause, frame range, fps | ✅ |
| Keyframes for object location/rotation/scale and pose bones | ✅ |
| Interpolation: constant, linear, Bezier (auto-clamped handles) | ✅ |
| Shape keys (add, value slider, keyframe values) | ✅ |
| NLA-lite: action list, active action, push to strip, strip start/repeat/mute | 🟡 0.5.0 adds blend modes replace / add / multiply per strip (tested); the active action is evaluated on top of the strips like Blender. No tweak mode, no strip transitions |
| Graph editor (0.3.0): drag keys and Bezier handles, handle types, interpolation, extrapolation (constant/linear/cyclic) | ✅ 0.2.0 curves play back unchanged (tested) |
| 0.5.0 F-curve modifiers: Noise, Cycles, Generator, Stepped | ✅ tested |
| 0.5.0 dope sheet (list channels/keys, move keys) and motion paths | 🟡 through MCP/Python and a status line in the FX / Sim panel; no graphical dope-sheet editor |
| Drivers (0.3.0): Python expressions with transform / distance variables, on transforms and shape keys | ✅ |

## 8. Particles
| Feature | Status |
|---|---|
| Emitter (rate, lifetime, start/end, normal + object velocity, randomness, gravity, size over life, color, seed, emit from faces/verts/origin) | ✅ |
| Viewport preview while scrubbing | ✅ |
| Bake to animated mesh instances (exports to glTF/FBX) | ✅ |
| Hair, force fields, fluids | ✅ 0.5.0, see §18 (cloth and colliders: see §16) |

## 9. Objects, scene & outliner
| Feature | Status |
|---|---|
| Outliner: collections, hierarchy, visibility, move to collection | ✅ |
| Parenting (keeps world transform), bone parenting during evaluation | ✅ |
| Constraints: Copy Location / Rotation / Scale, Track To, Limit Location, IK | ✅ |
| Lights (point/sun/spot) and cameras, active camera | ✅ |
| Curves (Bezier with auto handles, bevel depth tube, extrude ribbon, fill) | ✅ point positions edited as numbers (no handle dragging) |
| Text objects (extruded) | 🟡 built-in 5×7 block font (A–Z, 0–9, punctuation); no TTF fonts |
| Convert curve/text → mesh | ✅ |
| 3D cursor (double-tap the ground) | ✅ |
| Empties | ✅ |
| 0.5.0 object types: metaballs, NURBS curves and surfaces, point clouds, lattices | ✅ tested; 🟡 they export as meshes, NURBS points are edited as numbers |
| Groups/instancing, library linking, scenes | ❌ |

## 10. Rendering & viewport
| Feature | Status |
|---|---|
| wgpu viewport (Metal on iOS): Solid (studio light), Material preview (scene lights, GGX), Flat | ✅ tested offscreen through Mesa lavapipe on Linux |
| Wireframe/X-ray overlays, grid/axes, light/camera/bone gizmos | ✅ |
| Offscreen PBR render to PNG from the camera or the viewport angle | ✅ CPU rasterizer (GGX + Lambert, textures, emission, tone mapping) |
| 0.3.0 CPU render: ray-traced shadows, ambient occlusion, 1–3× anti-aliasing (BVH) | ✅ tested |
| 0.3.0 path tracer ("Cycles-lite": GGX + Lambert, light sampling, emission, environment, Russian roulette) | ✅ tested; CPU only, slow at high sample counts |
| World: HDRI / panorama environment (strength, rotation, background) | ✅ 0.4.0: .hdr and .exr keep their full radiance (stored as RGBE in the project); PNG/JPG too. Tested |
| Viewport shadows | ✅ 0.4.0: one shadow map per light, up to 4 (suns orthographic, point/spot lights perspective toward the scene; a point light inside the scene's bounds casts none) |
| Viewport ambient occlusion | ✅ 0.4.0: SSAO from the depth buffer (16 samples, blurred) in Solid and Material shading, strength slider; screen-space only. Smoke-tested offscreen through lavapipe |
| Viewport colors | ✅ 0.4.0: Material shading tone-maps and sRGB-encodes like the renderer (0.3.0 showed linear values, so sides facing away from the light looked black) |
| 0.5.0 render passes / AOVs (combined, denoised, albedo, normal, depth, AO, emission, alpha, object IDs, mattes) + edge-aware denoiser | ✅ tested |
| 0.5.0 compositor: Render Layers, Image, Blur, Glare, Color Balance, Curves-lite, Exposure, Mix, Alpha Over, Denoise, Cryptomatte-lite, Viewer/Composite | 🟡 fixed node set, presets + MCP graph editing (no touch node canvas for it yet) |
| 0.5.0 volumes: smoke/fire volumes and homogeneous volumes inside meshes (path tracer) | ✅ tested |
| Real-time GI, screen-space reflections, EEVEE/Cycles proper, GPU path tracing | ❌ |

## 11. Import / export
| Format | Export | Import |
|---|---|---|
| glTF 2.0 / GLB (meshes, materials, embedded textures, skins, animations, morph targets, emissive strength) | ✅ loaded by the `gltf` crate and the Khronos glTF-Validator (no errors) | ✅ meshes, materials, textures, hierarchy; 0.4.0: skins → armatures with weights, node and joint animation → keys (linear, step, cubic spline), morph targets → shape keys. Round trip tested (same deformed geometry at several frames). A mesh parented under a joint doesn't follow the bone |
| FBX binary 7.4 (meshes, materials, embedded and side-by-side textures, skeleton, skin clusters, bind pose, animation curves) | ✅ parsed by Assimp and our own reader; 0.4.0 declares metres (UnitScaleFactor 100) and writes the cluster Transform the FBX SDK way. **Not tried in Roblox Studio** | ✅ 0.4.0: binary 7.x (32/64-bit records, compressed arrays) and ASCII 7.x: meshes, UVs, vertex colors, material slots, materials + textures, hierarchy with the full FBX transform, skeleton, skin weights, bind pose, first animation take (resampled per frame). Round trip tested, plus files re-written by Assimp. Cameras/lights → empties; blend shapes, extra UV sets and FBX 6 not supported |
| OBJ + MTL | ✅ | ✅ |
| .rblend (gzipped JSON project) | ✅ | ✅ autosaves every minute; 0.2.0–0.4.0 projects open unchanged (tested) |
| 0.5.0 USD `.usda` (hierarchy, meshes + UVs + per-material GeomSubsets, UsdPreviewSurface + textures, cameras, UsdLux lights, animation as time samples) | ✅ opened by Pixar's usd-core (pxr) in tests, topology checked. Not yet opened in Blender: the Blender 4.3 build in the test sandbox has no USD importer | 🟡 usda subset (no `.usdc`/`.usdz`, references, variants or UsdSkel) |
| 0.5.0 Blender `.blend` (2.80–4.x via SDNA, gzip/zstd; 5.x layout) | ❌ | 🟡 read-only: meshes, UVs, materials (Principled), packed textures, transforms, parenting, cameras, lights, empties. No modifiers, armatures, animation, curves, particles. Tested on files saved by Blender 4.3; the 5.x layout only on a synthetic file |

## 12. Roblox helpers
| Feature | Status |
|---|---|
| Stud units preset (1 stud = 0.28 m), exports converted to studs | ✅ |
| Triangle meter per mesh vs. the 20,000 limit + "Decimate to fit" | ✅ |
| Validation (tris, 2048-stud size, >4 influences, names, texture size, R15 completeness) | ✅ |
| Export for Roblox (FBX or GLB, written to Documents) | ✅ |
| R15 rig template | ✅ |
| LOD generation | ✅ |
| Export to Rustudio (0.4.0): one tap fixes a copy (triangles, texture size, names), writes one FBX/GLB in studs with rig, animation and textures, imports it with Rustudio's `import_asset`; retries, clear errors, Retry button; MCP `export_rustudio` | 🟡 tested end to end against a stand-in MCP server with Rustudio's tool names and schema (the file it receives re-imports at the right size with its skin). **Not tested against your Rustudio window**: it answered 401 during the build, and nothing was sent to your places |
| Send the active mesh to Roblox Studio / Rustudio via a remote MCP server | 🟡 same pipeline for one mesh; EditableMesh Luau fallback for bridges that only run code (up to 5,000 triangles) |

## 13. Scripting & AI
| Feature | Status |
|---|---|
| Embedded Python (RustPython 0.4 + frozen stdlib) with a bpy-like `rb` module | ✅ |
| 0.5.0 `bpy` compatibility subset + `mathutils` + `bmesh` (simple Blender scripts) | 🟡 subset: data/context/common ops/objects/meshes/materials; no `bpy.types` subclassing, add-ons or UI (tested with a typical scene-building script) |
| Script editor, Run, output, console with persistent session, examples | ✅ |
| MCP server (Streamable HTTP JSON-RPC, optional bearer token, 85 tools in 0.5.0 incl. run_python, screenshot, export_rustudio, connected_ais; resource rustblender://connected-ais) | ✅ tested with our own client and raw JSON-RPC |
| Connected AIs (0.4.0): list in Settings › MCP (name/version the client sends, cloud or local network, HTTP/SSE, connected / last seen, tool calls) + 🤖 badge in the top bar; the relay pushes cloud clients | ✅ tested on the LAN server and through the relay (official Python client over HTTP and SSE, our own client). Labels come from the name each client sends; unknown clients show their raw name |
| Cloud link (0.2.0): Connect to cloud toggle, one public HTTPS MCP link via the relay (Streamable HTTP + legacy SSE), Copy link, QR code, per-AI steps, auto-reconnect | ✅ tested end to end on Linux: the desktop app and `rb-cli` connected to the deployed relay, official Python `mcp` client ran tools/list, create_primitive and screenshot over both transports. Not yet run on a phone |
| MCP client page (add remote servers with URL + token, test, tools offered to AI chat) | ✅ tested against our own server |
| AI chat with tool calling (OpenAI-compatible: OpenRouter, Groq, …) | 🟡 code done, not run against a live provider (needs your key) |

## 14. App / platform
| Feature | Status |
|---|---|
| Undo / redo (snapshot history, 48 steps) | ✅ |
| Files app integration (UIFileSharingEnabled + LSSupportsOpeningDocumentsInPlace, .rblend document type) | 🟡 files are shared through the app's Documents folder; no in-app system file picker |
| Touch UI: 1-finger orbit or tool, 2-finger pinch zoom + pan, big buttons, collapsible panels, portrait (bottom sheet) and landscape (side panel) | 🟡 untested on device |
| Soft keyboard on iOS (hidden UITextView bridge) | 🟡 untested on device |
| Safe-area insets (notch / home bar) | 🟡 untested on device |

## 15. Geometry nodes (0.3.0)
| Feature | Status |
|---|---|
| Geometry Nodes modifier, edited on the touch node canvas or via MCP `geometry_nodes` | ✅ |
| Nodes: mesh primitives (cube, UV/ico sphere, cylinder, cone, grid, line), Transform, Set Position, Join Geometry, Distribute Points on Faces, Instance on Points, Realize Instances, Mesh to Points, Subdivide, Subdivision Surface, Extrude Mesh, Merge by Distance, Math, Vector Math, Random Value, Position, Normal, Index, Value, Vector, Combine/Separate XYZ | ✅ fields evaluated per element (tested) |
| 0.5.0 nodes: curves (Curve Line/Circle, Resample, Curve to Mesh, Mesh to Curve, Fill Curve), Mesh Boolean, volumes (Mesh/Points to Volume, Volume to Mesh, Voxel Remesh), Delete/Separate Geometry, Switch, Compare, Boolean Math, Map Range, Noise/Voronoi Texture, Raycast, Geometry Proximity, Sample Index, Capture/Store/Named Attribute, Scene Time | ✅ tested |
| 0.5.0 repeat zones, simulation zones, node groups | ✅ tested (via MCP `geometry_nodes`); 🟡 zone bodies and group contents are set through MCP/Python, not on the touch canvas |
| Attributes panel, hair-curve nodes, volume grids beyond SDF | ❌ |

## 16. Physics (0.3.0)
| Feature | Status |
|---|---|
| Rigid bodies: active/passive/animated, box/sphere/convex hull/mesh shapes, mass, friction, restitution, damping | ✅ tested (falling, bouncing, stacking, slopes, piles) |
| Cloth (mass-spring/PBD, pinning, colliders) | ✅ tested |
| Soft body (lite: springs + shape goal + pressure) | ✅ tested |
| Colliders (mesh/box/sphere/convex, thickness, friction) | ✅ |
| Point caches played on the timeline, bake rigid bodies to keyframes | ✅ |
| Fluids, smoke, force fields, rigid-body constraints | ✅ 0.5.0, see §18 |

## 17. Grease pencil (0.3.0)
| Feature | Status |
|---|---|
| Draw 3D strokes (finger/Apple Pencil pressure), layers, colors, thickness, fills, per-frame drawings | ✅ (drawing gesture untested on device) |
| Strokes in viewport, renders and export (converted to tube meshes) | ✅ tested |
| Grease pencil modifiers, sculpt/edit stroke points, 2D animation onion skin | ❌ |

## 18. Simulation (0.5.0)
| Feature | Status |
|---|---|
| Smoke & fire: stable-fluids grid (buoyancy, vorticity, fuel → flame/heat/smoke, dissolve), rendered as a volume | ✅ tested (rises, renders); 🟡 CPU only, coarse grids; cache not saved in the project |
| Liquid: FLIP/PIC on a MAC grid with obstacles and force fields, surfaced per frame to a mesh sequence, OBJ sequence export | ✅ tested (falls, spreads); 🟡 surfacing is coarse at low resolution, volume conserved within ~35% |
| Hair / fur: guides, children (clump, roughness), comb, strand dynamics (gravity, fields, emitter collision), render/export as tubes, convert to mesh | ✅ tested; 🟡 3-sided tubes, no strand shading, comb is a single directional brush |
| Force fields: wind, vortex, turbulence, force, drag (particles, hair, smoke, liquid) | ✅ tested |
| Rigid-body constraints: fixed, point, hinge, breaking threshold | ✅ tested |
| Dynamic paint | 🟡 lite: vertex colors + wet map from brush objects |
| Ocean modifier (Tessendorf FFT, choppy waves, seamless tiling) | ✅ tested |

## Not started (Blender areas)
The Video Sequencer, motion tracking, add-ons, hair/curves sculpting, retopology tools, Grease Pencil modifiers, EEVEE.
