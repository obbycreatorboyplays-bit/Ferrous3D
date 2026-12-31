use rb_core::commands::Doc;
use serde_json::json;

#[test]
fn server_client_round_trip() {
    let tools = rb_mcp::tool_defs_from_specs(rb_core::commands::tool_specs());
    let srv = rb_mcp::McpServer::start(0, tools, None).unwrap();
    let url = format!("http://127.0.0.1:{}/mcp", srv.port);
    let h = std::thread::spawn(move || {
        let mut c = rb_mcp::McpClient::new(&url, "");
        let info = c.initialize().unwrap();
        assert_eq!(info["serverInfo"]["name"], "rust-blender");
        let tools = c.list_tools().unwrap();
        assert!(tools.iter().any(|t| t.name == "create_primitive"));
        let (txt, err) = c.call_tool("create_primitive", json!({"type": "cylinder", "name": "Pipe"})).unwrap();
        assert!(!err, "{txt}");
        let (txt, _) = c.call_tool("list_objects", json!({})).unwrap();
        assert!(txt.contains("Pipe"));
        let (txt, err) = c.call_tool("transform", json!({"name": "Missing"})).unwrap();
        assert!(err && txt.contains("no object"));
        // raw JSON-RPC errors
        let resp = ureq::post(&url).set("Content-Type", "application/json").send_string(r#"{"jsonrpc":"2.0","id":9,"method":"bogus"}"#).unwrap();
        let v: serde_json::Value = serde_json::from_str(&resp.into_string().unwrap()).unwrap();
        assert_eq!(v["error"]["code"], -32601);
        let resp = ureq::post(&url).set("Content-Type", "application/json").send_string(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"}]"#).unwrap();
        let v: serde_json::Value = serde_json::from_str(&resp.into_string().unwrap()).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
    });
    let mut doc = Doc::new(std::env::temp_dir());
    let t0 = std::time::Instant::now();
    while !h.is_finished() && t0.elapsed().as_secs() < 30 {
        srv.pump(|n, a| rb_core::commands::execute(&mut doc, n, a));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    h.join().unwrap();
    assert!(doc.scene.by_name("Pipe").is_some());
}

#[test]
fn token_required_and_tool_choice() {
    let srv = rb_mcp::McpServer::start(0, vec![], Some("tok".into())).unwrap();
    let url = format!("http://127.0.0.1:{}/mcp", srv.port);
    assert!(rb_mcp::McpClient::new(&url, "bad").initialize().is_err());
    assert!(rb_mcp::McpClient::new(&url, "tok").initialize().is_ok());
    let tools = vec![
        rb_mcp::ToolDef { name: "run_luau".into(), description: "run code".into(), schema: json!({}) },
        rb_mcp::ToolDef { name: "insert_mesh".into(), description: "Insert a mesh (FBX) into the place".into(), schema: json!({}) },
    ];
    assert_eq!(rb_mcp::find_mesh_insert_tool(&tools).unwrap().name, "insert_mesh");
    assert!(rb_mcp::find_mesh_insert_tool(&tools[..1]).is_none());
    assert_eq!(rb_mcp::truncate("héllo", 2), "h…");
}

// ---------------- 0.4.0 ----------------

fn pump_until(srv: &rb_mcp::McpServer, h: &std::thread::JoinHandle<()>, mut exec: impl FnMut(&str, &serde_json::Value) -> Result<serde_json::Value, String>) {
    let t0 = std::time::Instant::now();
    while !h.is_finished() && t0.elapsed().as_secs() < 60 {
        srv.pump(&mut exec);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn lan_server_lists_connected_ais() {
    let tools = rb_mcp::tool_defs_from_specs(rb_core::commands::tool_specs());
    assert!(tools.iter().any(|t| t.name == "connected_ais") && tools.iter().any(|t| t.name == "export_rustudio"));
    let srv = rb_mcp::McpServer::start(0, tools, None).unwrap();
    let url = format!("http://127.0.0.1:{}/mcp", srv.port);
    let h = std::thread::spawn(move || {
        let mut c = rb_mcp::McpClient::new(&url, "");
        let info = c.initialize().unwrap();
        assert!(info["capabilities"]["resources"].is_object());
        c.call_tool("list_objects", json!({})).unwrap();
        let (txt, err) = c.call_tool("connected_ais", json!({})).unwrap();
        assert!(!err, "{txt}");
        let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
        // other tests in this binary run their own MCP clients ("Rust Blender" too) at the same time,
        // so pick ours: the one whose latest tool call is this connected_ais call
        let me = v["clients"].as_array().unwrap().iter().find(|x| x["label"] == "Rust Blender" && x["last_tool"] == "connected_ais").cloned().expect("our own client is listed");
        assert_eq!(me["via"], "lan");
        assert_eq!(me["transport"], "http");
        assert!(me["calls"].as_u64().unwrap() >= 1, "{me}");
        assert_eq!(me["version"], env!("CARGO_PKG_VERSION"));
        // resource form
        let r = ureq::post(&url).set("Content-Type", "application/json").send_string(r#"{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"rustblender://connected-ais"}}"#).unwrap();
        let v: serde_json::Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        assert!(v["result"]["contents"][0]["text"].as_str().unwrap().contains("Rust Blender"));
    });
    let mut doc = Doc::new(std::env::temp_dir());
    pump_until(&srv, &h, |n, a| rb_core::commands::execute(&mut doc, n, a));
    h.join().unwrap();
    // the same list through rb-core (Python rb.call / AI chat)
    let v = rb_core::commands::execute(&mut doc, "connected_ais", &json!({})).unwrap();
    assert!(v["count"].as_u64().unwrap() >= 1);
}

/// A stand-in for a Rustudio window: same tool names and schema as Rustudio's MCP server.
fn fake_rustudio(token: Option<&str>) -> rb_mcp::McpServer {
    let tools = vec![
        rb_mcp::ToolDef { name: "insert_model".into(), description: "[edit] Inserts the instances of a .rbxm / .rbxmx file under `parent` (default Workspace).".into(), schema: json!({"type": "object", "properties": {"file": {"type": "string"}, "parent": {"type": "string"}}, "required": ["file"]}) },
        rb_mcp::ToolDef { name: "upload_asset".into(), description: "Uploads an asset file to Roblox (.fbx, .obj, .glb models)".into(), schema: json!({"type": "object", "properties": {"file": {"type": "string"}}}) },
        rb_mcp::ToolDef { name: "import_asset".into(), description: "Imports a local model (.fbx, .obj, .gltf, .glb, .mesh) … Give `file`, or `data` with `name`".into(), schema: json!({"type": "object", "properties": {"file": {"type": "string"}, "data": {"type": "string"}, "name": {"type": "string"}, "parent": {"type": "string"}}, "required": []}) },
        rb_mcp::ToolDef { name: "run_luau".into(), description: "Runs Luau".into(), schema: json!({"type": "object", "properties": {"code": {"type": "string"}}, "required": ["code"]}) },
    ];
    rb_mcp::McpServer::start(0, tools, token.map(|t| t.to_string())).unwrap()
}

#[test]
fn export_and_send_to_rustudio_with_retry_and_clear_errors() {
    // the package Rust Blender makes
    let mut doc = Doc::new(std::env::temp_dir().join("rb040mcp"));
    let _ = std::fs::create_dir_all(&doc.docs_dir);
    let pkg = rb_core::roblox::export_rustudio(&doc.scene, &rb_core::roblox::RustudioOpts { name: "Crate".into(), ..Default::default() }).unwrap();
    assert!(pkg.report.ok && pkg.file_name == "Crate.fbx");
    let srv = fake_rustudio(None);
    let server = rb_mcp::RemoteServer { name: "Rustudio".into(), url: format!("http://127.0.0.1:{}/mcp", srv.port), token: String::new(), enabled: true };
    let bytes = pkg.bytes.clone();
    let s2 = server.clone();
    let h = std::thread::spawn(move || {
        let mut log = vec![];
        let r = rb_mcp::rustudio::send_file(&s2, "Crate.fbx", &bytes, None, &mut |l| log.push(l)).expect("sent");
        assert_eq!(r.tool, "import_asset");
        assert!(r.message.contains("Workspace.Crate"), "{}", r.message);
    });
    let mut got = None;
    pump_until(&srv, &h, |n, a| {
        assert_eq!(n, "import_asset", "never insert_model (rbxm only) or upload_asset (publishes)");
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.decode(a["data"].as_str().unwrap()).unwrap();
        got = Some((a["name"].as_str().unwrap().to_string(), data));
        Ok(json!({"inserted": [{"path": "Workspace.Crate", "id": "#1"}]}))
    });
    h.join().unwrap();
    let (name, data) = got.expect("import_asset was called");
    assert_eq!(name, "Crate.fbx");
    let mut sc = rb_core::scene::Scene::default();
    sc.objects.clear();
    rb_core::io_fbx_import::import(&mut sc, &data, "x", None).expect("Rustudio gets a valid FBX");
    let _ = &mut doc;

    // wrong token -> a clear message
    let locked = fake_rustudio(Some("secret"));
    let bad = rb_mcp::RemoteServer { name: "Rustudio".into(), url: format!("http://127.0.0.1:{}/mcp", locked.port), token: "nope".into(), enabled: true };
    let e = rb_mcp::rustudio::send_file(&bad, "Crate.fbx", &pkg.bytes, None, &mut |_| {}).unwrap_err();
    assert!(e.contains("refused the token"), "{e}");

    // nothing listening -> retried, then "open Rustudio"
    let port = { std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() };
    let gone = rb_mcp::RemoteServer { name: "Rustudio".into(), url: format!("http://127.0.0.1:{port}/mcp"), token: String::new(), enabled: true };
    let mut log = vec![];
    let e = rb_mcp::rustudio::send_file(&gone, "Crate.fbx", &pkg.bytes, None, &mut |l| log.push(l)).unwrap_err();
    assert!(e.contains("Couldn't reach Rustudio") && e.contains("Retry"), "{e}");
    assert!(log.iter().filter(|l| l.contains("retrying")).count() >= 2, "{log:?}");

    // server choice and tool choice
    let servers = vec![rb_mcp::RemoteServer { name: "Other".into(), url: "https://x".into(), token: String::new(), enabled: true }, server.clone()];
    assert_eq!(rb_mcp::rustudio::choose_server(&servers, None).unwrap().name, "Rustudio");
    let tools = vec![
        rb_mcp::ToolDef { name: "insert_model".into(), description: "Inserts a .rbxm model".into(), schema: json!({}) },
        rb_mcp::ToolDef { name: "upload_asset".into(), description: "Uploads an fbx/glb model to Roblox".into(), schema: json!({}) },
    ];
    assert!(rb_mcp::find_mesh_insert_tool(&tools).is_none());
}
