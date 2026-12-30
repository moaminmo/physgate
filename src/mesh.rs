//! Pure-Rust mesh preflight diagnostics (`STL` binary/ASCII, `OBJ`, and JSON vertices/faces).
//!
//! Checks non-finite coordinates, degenerate/duplicate triangles, open boundaries, non-manifold
//! edges, inconsistent triangle winding, Kahan-summed signed volume, surface area, overhang
//! angle fraction, and optional build-volume fit.

use crate::contract::{GateFinding, GateResult, GateVerdict, Severity};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Parsed triangle mesh in input units (typically millimetres for STL/3D printing).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TriMesh {
    /// Vertex positions `[x, y, z]`.
    pub vertices: Vec<[f64; 3]>,
    /// Zero-based triangle indices.
    pub faces: Vec<[usize; 3]>,
}

/// Quantitative summary produced by [`audit_mesh`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MeshAudit {
    /// Number of unique/indexed vertices.
    pub vertex_count: usize,
    /// Number of triangles.
    pub face_count: usize,
    /// Triangles containing NaN or infinite coordinates.
    pub non_finite_faces: usize,
    /// Triangles with near-zero area or repeated vertices.
    pub degenerate_faces: usize,
    /// Triangles sharing the same unordered vertex triple.
    pub duplicate_faces: usize,
    /// Undirected edges incident to exactly 1 triangle (holes/open shells).
    pub boundary_edges: usize,
    /// Undirected edges incident to 3 or more triangles.
    pub non_manifold_edges: usize,
    /// Interior 2-manifold edges where both incident triangles traverse the edge in the same direction.
    pub winding_conflicts: usize,
    /// True when no boundary, non-manifold, or winding defects exist.
    pub watertight: bool,
    /// Bounding box minimum `[x, y, z]`.
    pub bbox_min: [f64; 3],
    /// Bounding box maximum `[x, y, z]`.
    pub bbox_max: [f64; 3],
    /// Bounding box extents `[dx, dy, dz]`.
    pub bbox_size: [f64; 3],
    /// Compensated signed volume (positive for outward-oriented closed meshes).
    pub signed_volume: f64,
    /// Total triangle surface area.
    pub surface_area: f64,
    /// Fraction of non-bottom surface area overhanging steeper than `overhang_deg` from vertical.
    pub overhang_area_fraction: f64,
    /// Up to 5 sample boundary/non-manifold/winding witness coordinates.
    pub defect_witnesses: Vec<[f64; 3]>,
}

/// Options controlling mesh gate thresholds.
#[derive(Clone, Copy, Debug)]
pub struct MeshCheckOptions {
    /// Print-volume limit `[x, y, z]` in mesh units (for example mm).
    pub build_volume: Option<[f64; 3]>,
    /// Overhang threshold angle in degrees measured from vertical (default `45.0`).
    pub overhang_deg: f64,
    /// Treat open boundaries or non-manifold edges as blocking errors (default `true`).
    pub require_watertight: bool,
}

impl Default for MeshCheckOptions {
    fn default() -> Self {
        Self {
            build_volume: None,
            overhang_deg: 45.0,
            require_watertight: true,
        }
    }
}

/// Loads a mesh from disk (`STL` binary/ASCII, `OBJ`, or JSON `{ "vertices": [...], "faces": [...] }`).
pub fn load_mesh(path: &Path) -> Result<TriMesh, String> {
    let bytes =
        fs::read(path).map_err(|e| format!("failed to read mesh '{}': {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("stl") => parse_stl(&bytes),
        Some("obj") => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| format!("OBJ file is not valid UTF-8: {e}"))?;
            parse_obj(text)
        }
        Some("json") => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| format!("JSON mesh file is not valid UTF-8: {e}"))?;
            parse_json_mesh(text)
        }
        _ => {
            if let Ok(text) = std::str::from_utf8(&bytes) {
                let trimmed = text.trim_start();
                if trimmed.starts_with('{') {
                    return parse_json_mesh(text);
                }
                if trimmed.starts_with("solid") {
                    return parse_stl(&bytes);
                }
                if trimmed.starts_with("v ") || trimmed.starts_with('#') {
                    return parse_obj(text);
                }
            }
            parse_stl(&bytes)
        }
    }
}

/// Parses either a binary or ASCII STL buffer, welding coincident vertex coordinates deterministically.
pub fn parse_stl(bytes: &[u8]) -> Result<TriMesh, String> {
    if bytes.len() >= 84 {
        let tri_count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        let expected_len = 84usize.saturating_add(tri_count.saturating_mul(50));
        if expected_len == bytes.len() {
            return parse_stl_binary(&bytes[84..], tri_count);
        }
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "STL buffer is neither a valid binary STL nor valid UTF-8 ASCII STL")?;
    parse_stl_ascii(text)
}

fn parse_stl_binary(data: &[u8], tri_count: usize) -> Result<TriMesh, String> {
    let mut vertices = Vec::new();
    let mut faces = Vec::with_capacity(tri_count);
    let mut intern: HashMap<[u64; 3], usize> = HashMap::new();
    for tri in data.as_chunks::<50>().0.iter().take(tri_count) {
        let mut idx = [0usize; 3];
        for (k, slot) in idx.iter_mut().enumerate() {
            let off = 12 + k * 12;
            let x = f64::from(f32::from_le_bytes([
                tri[off],
                tri[off + 1],
                tri[off + 2],
                tri[off + 3],
            ]));
            let y = f64::from(f32::from_le_bytes([
                tri[off + 4],
                tri[off + 5],
                tri[off + 6],
                tri[off + 7],
            ]));
            let z = f64::from(f32::from_le_bytes([
                tri[off + 8],
                tri[off + 9],
                tri[off + 10],
                tri[off + 11],
            ]));
            *slot = intern_vertex([x, y, z], &mut vertices, &mut intern);
        }
        faces.push(idx);
    }
    if faces.is_empty() {
        return Err("binary STL contains zero triangles".into());
    }
    Ok(TriMesh { vertices, faces })
}

fn parse_stl_ascii(text: &str) -> Result<TriMesh, String> {
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    let mut intern: HashMap<[u64; 3], usize> = HashMap::new();
    let mut pending = Vec::with_capacity(3);
    for (line_idx, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("vertex") {
            let nums: Vec<&str> = rest.split_whitespace().collect();
            if nums.len() != 3 {
                return Err(format!(
                    "STL line {}: expected 3 vertex coords",
                    line_idx + 1
                ));
            }
            let x = nums[0]
                .parse::<f64>()
                .map_err(|_| format!("STL line {}: invalid x", line_idx + 1))?;
            let y = nums[1]
                .parse::<f64>()
                .map_err(|_| format!("STL line {}: invalid y", line_idx + 1))?;
            let z = nums[2]
                .parse::<f64>()
                .map_err(|_| format!("STL line {}: invalid z", line_idx + 1))?;
            pending.push(intern_vertex([x, y, z], &mut vertices, &mut intern));
            if pending.len() == 3 {
                faces.push([pending[0], pending[1], pending[2]]);
                pending.clear();
            }
        }
    }
    if faces.is_empty() {
        return Err("ASCII STL contains zero triangles".into());
    }
    Ok(TriMesh { vertices, faces })
}

/// Parses an OBJ mesh (triangles and quads; n-gons above 4 fail explicitly).
pub fn parse_obj(text: &str) -> Result<TriMesh, String> {
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    for (line_idx, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        match tokens[0] {
            "v" => {
                if tokens.len() < 4 {
                    return Err(format!(
                        "OBJ line {}: expected 3 vertex coords",
                        line_idx + 1
                    ));
                }
                let x = tokens[1]
                    .parse::<f64>()
                    .map_err(|_| format!("OBJ line {}: invalid x", line_idx + 1))?;
                let y = tokens[2]
                    .parse::<f64>()
                    .map_err(|_| format!("OBJ line {}: invalid y", line_idx + 1))?;
                let z = tokens[3]
                    .parse::<f64>()
                    .map_err(|_| format!("OBJ line {}: invalid z", line_idx + 1))?;
                vertices.push([x, y, z]);
            }
            "f" => {
                let mut indices = Vec::with_capacity(tokens.len() - 1);
                for tok in &tokens[1..] {
                    let raw_idx = tok.split('/').next().unwrap_or("");
                    let parsed: isize = raw_idx
                        .parse()
                        .map_err(|_| format!("OBJ line {}: invalid face index", line_idx + 1))?;
                    let zero_idx = match parsed.cmp(&0) {
                        std::cmp::Ordering::Greater => (parsed - 1) as usize,
                        std::cmp::Ordering::Less => {
                            let abs = parsed.unsigned_abs();
                            vertices.len().checked_sub(abs).ok_or_else(|| {
                                format!("OBJ line {}: negative index out of range", line_idx + 1)
                            })?
                        }
                        std::cmp::Ordering::Equal => {
                            return Err(format!(
                                "OBJ line {}: face index 0 is invalid",
                                line_idx + 1
                            ));
                        }
                    };
                    if zero_idx >= vertices.len() {
                        return Err(format!(
                            "OBJ line {}: vertex index out of range",
                            line_idx + 1
                        ));
                    }
                    indices.push(zero_idx);
                }
                match indices.len() {
                    3 => faces.push([indices[0], indices[1], indices[2]]),
                    4 => {
                        faces.push([indices[0], indices[1], indices[2]]);
                        faces.push([indices[0], indices[2], indices[3]]);
                    }
                    n => {
                        return Err(format!(
                            "OBJ line {}: unsupported {n}-gon (triangulate to <= 4 vertices first)",
                            line_idx + 1
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    if faces.is_empty() {
        return Err("OBJ contains zero faces".into());
    }
    Ok(TriMesh { vertices, faces })
}

/// Parses a JSON mesh document with `{ "vertices": [[x,y,z],...], "faces": [[a,b,c],...] }`.
pub fn parse_json_mesh(text: &str) -> Result<TriMesh, String> {
    let mesh: TriMesh =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON mesh: {e}"))?;
    if mesh.faces.is_empty() {
        return Err("JSON mesh contains zero faces".into());
    }
    for (fi, f) in mesh.faces.iter().enumerate() {
        if f.iter().any(|&i| i >= mesh.vertices.len()) {
            return Err(format!(
                "JSON mesh face {fi} references out-of-range vertex"
            ));
        }
    }
    Ok(mesh)
}

fn intern_vertex(
    pt: [f64; 3],
    verts: &mut Vec<[f64; 3]>,
    map: &mut HashMap<[u64; 3], usize>,
) -> usize {
    if pt.iter().all(|v| v.is_finite()) {
        // Normalize -0.0 to +0.0 before bit-keying so shared STL triangle edges weld exactly.
        let key = [
            if pt[0] == 0.0 {
                0.0_f64.to_bits()
            } else {
                pt[0].to_bits()
            },
            if pt[1] == 0.0 {
                0.0_f64.to_bits()
            } else {
                pt[1].to_bits()
            },
            if pt[2] == 0.0 {
                0.0_f64.to_bits()
            } else {
                pt[2].to_bits()
            },
        ];
        if let Some(&existing) = map.get(&key) {
            return existing;
        }
        let idx = verts.len();
        verts.push(pt);
        map.insert(key, idx);
        idx
    } else {
        let idx = verts.len();
        verts.push(pt);
        idx
    }
}

/// Runs topology, orientation, overhang, and geometric checks on a [`TriMesh`].
#[must_use]
pub fn audit_mesh(mesh: &TriMesh, overhang_deg: f64) -> MeshAudit {
    let (bbox_min, bbox_max, bbox_size) = compute_bounds(&mesh.vertices);
    let z_floor = bbox_min[2] + 1.0e-3 * bbox_size[2].max(1.0);
    let max_nz_overhang = -(overhang_deg.to_radians().sin());

    let mut non_finite_faces = 0usize;
    let mut degenerate_faces = 0usize;
    let mut duplicate_faces = 0usize;
    let mut seen_faces: HashMap<[usize; 3], usize> = HashMap::new();
    let mut edge_counts: HashMap<(usize, usize), (usize, usize, usize)> = HashMap::new();
    let mut vol_sum = 0.0_f64;
    let mut vol_comp = 0.0_f64;
    let mut area_sum = 0.0_f64;
    let mut side_area = 0.0_f64;
    let mut overhang_area = 0.0_f64;

    for face in &mesh.faces {
        let [ia, ib, ic] = *face;
        let va = mesh.vertices[ia];
        let vb = mesh.vertices[ib];
        let vc = mesh.vertices[ic];
        if !va
            .iter()
            .chain(&vb)
            .chain(&vc)
            .all(|coord| coord.is_finite())
        {
            non_finite_faces += 1;
            continue;
        }
        let mut sorted = [ia, ib, ic];
        sorted.sort_unstable();
        let entry = seen_faces.entry(sorted).or_insert(0);
        if *entry > 0 {
            duplicate_faces += 1;
        }
        *entry += 1;

        let normal = cross(sub(vb, va), sub(vc, va));
        let twice_area = norm(normal);
        if ia == ib || ib == ic || ic == ia || twice_area <= 1.0e-12 {
            degenerate_faces += 1;
        } else {
            let tri_area = 0.5 * twice_area;
            area_sum += tri_area;
            if (va[2] + vb[2] + vc[2]) / 3.0 > z_floor {
                side_area += tri_area;
                if normal[2] / twice_area < max_nz_overhang {
                    overhang_area += tri_area;
                }
            }
            // Signed tetrahedron volume term with Kahan compensated summation.
            let tet = dot(va, cross(vb, vc)) / 6.0;
            let corr = tet - vol_comp;
            let next_sum = vol_sum + corr;
            vol_comp = (next_sum - vol_sum) - corr;
            vol_sum = next_sum;
        }
        record_face_edges(&mut edge_counts, [ia, ib, ic]);
    }

    let (boundary_edges, non_manifold_edges, winding_conflicts, defect_witnesses) =
        summarize_edges(&edge_counts, &mesh.vertices);
    let watertight = boundary_edges == 0 && non_manifold_edges == 0 && winding_conflicts == 0;
    let overhang_area_fraction = if side_area > 0.0 {
        overhang_area / side_area
    } else {
        0.0
    };

    MeshAudit {
        vertex_count: mesh.vertices.len(),
        face_count: mesh.faces.len(),
        non_finite_faces,
        degenerate_faces,
        duplicate_faces,
        boundary_edges,
        non_manifold_edges,
        winding_conflicts,
        watertight,
        bbox_min,
        bbox_max,
        bbox_size,
        signed_volume: vol_sum,
        surface_area: area_sum,
        overhang_area_fraction,
        defect_witnesses,
    }
}

fn compute_bounds(vertices: &[[f64; 3]]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let mut bbox_min = [f64::INFINITY; 3];
    let mut bbox_max = [f64::NEG_INFINITY; 3];
    for vert in vertices {
        if vert.iter().all(|c| c.is_finite()) {
            for k in 0..3 {
                bbox_min[k] = bbox_min[k].min(vert[k]);
                bbox_max[k] = bbox_max[k].max(vert[k]);
            }
        }
    }
    let bbox_size = if bbox_min[0].is_finite() {
        [
            bbox_max[0] - bbox_min[0],
            bbox_max[1] - bbox_min[1],
            bbox_max[2] - bbox_min[2],
        ]
    } else {
        [0.0; 3]
    };
    (bbox_min, bbox_max, bbox_size)
}

fn record_face_edges(
    edge_counts: &mut HashMap<(usize, usize), (usize, usize, usize)>,
    face: [usize; 3],
) {
    let [ia, ib, ic] = face;
    for (u, v) in [(ia, ib), (ib, ic), (ic, ia)] {
        let (key, forward) = if u < v {
            ((u, v), true)
        } else {
            ((v, u), false)
        };
        let slot = edge_counts.entry(key).or_insert((0, 0, 0));
        slot.0 += 1;
        if forward {
            slot.1 += 1;
        } else {
            slot.2 += 1;
        }
    }
}

fn summarize_edges(
    edge_counts: &HashMap<(usize, usize), (usize, usize, usize)>,
    vertices: &[[f64; 3]],
) -> (usize, usize, usize, Vec<[f64; 3]>) {
    let mut boundary_edges = 0usize;
    let mut non_manifold_edges = 0usize;
    let mut winding_conflicts = 0usize;
    let mut witnesses = Vec::new();
    for (&(u, v), &(total, fwd, rev)) in edge_counts {
        let is_bad = total == 1 || total > 2 || (total == 2 && (fwd == 2 || rev == 2));
        if total == 1 {
            boundary_edges += 1;
        } else if total > 2 {
            non_manifold_edges += 1;
        } else if fwd == 2 || rev == 2 {
            winding_conflicts += 1;
        }
        if is_bad && witnesses.len() < 5 {
            let pu = vertices[u];
            let pv = vertices[v];
            witnesses.push([
                f64::midpoint(pu[0], pv[0]),
                f64::midpoint(pu[1], pv[1]),
                f64::midpoint(pu[2], pv[2]),
            ]);
        }
    }
    (
        boundary_edges,
        non_manifold_edges,
        winding_conflicts,
        witnesses,
    )
}

/// Evaluates a mesh against print-readiness thresholds and wraps the result in [`GateResult`].
#[must_use]
pub fn evaluate_mesh_gate(label: &str, mesh: &TriMesh, options: MeshCheckOptions) -> GateResult {
    let audit = audit_mesh(mesh, options.overhang_deg);
    let (blocked, warned, findings) = collect_mesh_findings(&audit, options);
    let verdict = if blocked {
        GateVerdict::Block
    } else if warned {
        GateVerdict::Warn
    } else {
        GateVerdict::Pass
    };
    let summary = format!(
        "{label}: {} faces, watertight={}, vol={:.2}, overhangs={:.1}% ({verdict:?})",
        audit.face_count,
        audit.watertight,
        audit.signed_volume,
        audit.overhang_area_fraction * 100.0
    );
    let next_action = match verdict {
        GateVerdict::Block => Some(
            "Repair open/non-manifold edges or re-orient normals before slicing (run varjam-cli exact_audit/repair_plan if installed)."
                .into(),
        ),
        GateVerdict::Warn => Some(
            "Review overhangs/degenerate faces before printing or reorient part to reduce support area."
                .into(),
        ),
        _ => None,
    };
    GateResult::new(
        "gate_mesh",
        verdict,
        summary,
        findings,
        serde_json::to_value(audit).unwrap_or_default(),
        next_action,
    )
}

fn collect_mesh_findings(
    audit: &MeshAudit,
    options: MeshCheckOptions,
) -> (bool, bool, Vec<GateFinding>) {
    let mut findings = Vec::new();
    let mut blocked = false;
    let mut warned = false;
    if audit.non_finite_faces > 0 {
        blocked = true;
        findings.push(GateFinding {
            code: "non_finite_coordinates".into(),
            severity: Severity::Error,
            message: format!(
                "{} triangles contain NaN or infinite coordinates",
                audit.non_finite_faces
            ),
            witness: None,
        });
    }
    if !audit.watertight {
        let sev = if options.require_watertight {
            blocked = true;
            Severity::Error
        } else {
            warned = true;
            Severity::Warn
        };
        findings.push(GateFinding {
            code: "mesh_not_watertight".into(),
            severity: sev,
            message: format!(
                "open boundaries={}, non-manifold edges={}, winding conflicts={}",
                audit.boundary_edges, audit.non_manifold_edges, audit.winding_conflicts
            ),
            witness: Some(json!({ "sample_midpoints": audit.defect_witnesses })),
        });
    }
    if audit.watertight && audit.signed_volume < 0.0 {
        blocked = true;
        findings.push(GateFinding {
            code: "inverted_normals".into(),
            severity: Severity::Error,
            message: format!(
                "closed mesh has negative signed volume ({:.3}); triangle winding is inverted",
                audit.signed_volume
            ),
            witness: None,
        });
    }
    if audit.degenerate_faces > 0 || audit.duplicate_faces > 0 {
        warned = true;
        findings.push(GateFinding {
            code: "face_quality".into(),
            severity: Severity::Warn,
            message: format!(
                "degenerate faces={}, duplicate faces={}",
                audit.degenerate_faces, audit.duplicate_faces
            ),
            witness: None,
        });
    }
    if let Some(limit) = options.build_volume
        && (audit.bbox_size[0] > limit[0]
            || audit.bbox_size[1] > limit[1]
            || audit.bbox_size[2] > limit[2])
    {
        blocked = true;
        findings.push(GateFinding {
            code: "exceeds_build_volume".into(),
            severity: Severity::Error,
            message: format!(
                "mesh extents [{:.1}, {:.1}, {:.1}] exceed build volume [{:.1}, {:.1}, {:.1}]",
                audit.bbox_size[0],
                audit.bbox_size[1],
                audit.bbox_size[2],
                limit[0],
                limit[1],
                limit[2],
            ),
            witness: None,
        });
    }
    if audit.overhang_area_fraction > 0.10 {
        warned = true;
        findings.push(GateFinding {
            code: "steep_overhang".into(),
            severity: Severity::Warn,
            message: format!(
                "{:.1}% of non-base surface area exceeds {:.0} deg overhang from vertical",
                audit.overhang_area_fraction * 100.0,
                options.overhang_deg
            ),
            witness: None,
        });
    }
    (blocked, warned, findings)
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}
