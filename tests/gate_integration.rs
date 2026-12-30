//! End-to-end tests covering MCP stdio (2025 handshake + 2026 stateless), physics gates,
//! auto-repair verification, mesh preflight (binary/ASCII STL & OBJ), safety limits, and sandboxing.

use physgate::adapters::AdapterConfig;
use physgate::config::config_snippet;
use physgate::contract::GateVerdict;
use physgate::mesh::{MeshCheckOptions, audit_mesh, evaluate_mesh_gate, parse_obj, parse_stl};
use physgate::sandbox::PathSandbox;
use physgate::tools::{GateContext, dispatch_tool};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn example_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn make_ctx() -> GateContext {
    GateContext {
        sandbox: PathSandbox::new(&[example_root()]).expect("sandbox"),
        adapters: AdapterConfig::default(),
    }
}

#[test]
fn mcp_stdio_handles_legacy_2025_and_stateless_2026_protocols() {
    let bin = env!("CARGO_BIN_EXE_physgate");
    let mut child = Command::new(bin)
        .args(["mcp", "--allow-root", example_root().to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn physgate mcp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let requests = [
        // 1. Legacy 2025-11-25 initialize handshake
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "test", "version": "1.0" } }
        }),
        // 2. Notification (must emit NO response!)
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        // 3. Modern 2026-07-28 server/discover
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "server/discover",
            "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } }
        }),
        // 4. tools/list
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {} }),
        // 5. Real gate_print_toolpath BLOCK on 16-layer concrete wall
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "gate_print_toolpath",
                "arguments": { "path": "examples/concrete_wall.gcode", "material": "concrete-wolfs2018" }
            }
        }),
        // 6. Real repair_gcode_dwells -> PASS after independent re-parse
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "repair_gcode_dwells",
                "arguments": {
                    "path": "examples/concrete_wall.gcode",
                    "material": "concrete-wolfs2018",
                    "dwell_strategy": "adaptive",
                    "max_dwell_s": 600.0
                }
            }
        }),
        // 7. Sandbox path traversal attempt must return isError=true
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "gate_mesh",
                "arguments": { "path": "../../secret.stl" }
            }
        }),
    ];

    for req in &requests {
        writeln!(stdin, "{req}").unwrap();
    }
    stdin.flush().unwrap();
    drop(stdin);

    let mut responses = Vec::new();
    let mut line = String::new();
    while stdout.read_line(&mut line).unwrap() > 0 {
        let v: Value = serde_json::from_str(line.trim()).expect("valid JSON-RPC line");
        responses.push(v);
        line.clear();
    }
    assert!(child.wait().unwrap().success());
    assert_eq!(responses.len(), 6, "notification must not emit a response");

    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(responses[1]["result"]["protocolVersion"], "2026-07-28");
    let tools = responses[2]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 8);

    // Check BLOCK verdict on unfixed wall.
    assert_eq!(responses[3]["result"]["isError"], false);
    assert_eq!(
        responses[3]["result"]["structuredContent"]["verdict"],
        "block"
    );
    assert_eq!(
        responses[3]["result"]["structuredContent"]["certified_for_hardware"],
        false
    );

    // Check PASS verdict after adaptive dwell repair and re-verification.
    let repair = &responses[4]["result"]["structuredContent"];
    assert_eq!(repair["verdict"], "pass");
    assert_eq!(repair["metrics"]["reverified"], true);
    assert_eq!(repair["metrics"]["dwell_insertions"], 2);
    assert!(repair["metrics"]["after_governing_sf"].as_f64().unwrap() >= 1.50);

    // Check path traversal rejected cleanly.
    assert_eq!(responses[5]["result"]["isError"], true);
}

#[test]
fn mesh_preflight_catches_open_box_closed_cube_and_binary_stl() {
    let open_stl = std::fs::read(example_root().join("examples/open_box.stl")).unwrap();
    let open_mesh = parse_stl(&open_stl).unwrap();
    let open_audit = audit_mesh(&open_mesh, 45.0);
    assert!(!open_audit.watertight);
    assert_eq!(open_audit.boundary_edges, 4);
    let open_gate = evaluate_mesh_gate("open_box.stl", &open_mesh, MeshCheckOptions::default());
    assert_eq!(open_gate.verdict, GateVerdict::Block);

    // Closed outward-oriented 10x10x10 cube as binary STL.
    let tris: [[[f32; 3]; 3]; 12] = [
        // Bottom (z=0, normal -z)
        [[0.0, 0.0, 0.0], [10.0, 10.0, 0.0], [10.0, 0.0, 0.0]],
        [[0.0, 0.0, 0.0], [0.0, 10.0, 0.0], [10.0, 10.0, 0.0]],
        // Top (z=10, normal +z)
        [[0.0, 0.0, 10.0], [10.0, 0.0, 10.0], [10.0, 10.0, 10.0]],
        [[0.0, 0.0, 10.0], [10.0, 10.0, 10.0], [0.0, 10.0, 10.0]],
        // Front (y=0, normal -y)
        [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 0.0, 10.0]],
        [[0.0, 0.0, 0.0], [10.0, 0.0, 10.0], [0.0, 0.0, 10.0]],
        // Right (x=10, normal +x)
        [[10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [10.0, 10.0, 10.0]],
        [[10.0, 0.0, 0.0], [10.0, 10.0, 10.0], [10.0, 0.0, 10.0]],
        // Back (y=10, normal +y)
        [[10.0, 10.0, 0.0], [0.0, 10.0, 0.0], [0.0, 10.0, 10.0]],
        [[10.0, 10.0, 0.0], [0.0, 10.0, 10.0], [10.0, 10.0, 10.0]],
        // Left (x=0, normal -x)
        [[0.0, 10.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 10.0]],
        [[0.0, 10.0, 0.0], [0.0, 0.0, 10.0], [0.0, 10.0, 10.0]],
    ];
    let mut bin = vec![0u8; 80];
    bin.extend_from_slice(&(tris.len() as u32).to_le_bytes());
    for tri in &tris {
        bin.extend_from_slice(&[0u8; 12]); // normal
        for pt in tri {
            for c in pt {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        bin.extend_from_slice(&[0u8; 2]); // attr byte count
    }
    let closed = parse_stl(&bin).unwrap();
    let audit = audit_mesh(&closed, 45.0);
    assert!(audit.watertight);
    assert!((audit.signed_volume - 1000.0).abs() < 1.0e-4);
    assert!((audit.surface_area - 600.0).abs() < 1.0e-4);
    assert_eq!(
        evaluate_mesh_gate("cube.stl", &closed, MeshCheckOptions::default()).verdict,
        GateVerdict::Pass
    );

    // OBJ with inverted quad should fail volume sign or winding check.
    let obj = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
f 1 2 3 4
";
    let obj_mesh = parse_obj(obj).unwrap();
    assert_eq!(obj_mesh.faces.len(), 2);
    assert!(!audit_mesh(&obj_mesh, 45.0).watertight);
}

#[test]
fn thermal_2d_gate_envelope_and_optional_backends_are_honest() {
    let ctx = make_ctx();
    let res = dispatch_tool(
        &ctx,
        "gate_print_toolpath",
        &json!({
            "path": "examples/cf_abs_box.gcode",
            "material": "cf-abs-baam",
            "envelope_mm": [150.0, 150.0, 200.0],
        }),
    )
    .unwrap();
    assert_eq!(res.verdict, GateVerdict::Block);
    assert!(
        res.findings
            .iter()
            .any(|f| f.code == "exceeds_work_envelope")
    );
    assert!(res.findings.iter().any(|f| f.code == "thermal_slump_risk"));
    assert!(
        res.metrics["thermal"]["max_core_observed_c"]
            .as_f64()
            .unwrap()
            > 225.0
    );

    // Optional backend call reports Unavailable honestly when missing.
    let missing_ctx = GateContext {
        sandbox: PathSandbox::new(&[example_root()]).unwrap(),
        adapters: AdapterConfig {
            varjam_bin: Some(PathBuf::from("nonexistent_varjam_cli_xyz")),
            xvarna_bin: Some(PathBuf::from("nonexistent_xvarna_cli_xyz")),
            compas_forge_bin: Some(PathBuf::from("nonexistent_compas_forge_xyz")),
        },
    };
    let solar = dispatch_tool(
        &missing_ctx,
        "gate_solar_exposure",
        &json!({ "obj_path": "examples/open_box.stl", "mode": "daylight-factor" }),
    )
    .unwrap();
    assert_eq!(solar.verdict, GateVerdict::Unavailable);

    let motion = dispatch_tool(&missing_ctx, "gate_motion_clearance", &json!({})).unwrap();
    assert_eq!(motion.verdict, GateVerdict::Unavailable);

    // Config snippets produce valid JSON for every supported client.
    for client in ["claude", "cursor", "vscode", "windsurf", "gemini", "codex"] {
        let s = config_snippet(client, "physgate", ".").unwrap();
        assert!(s.is_object());
    }
    assert!(config_snippet("unknown-editor", "physgate", ".").is_err());
}

#[test]
fn mesh_blocks_inverted_normals_and_nan_coordinates() {
    let inverted_json = json!({
        "vertices": [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0]
        ],
        "faces": [
            // Deliberately inward-wound closed tetrahedron (negative signed volume).
            [0, 1, 2],
            [0, 2, 3],
            [0, 3, 1],
            [1, 3, 2]
        ]
    });
    let inv_mesh = physgate::mesh::parse_json_mesh(&inverted_json.to_string()).unwrap();
    let res_inv = evaluate_mesh_gate("inverted.json", &inv_mesh, MeshCheckOptions::default());
    assert_eq!(res_inv.verdict, GateVerdict::Block);
    assert!(
        res_inv
            .findings
            .iter()
            .any(|f| f.code == "inverted_normals")
    );

    let nan_mesh = physgate::mesh::TriMesh {
        vertices: vec![[0.0, 0.0, 0.0], [1.0, f64::NAN, 0.0], [0.0, 1.0, 0.0]],
        faces: vec![[0, 1, 2]],
    };
    let res_nan = evaluate_mesh_gate("nan.json", &nan_mesh, MeshCheckOptions::default());
    assert_eq!(res_nan.verdict, GateVerdict::Block);
    assert!(
        res_nan
            .findings
            .iter()
            .any(|f| f.code == "non_finite_coordinates")
    );
}

#[test]
fn sandbox_overwrite_protection_calibrate_and_html_report() {
    let tmp = std::env::temp_dir().join(format!("physgate_test_{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let csv_path = tmp.join("uct.csv");
    std::fs::write(
        &csv_path,
        "age_s,e_kpa,c_kpa\n0,80,2.5\n300,86,2.8\n600,92,3.1\n",
    )
    .unwrap();

    let ctx = GateContext {
        sandbox: PathSandbox::new(&[tmp.clone(), example_root()]).unwrap(),
        adapters: AdapterConfig::default(),
    };
    let out_toml = tmp.join("custom_mix.toml");
    let cal1 = dispatch_tool(
        &ctx,
        "calibrate_material",
        &json!({
            "mode": "buildability",
            "csv_path": csv_path.display().to_string(),
            "base_material": "clay-extrusion",
            "output_path": out_toml.display().to_string(),
        }),
    )
    .unwrap();
    assert_eq!(cal1.verdict, GateVerdict::Pass);

    // Second write without overwrite=true must be rejected.
    let cal_dup = dispatch_tool(
        &ctx,
        "calibrate_material",
        &json!({
            "mode": "buildability",
            "csv_path": csv_path.display().to_string(),
            "base_material": "clay-extrusion",
            "output_path": out_toml.display().to_string(),
        }),
    );
    assert!(cal_dup.is_err());

    // Offline HTML/SVG report check.
    let html_path = tmp.join("cf_abs.html");
    let rep = dispatch_tool(
        &ctx,
        "render_gate_report",
        &json!({
            "path": example_root().join("examples/cf_abs_box.gcode").display().to_string(),
            "material": "cf-abs-baam",
            "output_path": html_path.display().to_string(),
        }),
    )
    .unwrap();
    assert_eq!(rep.verdict, GateVerdict::Block);
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("<svg") && html.contains("Core T") && html.contains("Surface T"));
    assert!(!html.contains("http://") && !html.contains("https://"));

    // CLI exit codes: open_box.stl blocks (exit 1), --allow-open --allow-warn passes (exit 0).
    let bin = env!("CARGO_BIN_EXE_physgate");
    let code_block = Command::new(bin)
        .args([
            "check-mesh",
            "examples/open_box.stl",
            "--allow-root",
            example_root().to_str().unwrap(),
        ])
        .current_dir(example_root())
        .output()
        .unwrap();
    assert_eq!(code_block.status.code(), Some(1));

    let code_warn_ok = Command::new(bin)
        .args([
            "check-mesh",
            "examples/open_box.stl",
            "--allow-open",
            "--allow-warn",
            "--allow-root",
            example_root().to_str().unwrap(),
        ])
        .current_dir(example_root())
        .output()
        .unwrap();
    assert_eq!(code_warn_ok.status.code(), Some(0));

    let _ = std::fs::remove_dir_all(&tmp);
}
