//! 0.5.0 geometry nodes: curves, booleans, volumes, delete/separate, switch, compare, boolean
//! math, map range, noise/voronoi fields, raycast, proximity, sample index, capture/store/named
//! attributes, scene time, repeat and simulation zones, node groups.
use super::*;
use crate::v5::geom::{surface_nets, TriBvh};

fn resample(sp: &Spline, count: usize) -> Spline {
    let count = count.max(2);
    let mut pts = sp.pts.clone();
    if sp.cyclic && !pts.is_empty() {
        pts.push(pts[0]);
    }
    if pts.len() < 2 {
        return sp.clone();
    }
    let mut acc = vec![0.0f32];
    for w in pts.windows(2) {
        acc.push(acc.last().unwrap() + w[0].distance(w[1]));
    }
    let total = *acc.last().unwrap();
    let segs = if sp.cyclic { count } else { count - 1 };
    let mut out = Vec::with_capacity(count);
    let mut j = 0;
    for k in 0..count {
        let d = total * k as f32 / segs as f32;
        while j + 1 < acc.len() - 1 && acc[j + 1] < d {
            j += 1;
        }
        let t = if acc[j + 1] > acc[j] { (d - acc[j]) / (acc[j + 1] - acc[j]) } else { 0.0 };
        out.push(pts[j].lerp(pts[j + 1], t.clamp(0.0, 1.0)));
    }
    let r = sp.radius.first().copied().unwrap_or(1.0);
    Spline { pts: out, cyclic: sp.cyclic, radius: vec![r; count] }
}

/// Parallel-transport frames along a polyline: (tangent, normal, binormal) per point.
fn frames(pts: &[Vec3], cyclic: bool) -> Vec<(Vec3, Vec3, Vec3)> {
    let n = pts.len();
    let tan: Vec<Vec3> = (0..n)
        .map(|i| {
            let a = if i == 0 { if cyclic { pts[n - 1] } else { pts[0] } } else { pts[i - 1] };
            let b = if i + 1 == n { if cyclic { pts[0] } else { pts[n - 1] } } else { pts[i + 1] };
            (b - a).normalize_or(Vec3::Z)
        })
        .collect();
    let mut out = Vec::with_capacity(n);
    let mut nrm = tan[0].any_orthonormal_vector();
    if tan[0].cross(Vec3::Z).length() > 0.1 {
        nrm = tan[0].cross(Vec3::Z).cross(tan[0]).normalize();
    }
    for i in 0..n {
        if i > 0 {
            let q = Quat::from_rotation_arc(tan[i - 1], tan[i]);
            nrm = (q * nrm - tan[i] * (q * nrm).dot(tan[i])).normalize_or(tan[i].any_orthonormal_vector());
        }
        out.push((tan[i], nrm, tan[i].cross(nrm)));
    }
    out
}

fn sweep(curves: &Curves, profile: &[Vec3], profile_cyclic: bool, caps: bool) -> Mesh {
    let mut m = Mesh::new();
    let pn = profile.len();
    for sp in &curves.splines {
        let n = sp.pts.len();
        if n < 2 || pn == 0 {
            continue;
        }
        let fr = frames(&sp.pts, sp.cyclic);
        let base = m.verts.len() as u32;
        for i in 0..n {
            let (_, nn, bb) = fr[i];
            let r = sp.radius.get(i).copied().unwrap_or(1.0);
            for p in profile {
                m.verts.push(sp.pts[i] + (nn * p.x + bb * p.y) * r);
            }
        }
        let rings = if sp.cyclic { n } else { n - 1 };
        let cols = if profile_cyclic { pn } else { pn.saturating_sub(1) };
        for i in 0..rings {
            let i2 = (i + 1) % n;
            for j in 0..cols {
                let j2 = (j + 1) % pn;
                let (a, b, c, d) = (base + (i * pn + j) as u32, base + (i * pn + j2) as u32, base + (i2 * pn + j2) as u32, base + (i2 * pn + j) as u32);
                let uv = |x: usize, y: usize| glam::Vec2::new(x as f32 / pn as f32, y as f32 / n as f32);
                m.faces.push(Face::with_uv(vec![a, d, c, b], vec![uv(j, i), uv(j, i + 1), uv(j + 1, i + 1), uv(j + 1, i)]));
            }
        }
        if caps && !sp.cyclic && profile_cyclic && pn >= 3 {
            m.faces.push(Face::new((0..pn as u32).map(|j| base + j).collect()));
            let last = base + ((n - 1) * pn) as u32;
            m.faces.push(Face::new((0..pn as u32).rev().map(|j| last + j).collect()));
        }
    }
    m.fix_arrays();
    m
}

fn subset_fv(a: &HashMap<String, FV>, keep: &[usize]) -> HashMap<String, FV> {
    a.iter().map(|(k, v)| (k.clone(), v.subset(keep))).collect()
}

impl<'a> Eval<'a> {
    fn sub_eval(&self, tree: &GeoTree, input: Geometry, frame: f32) -> Result<Geometry, String> {
        let out = tree.output().ok_or("zone/group has no Group Output")?;
        let mut ev = Eval { tree, input, memo: HashMap::new(), depth: self.depth + 1, frame, fps: self.fps, lib: self.lib };
        if ev.depth > 64 {
            return Err("node groups nested too deeply".into());
        }
        ev.geo_in(out.id, "Geometry")
    }

    /// Delete (or keep) mesh vertices / faces / points by a selection field.
    fn filter_geo(&mut self, n: &GeoNode, mut g: Geometry, invert: bool, faces_domain: bool) -> Result<Geometry, String> {
        if let Some(m) = g.mesh.take() {
            if faces_domain {
                let centers: Vec<Vec3> = m.faces.iter().map(|f| m.face_center(f)).collect();
                let fnorm: Vec<Vec3> = m.faces.iter().map(|f| m.face_normal(f)).collect();
                let ctx = Ctx { pos: &centers, normals: fnorm, attrs: None };
                let sel = self.field_in(n, "Selection", &ctx)?;
                let mut out = m.clone();
                out.faces = m.faces.iter().enumerate().filter(|(i, _)| (sel.f(*i) > 0.5) == invert).map(|(_, f)| f.clone()).collect();
                g.mesh = Some(out);
            } else {
                let normals = vertex_normals(&m);
                let ctx = Ctx { pos: &m.verts, normals, attrs: Some(&g.mesh_attrs) };
                let sel = self.field_in(n, "Selection", &ctx)?;
                let keep: Vec<usize> = (0..m.verts.len()).filter(|&i| (sel.f(i) > 0.5) == invert).collect();
                let mut map = vec![u32::MAX; m.verts.len()];
                for (k, &i) in keep.iter().enumerate() {
                    map[i] = k as u32;
                }
                let mut out = Mesh::new();
                out.auto_smooth = m.auto_smooth;
                out.verts = keep.iter().map(|&i| m.verts[i]).collect();
                if !m.colors.is_empty() {
                    out.colors = keep.iter().map(|&i| m.colors.get(i).copied().unwrap_or([1.0; 4])).collect();
                }
                for f in &m.faces {
                    if f.v.iter().all(|&v| map[v as usize] != u32::MAX) {
                        let mut nf = f.clone();
                        nf.v = f.v.iter().map(|&v| map[v as usize]).collect();
                        out.faces.push(nf);
                    }
                }
                out.fix_arrays();
                g.mesh_attrs = subset_fv(&g.mesh_attrs, &keep);
                g.mesh = Some(out);
            }
        }
        if let Some(mut p) = g.points.take() {
            let pos = p.pos.clone();
            let normals = vec![Vec3::Z; pos.len()];
            let ctx = Ctx { pos: &pos, normals, attrs: Some(&p.attrs) };
            let sel = self.field_in(n, "Selection", &ctx)?;
            let keep: Vec<usize> = (0..pos.len()).filter(|&i| (sel.f(i) > 0.5) == invert).collect();
            p.attrs = subset_fv(&p.attrs, &keep);
            p.pos = keep.iter().map(|&i| pos[i]).collect();
            g.points = Some(p);
        }
        Ok(g)
    }

    /// Evaluate a field over a geometry's own elements (mesh vertices or points), storing it.
    fn store_field(&mut self, n: &GeoNode, mut g: Geometry, key: &str) -> Result<Geometry, String> {
        if let Some(m) = g.mesh.take() {
            let normals = vertex_normals(&m);
            let (sel, val) = {
                let ctx = Ctx { pos: &m.verts, normals, attrs: Some(&g.mesh_attrs) };
                let sel = if n.kind.inputs().iter().any(|s| s.name == "Selection") { Some(self.field_in(n, "Selection", &ctx)?) } else { None };
                (sel, self.field_in(n, "Value", &ctx)?)
            };
            let val = match (sel, g.mesh_attrs.get(key)) {
                (Some(sel), Some(prev)) => match (&val, prev) {
                    (FV::F(a), _) => FV::F((0..a.len()).map(|i| if sel.f(i) > 0.5 { a[i] } else { prev.f(i) }).collect()),
                    (FV::V(a), _) => FV::V((0..a.len()).map(|i| if sel.f(i) > 0.5 { a[i] } else { prev.v(i) }).collect()),
                },
                _ => val,
            };
            g.mesh_attrs.insert(key.to_string(), val);
            g.mesh = Some(m);
        }
        if let Some(mut p) = g.points.take() {
            let pos = p.pos.clone();
            let normals = p.attrs.get("normal").map(|a| a.to_v()).unwrap_or_else(|| vec![Vec3::Z; pos.len()]);
            let val = {
                let ctx = Ctx { pos: &pos, normals, attrs: Some(&p.attrs) };
                self.field_in(n, "Value", &ctx)?
            };
            p.attrs.insert(key.to_string(), val);
            g.points = Some(p);
        }
        Ok(g)
    }

    pub(super) fn compute_v5(&mut self, n: &GeoNode, socket: &str) -> Result<Option<Geometry>, String> {
        let gi = |x: GVal| x.as_f().round() as i64;
        Ok(Some(match &n.kind {
            GeoNodeKind::CurveLine => {
                let (a, b) = (self.val(n, "Start")?.as_v(), self.val(n, "End")?.as_v());
                Geometry { curves: Some(Curves { splines: vec![Spline { pts: vec![a, b], cyclic: false, radius: vec![1.0; 2] }] }), ..Default::default() }
            }
            GeoNodeKind::CurveCircle => {
                let res = gi(self.val(n, "Resolution")?).clamp(3, 4096) as usize;
                let r = self.val(n, "Radius")?.as_f();
                let pts: Vec<Vec3> = (0..res).map(|i| {
                    let a = i as f32 / res as f32 * std::f32::consts::TAU;
                    Vec3::new(a.cos() * r, a.sin() * r, 0.0)
                }).collect();
                Geometry { curves: Some(Curves { splines: vec![Spline { radius: vec![1.0; res], pts, cyclic: true }] }), ..Default::default() }
            }
            GeoNodeKind::ResampleCurve => {
                let mut g = self.geo_in(n.id, "Curve")?;
                let c = gi(self.val(n, "Count")?).clamp(2, 100_000) as usize;
                if let Some(cv) = &mut g.curves {
                    cv.splines = cv.splines.iter().map(|s| resample(s, c)).collect();
                }
                g
            }
            GeoNodeKind::CurveToMesh => {
                let g = self.geo_in(n.id, "Curve")?;
                let prof = self.geo_in(n.id, "Profile Curve")?;
                let caps = self.val(n, "Fill Caps")?.as_f() > 0.5;
                let Some(cv) = g.curves else { return Ok(Some(Geometry::default())) };
                let (profile, pc) = match prof.curves.as_ref().and_then(|c| c.splines.first()) {
                    Some(s) => (s.pts.clone(), s.cyclic),
                    // no profile: a thin round tube (Blender would make loose edges)
                    None => ((0..8).map(|i| {
                        let a = i as f32 / 8.0 * std::f32::consts::TAU;
                        Vec3::new(a.cos() * 0.05, a.sin() * 0.05, 0.0)
                    }).collect(), true),
                };
                Geometry::from_mesh(sweep(&cv, &profile, pc, caps))
            }
            GeoNodeKind::MeshToCurve => {
                let g = self.geo_in(n.id, "Mesh")?;
                let Some(m) = g.mesh else { return Ok(Some(Geometry::default())) };
                let chains = crate::ops::edge_chains(&m.edges());
                let splines = chains.into_iter().map(|(vs, closed)| {
                    let mut pts: Vec<Vec3> = vs.iter().map(|&v| m.verts[v as usize]).collect();
                    if closed && pts.len() > 1 && pts.first().unwrap().distance(*pts.last().unwrap()) < 1e-7 {
                        pts.pop();
                    }
                    Spline { radius: vec![1.0; pts.len()], pts, cyclic: closed }
                }).collect();
                Geometry { curves: Some(Curves { splines }), ..Default::default() }
            }
            GeoNodeKind::FillCurve => {
                let g = self.geo_in(n.id, "Curve")?;
                let mut m = Mesh::new();
                for sp in g.curves.map(|c| c.splines).unwrap_or_default() {
                    if sp.pts.len() < 3 {
                        continue;
                    }
                    let base = m.verts.len() as u32;
                    m.verts.extend(sp.pts.iter().copied());
                    let mut f: Vec<u32> = (0..sp.pts.len() as u32).map(|k| base + k).collect();
                    if crate::mesh::poly_normal(&sp.pts).z < 0.0 {
                        f.reverse();
                    }
                    m.faces.push(Face::new(f));
                }
                m.fix_arrays();
                Geometry::from_mesh(m)
            }
            GeoNodeKind::MeshBoolean { op } => {
                let a = self.geo_in(n.id, "Mesh 1")?.realize();
                let b = self.geo_in(n.id, "Mesh 2")?.realize();
                match (a.mesh, b.mesh) {
                    (Some(x), Some(y)) => Geometry::from_mesh(crate::csg::boolean(&x, &y, *op)),
                    (Some(x), None) => Geometry::from_mesh(x),
                    (None, Some(y)) if *op == crate::csg::BoolOp::Union => Geometry::from_mesh(y),
                    _ => Geometry::default(),
                }
            }
            GeoNodeKind::VoxelRemesh => {
                let g = self.geo_in(n.id, "Mesh")?.realize();
                let vs = self.val(n, "Voxel Size")?.as_f().max(1e-3);
                match g.mesh {
                    Some(m) => Geometry::from_mesh(crate::v5::remesh::voxel_remesh(&m, vs, Default::default(), 0, true)),
                    None => Geometry::default(),
                }
            }
            GeoNodeKind::MeshToVolume => {
                let g = self.geo_in(n.id, "Mesh")?.realize();
                let vs = self.val(n, "Voxel Size")?.as_f().max(1e-3);
                match g.mesh {
                    Some(m) if !m.faces.is_empty() => Geometry { volume: Some(Arc::new(crate::v5::geom::mesh_sdf(&m, vs, 2, crate::v5::remesh::MAX_CELLS, 3.0).0)), ..Default::default() },
                    _ => Geometry::default(),
                }
            }
            GeoNodeKind::PointsToVolume => {
                let g = self.geo_in(n.id, "Points")?.realize();
                let r = self.val(n, "Radius")?.as_f().max(1e-3);
                let vs = self.val(n, "Voxel Size")?.as_f().max(1e-3);
                let mut pts = g.points.map(|p| p.pos).unwrap_or_default();
                if let Some(m) = &g.mesh {
                    pts.extend(m.verts.iter().copied());
                }
                if pts.len() > 2_000_000 {
                    return Err("too many points for Points to Volume".into());
                }
                Geometry { volume: Some(Arc::new(crate::v5::remesh::points_to_volume(&pts, r, vs))), ..Default::default() }
            }
            GeoNodeKind::VolumeToMesh => {
                let g = self.geo_in(n.id, "Volume")?;
                let th = self.val(n, "Threshold")?.as_f();
                match g.volume {
                    Some(v) => {
                        let mut m = surface_nets(&v, th);
                        crate::v5::geom::box_uvs(&mut m);
                        Geometry::from_mesh(m)
                    }
                    None => Geometry::default(),
                }
            }
            GeoNodeKind::DeleteGeometry => {
                let g = self.geo_in(n.id, "Geometry")?;
                let faces = self.val(n, "Faces")?.as_f() > 0.5;
                self.filter_geo(n, g, false, faces)?
            }
            GeoNodeKind::SeparateGeometry => {
                let g = self.geo_in(n.id, "Geometry")?;
                self.filter_geo(n, g, socket == "Selection", false)?
            }
            GeoNodeKind::Switch { field: false } => {
                let sw = self.val(n, "Switch")?.as_f() > 0.5;
                self.geo_in(n.id, if sw { "True" } else { "False" })?
            }
            GeoNodeKind::StoreNamedAttribute { name } => {
                let g = self.geo_in(n.id, "Geometry")?;
                let name = name.clone();
                self.store_field(n, g, &name)?
            }
            GeoNodeKind::CaptureAttribute => {
                let g = self.geo_in(n.id, "Geometry")?;
                self.store_field(n, g, &format!("__{}_Attribute", n.id))?
            }
            GeoNodeKind::Repeat { body } => {
                let mut g = self.geo_in(n.id, "Geometry")?;
                let it = gi(self.val(n, "Iterations")?).clamp(0, 1000) as usize;
                for _ in 0..it {
                    g = self.sub_eval(body, g, self.frame)?;
                    if g.mesh.as_ref().map(|m| m.faces.len()).unwrap_or(0) > 4_000_000 {
                        return Err("repeat zone result too large".into());
                    }
                }
                g
            }
            GeoNodeKind::Simulation { body } => {
                let input = self.geo_in(n.id, "Geometry")?;
                let start = gi(self.val(n, "Start Frame")?) as i32;
                let fr = self.frame.floor() as i32;
                let key = hash_str(&serde_json::to_string(body.as_ref()).unwrap_or_default()) ^ mesh_hash(input.mesh.as_ref()).rotate_left(17) ^ (start as u64).rotate_left(41) ^ (n.id as u64).rotate_left(7);
                if fr <= start {
                    return Ok(Some(input));
                }
                let (mut cur_f, mut state) = {
                    let guard = SIM_CACHE.lock().map_err(|_| "simulation cache poisoned")?;
                    let found = guard.as_ref().and_then(|c| c.get(&key)).and_then(|m| m.range(..=fr).next_back().map(|(f, g)| (*f, g.clone())));
                    found.unwrap_or((start, input))
                };
                if fr - cur_f > 2000 {
                    return Err("simulation zone: too many frames to step (max 2000)".into());
                }
                while cur_f < fr {
                    cur_f += 1;
                    state = self.sub_eval(body, state, cur_f as f32)?;
                    let mut guard = SIM_CACHE.lock().map_err(|_| "simulation cache poisoned")?;
                    let c = guard.get_or_insert_with(HashMap::new);
                    if c.len() > 64 {
                        c.clear();
                    }
                    c.entry(key).or_default().insert(cur_f, state.clone());
                }
                state
            }
            GeoNodeKind::Group { name } => {
                let g = self.geo_in(n.id, "Geometry")?;
                let tree = self.lib.get(name).ok_or_else(|| format!("no node group named '{name}'"))?;
                self.sub_eval(tree, g, self.frame)?
            }
            _ => return Ok(None),
        }))
    }

    pub(super) fn field_out_v5(&mut self, node: &GeoNode, socket: &str, ctx: &Ctx) -> Result<FV, String> {
        let n = ctx.pos.len();
        Ok(match &node.kind {
            GeoNodeKind::Switch { field: true } => {
                let sw = self.field_in(node, "Switch", ctx)?;
                let a = self.field_in(node, "False", ctx)?;
                let b = self.field_in(node, "True", ctx)?;
                FV::V((0..n).map(|i| if sw.f(i) > 0.5 { b.v(i) } else { a.v(i) }).collect())
            }
            GeoNodeKind::Compare { op } => {
                let (a, b, e) = (self.field_in(node, "A", ctx)?, self.field_in(node, "B", ctx)?, self.field_in(node, "Epsilon", ctx)?);
                FV::F((0..n).map(|i| op.apply(a.f(i), b.f(i), e.f(i)) as i32 as f32).collect())
            }
            GeoNodeKind::BooleanMath { op } => {
                let (a, b) = (self.field_in(node, "A", ctx)?, self.field_in(node, "B", ctx)?);
                FV::F((0..n).map(|i| {
                    let (x, y) = (a.f(i) > 0.5, b.f(i) > 0.5);
                    (match op {
                        BoolMathOp::And => x && y,
                        BoolMathOp::Or => x || y,
                        BoolMathOp::Not => !x,
                        BoolMathOp::Nand => !(x && y),
                        BoolMathOp::Nor => !(x || y),
                        BoolMathOp::Xor => x != y,
                        BoolMathOp::Xnor => x == y,
                    }) as i32 as f32
                }).collect())
            }
            GeoNodeKind::MapRange => {
                let v = self.field_in(node, "Value", ctx)?;
                let (a0, a1, b0, b1) = (self.field_in(node, "From Min", ctx)?, self.field_in(node, "From Max", ctx)?, self.field_in(node, "To Min", ctx)?, self.field_in(node, "To Max", ctx)?);
                let cl = self.field_in(node, "Clamp", ctx)?;
                FV::F((0..n).map(|i| {
                    let d = a1.f(i) - a0.f(i);
                    let t = if d != 0.0 { (v.f(i) - a0.f(i)) / d } else { 0.0 };
                    let t = if cl.f(i) > 0.5 { t.clamp(0.0, 1.0) } else { t };
                    b0.f(i) + (b1.f(i) - b0.f(i)) * t
                }).collect())
            }
            GeoNodeKind::NoiseTexture => {
                let p = self.field_in(node, "Vector", ctx)?;
                let (sc, de, ro) = (self.field_in(node, "Scale", ctx)?, self.field_in(node, "Detail", ctx)?, self.field_in(node, "Roughness", ctx)?);
                use crate::v5::shade::fbm;
                if socket == "Color" {
                    FV::V((0..n).map(|i| {
                        let q = p.v(i) * sc.f(i);
                        Vec3::new(fbm(q + Vec3::splat(17.0), de.f(i), ro.f(i)), fbm(q, de.f(i), ro.f(i)), fbm(q - Vec3::splat(31.0), de.f(i), ro.f(i))) * 0.5 + Vec3::splat(0.5)
                    }).collect())
                } else {
                    FV::F((0..n).map(|i| fbm(p.v(i) * sc.f(i), de.f(i), ro.f(i)) * 0.5 + 0.5).collect())
                }
            }
            GeoNodeKind::VoronoiTexture => {
                let p = self.field_in(node, "Vector", ctx)?;
                let (sc, rn) = (self.field_in(node, "Scale", ctx)?, self.field_in(node, "Randomness", ctx)?);
                let r: Vec<(f32, [i32; 3])> = (0..n).map(|i| crate::v5::shade::voronoi(p.v(i) * sc.f(i), rn.f(i))).collect();
                if socket == "Color" {
                    FV::V(r.iter().map(|(_, c)| Vec3::new(crate::v5::geom::hash01(c[0] as u32, c[1] as u32, c[2] as u32), crate::v5::geom::hash01(c[1] as u32, c[2] as u32, c[0] as u32), crate::v5::geom::hash01(c[2] as u32, c[0] as u32, c[1] as u32))).collect())
                } else {
                    FV::F(r.iter().map(|x| x.0).collect())
                }
            }
            GeoNodeKind::Raycast => {
                let tg = self.geo_in(node.id, "Target Geometry")?.realize();
                let bvh = tg.mesh.as_ref().map(TriBvh::from_mesh).unwrap_or_default();
                let src = self.field_in(node, "Source Position", ctx)?;
                let dir = self.field_in(node, "Ray Direction", ctx)?;
                let len = self.field_in(node, "Ray Length", ctx)?;
                let hits: Vec<Option<crate::v5::geom::RayHit5>> = (0..n).map(|i| bvh.raycast(src.v(i), dir.v(i).normalize_or(Vec3::NEG_Z), len.f(i).max(0.0))).collect();
                match socket {
                    "Is Hit" => FV::F(hits.iter().map(|h| h.is_some() as i32 as f32).collect()),
                    "Hit Position" => FV::V(hits.iter().enumerate().map(|(i, h)| h.map(|h| src.v(i) + dir.v(i).normalize_or(Vec3::NEG_Z) * h.t).unwrap_or(Vec3::ZERO)).collect()),
                    "Hit Normal" => FV::V(hits.iter().map(|h| h.map(|h| h.normal).unwrap_or(Vec3::ZERO)).collect()),
                    _ => FV::F(hits.iter().map(|h| h.map(|h| h.t).unwrap_or(0.0)).collect()),
                }
            }
            GeoNodeKind::GeometryProximity => {
                let tg = self.geo_in(node.id, "Target")?.realize();
                let src = self.field_in(node, "Source Position", ctx)?;
                let res: Vec<(Vec3, f32)> = match &tg.mesh {
                    Some(m) if !m.faces.is_empty() => {
                        let bvh = TriBvh::from_mesh(m);
                        (0..n).map(|i| bvh.nearest(src.v(i), f32::MAX).map(|h| (h.point, h.dist)).unwrap_or((src.v(i), 0.0))).collect()
                    }
                    _ => {
                        let pts: Vec<Vec3> = tg.points.map(|p| p.pos).or(tg.mesh.map(|m| m.verts)).unwrap_or_default();
                        (0..n).map(|i| {
                            let p = src.v(i);
                            pts.iter().map(|q| (*q, q.distance(p))).min_by(|a, b| a.1.partial_cmp(&b.1).unwrap()).unwrap_or((p, 0.0))
                        }).collect()
                    }
                };
                if socket == "Distance" { FV::F(res.iter().map(|r| r.1).collect()) } else { FV::V(res.iter().map(|r| r.0).collect()) }
            }
            GeoNodeKind::SampleIndex => {
                let tg = self.geo_in(node.id, "Geometry")?;
                let (pos, normals, attrs) = match (&tg.mesh, &tg.points) {
                    (Some(m), _) => (m.verts.clone(), vertex_normals(m), tg.mesh_attrs.clone()),
                    (None, Some(p)) => (p.pos.clone(), vec![Vec3::Z; p.pos.len()], p.attrs.clone()),
                    _ => (vec![], vec![], HashMap::new()),
                };
                let tctx = Ctx { pos: &pos, normals, attrs: Some(&attrs) };
                let vals = self.field_in(node, "Value", &tctx)?;
                let idx = self.field_in(node, "Index", ctx)?;
                let m = pos.len();
                FV::V((0..n).map(|i| if m == 0 { Vec3::ZERO } else { vals.v((idx.f(i).max(0.0) as usize).min(m - 1)) }).collect())
            }
            GeoNodeKind::NamedAttribute { name } => match ctx.attrs.and_then(|a| a.get(name.as_str())) {
                Some(a) if a.len() == n => a.clone(),
                _ => FV::F(vec![0.0; n]),
            },
            GeoNodeKind::SceneTime => {
                let v = if socket == "Frame" { self.frame } else { self.frame / self.fps.max(1.0) };
                FV::F(vec![v; n])
            }
            k => return Err(format!("'{}' is not a field node", k.title())),
        })
    }
}
