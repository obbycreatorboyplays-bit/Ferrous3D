//! 0.4.0 commands: `export_rustudio` and `connected_ais`.
use crate::commands::{b, i, s, Doc, ToolSpec};
use serde_json::{json, Value};
use std::sync::OnceLock;

/// Set by the MCP layer: returns the AI clients connected right now (LAN server + cloud link).
pub static CLIENTS_HOOK: OnceLock<fn() -> Value> = OnceLock::new();

pub fn specs() -> Vec<ToolSpec> {
    let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    vec![
        ToolSpec {
            name: "export_rustudio",
            description: "One step to Rustudio / Roblox Studio: validates and fixes a copy of the scene (decimates meshes over 20,000 triangles, shrinks textures over 1024 px, makes names Roblox keeps), then writes ONE self-contained file in studs, Y-up: FBX (default; skeleton, skin weights, R15 bones, animation and embedded textures) or GLB (metres, Rustudio converts at 1 stud = 0.28 m). The file is what Rustudio's import_asset tool takes: call it with {\"name\": <file>, \"data\": <base64>} (ask for data with include_data=true; at most 20 MiB). In the Rust Blender app, send:\"<remote MCP server name>\" sends it to that Rustudio window itself (with retries), and upload:true puts it on the cloud relay for 15 minutes and returns an https URL (e.g. for Rustudio's upload_asset).",
            schema: obj(json!({
                "name": {"type": "string", "description": "File name without extension (default: the active object's name)"},
                "format": {"type": "string", "enum": ["fbx", "glb"]},
                "selected_only": {"type": "boolean", "description": "Only the selection (default false: everything visible)"},
                "fix": {"type": "boolean", "description": "Apply the fixes (default true); false only reports"},
                "max_tris": {"type": "integer", "description": "Triangle limit per mesh (default 20000)"},
                "path": {"type": "string", "description": "Also save to this path in Documents (default <name>_rustudio.<ext>)"},
                "include_data": {"type": "boolean", "description": "Return the file as base64 in `data` (default false)"},
                "send": {"type": "string", "description": "App only: name of a remote MCP server (your Rustudio window) to import it into"},
                "upload": {"type": "boolean", "description": "App only: upload to the cloud relay and return a temporary https URL"}
            }), &[]),
        },
        ToolSpec {
            name: "connected_ais",
            description: "Which AI clients are connected to this Rust Blender right now: through the cloud link (ChatGPT, Claude, Gemini, Grok, Hark, …) and the local-network MCP server, with client name/version, transport (http or sse), when each connected, last activity and number of tool calls.",
            schema: obj(json!({}), &[]),
        },
    ]
}

pub fn cmd(doc: &mut Doc, cmd: &str, a: &Value) -> Result<Value, String> {
    match cmd {
        "connected_ais" => Ok(match CLIENTS_HOOK.get() {
            Some(f) => f(),
            None => json!({"clients": [], "note": "no MCP server or cloud link is running in this process"}),
        }),
        "export_rustudio" => export_rustudio(doc, a),
        _ => Err(format!("unknown command {cmd}")),
    }
}

fn export_rustudio(doc: &mut Doc, a: &Value) -> Result<Value, String> {
    use crate::roblox::{RobloxFormat, RustudioOpts};
    let name = s(a, "name").map(|x| x.to_string()).or_else(|| doc.scene.active_object().map(|o| o.name.clone())).unwrap_or_else(|| "RustBlender".into());
    let format = if s(a, "format") == Some("glb") { RobloxFormat::Glb } else { RobloxFormat::Fbx };
    let o = RustudioOpts {
        selected_only: b(a, "selected_only").unwrap_or(false),
        format,
        max_tris: i(a, "max_tris").map(|x| x.clamp(100, 200_000) as usize).unwrap_or(crate::roblox::MAX_TRIS_PER_MESH),
        fix: b(a, "fix").unwrap_or(true),
        name: name.clone(),
        ..Default::default()
    };
    let pkg = crate::roblox::export_rustudio(&doc.scene, &o).map_err(|e| e.to_string())?;
    if !pkg.report.ok || pkg.bytes.is_empty() {
        return Err(format!("not exported: {}", pkg.report.errors.join("; ")));
    }
    let path = doc.resolve(s(a, "path").map(|x| x.to_string()).unwrap_or_else(|| {
        let (stem, ext) = pkg.file_name.rsplit_once('.').unwrap_or((&pkg.file_name, "fbx"));
        format!("{stem}_rustudio.{ext}")
    }).as_str());
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&path, &pkg.bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = json!({
        "file": pkg.file_name,
        "path": path.display().to_string(),
        "bytes": pkg.bytes.len(),
        "format": pkg.format,
        "units": "studs, Y-up",
        "size_studs": pkg.size_studs,
        "rigged": pkg.rigged,
        "animated": pkg.animated,
        "fixes": pkg.fixes,
        "warnings": pkg.report.warnings,
        "meshes": pkg.report.meshes,
        "rustudio_call": {"tool": "import_asset", "arguments": {"name": pkg.file_name, "data": if b(a, "include_data").unwrap_or(false) { "<the data field below>" } else { "<base64 of the file: call export_rustudio with include_data=true>" }}},
    });
    if b(a, "include_data").unwrap_or(false) {
        use base64::Engine;
        out["data"] = json!(base64::engine::general_purpose::STANDARD.encode(&pkg.bytes));
    }
    Ok(out)
}
