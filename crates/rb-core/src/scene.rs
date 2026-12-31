//! Scene data model: objects, materials, images, armatures, actions, collections.
use crate::anim::{Action, AnimData};
use crate::mesh::Mesh;
use crate::modifiers::ModifierEntry;
use crate::nodes::NodeTree;
use crate::particles::ParticleSystem;
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Transform {
    pub loc: Vec3,
    /// Euler XYZ in radians (Blender default rotation mode).
    pub rot: Vec3,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Transform { loc: Vec3::ZERO, rot: Vec3::ZERO, scale: Vec3::ONE }
    }
}

impl Transform {
    pub fn quat(&self) -> Quat {
        Quat::from_euler(EulerRot::ZYX, self.rot.z, self.rot.y, self.rot.x)
    }
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.quat(), self.loc)
    }
    pub fn from_matrix(m: Mat4) -> Self {
        let (s, q, t) = m.to_scale_rotation_translation();
        Transform { loc: t, rot: quat_to_euler(q), scale: s }
    }
}

pub fn quat_to_euler(q: Quat) -> Vec3 {
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    Vec3::new(x, y, z)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    pub head: Vec3,
    pub tail: Vec3,
    #[serde(default)]
    pub roll: f32,
}

impl Bone {
    /// Rest matrix in armature space (bone's +Y points head->tail, like Blender).
    pub fn rest_matrix(&self) -> Mat4 {
        let dir = (self.tail - self.head).normalize_or(Vec3::Y);
        let q = Quat::from_rotation_arc(Vec3::Y, dir) * Quat::from_rotation_y(self.roll);
        Mat4::from_rotation_translation(q, self.head)
    }
    pub fn length(&self) -> f32 {
        self.head.distance(self.tail)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct Armature {
    pub bones: Vec<Bone>,
}

impl Armature {
    pub fn find(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }
    /// Bones ordered so parents come before children.
    pub fn order(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut done = vec![false; self.bones.len()];
        while out.len() < self.bones.len() {
            let before = out.len();
            for (i, b) in self.bones.iter().enumerate() {
                if !done[i] && b.parent.map(|p| done[p]).unwrap_or(true) {
                    done[i] = true;
                    out.push(i);
                }
            }
            if out.len() == before {
                // cycle guard
                for i in 0..self.bones.len() {
                    if !done[i] {
                        done[i] = true;
                        out.push(i);
                    }
                }
            }
        }
        out
    }
    /// Local (parent-relative) rest matrices.
    pub fn rest_local(&self, i: usize) -> Mat4 {
        let b = &self.bones[i];
        match b.parent {
            Some(p) => self.bones[p].rest_matrix().inverse() * b.rest_matrix(),
            None => b.rest_matrix(),
        }
    }
    /// Posed global bone matrices (armature space).
    pub fn pose_matrices(&self, pose: &[Transform]) -> Vec<Mat4> {
        let mut g = vec![Mat4::IDENTITY; self.bones.len()];
        for i in self.order() {
            let local = pose.get(i).map(|t| t.matrix()).unwrap_or(Mat4::IDENTITY);
            let m = self.rest_local(i) * local;
            g[i] = match self.bones[i].parent {
                Some(p) => g[p] * m,
                None => m,
            };
        }
        g
    }
    /// Skinning matrices: pose_global * rest_global^-1.
    pub fn skin_matrices(&self, pose: &[Transform]) -> Vec<Mat4> {
        let pm = self.pose_matrices(pose);
        self.bones.iter().zip(pm).map(|(b, p)| p * b.rest_matrix().inverse()).collect()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum LightKind {
    Point,
    Sun,
    Spot,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Light {
    pub kind: LightKind,
    pub color: [f32; 3],
    /// Watts for point/spot, W/m^2 (strength) for sun.
    pub energy: f32,
    pub spot_angle: f32,
    pub radius: f32,
}

impl Default for Light {
    fn default() -> Self {
        Light { kind: LightKind::Point, color: [1.0; 3], energy: 1000.0, spot_angle: 45f32.to_radians(), radius: 0.1 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Camera {
    pub fov_deg: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { fov_deg: 39.6, near: 0.1, far: 1000.0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CurvePoint {
    pub co: Vec3,
    pub handle_l: Vec3,
    pub handle_r: Vec3,
    #[serde(default = "one")]
    pub radius: f32,
}
fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Curve {
    pub points: Vec<CurvePoint>,
    pub closed: bool,
    pub resolution: usize,
    /// Tube radius (0 = flat ribbon via extrude, or plain line if both 0).
    pub bevel_depth: f32,
    pub bevel_resolution: usize,
    pub extrude: f32,
    /// Fill closed 2D curve.
    #[serde(default)]
    pub fill: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TextObj {
    pub body: String,
    pub size: f32,
    pub extrude: f32,
    pub spacing: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum ObjectData {
    Mesh(Mesh),
    Armature(Armature),
    Empty,
    Light(Light),
    Camera(Camera),
    Curve(Curve),
    Text(TextObj),
    /// Grease pencil drawing (0.3.0).
    GreasePencil(crate::gpencil::GPencil),
    /// 0.5.0 metaballs (polygonized with Surface Nets).
    Metaball(crate::v5::remesh::Metaball),
    /// 0.5.0 point cloud.
    PointCloud(crate::v5::modeling::PointCloud),
    /// 0.5.0 NURBS curve or surface.
    Nurbs(crate::v5::modeling::Nurbs),
    /// 0.5.0 lattice (deforms meshes through the Lattice modifier).
    Lattice(crate::v5::modeling::Lattice),
}

impl ObjectData {
    pub fn kind(&self) -> &'static str {
        match self {
            ObjectData::Mesh(_) => "MESH",
            ObjectData::Armature(_) => "ARMATURE",
            ObjectData::Empty => "EMPTY",
            ObjectData::Light(_) => "LIGHT",
            ObjectData::Camera(_) => "CAMERA",
            ObjectData::Curve(_) => "CURVE",
            ObjectData::Text(_) => "TEXT",
            ObjectData::GreasePencil(_) => "GPENCIL",
            ObjectData::Metaball(_) => "META",
            ObjectData::PointCloud(_) => "POINTCLOUD",
            ObjectData::Nurbs(n) => if n.v_count > 1 { "SURFACE" } else { "CURVE" },
            ObjectData::Lattice(_) => "LATTICE",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Constraint {
    CopyLocation { target: u64, axes: [bool; 3], offset: bool, influence: f32 },
    CopyRotation { target: u64, influence: f32 },
    CopyScale { target: u64, influence: f32 },
    TrackTo { target: u64, influence: f32 },
    LimitLocation { min: Vec3, max: Vec3 },
    /// Bone IK: on armature objects, solve chain ending at `bone` toward target object.
    Ik { bone: String, target: u64, chain_len: usize, iterations: usize },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Object {
    pub id: u64,
    pub name: String,
    pub data: ObjectData,
    pub xf: Transform,
    #[serde(default)]
    pub parent: Option<u64>,
    /// Bone name when parented to a bone.
    #[serde(default)]
    pub parent_bone: Option<String>,
    /// Material slots: indices into Scene::materials.
    #[serde(default)]
    pub materials: Vec<usize>,
    #[serde(default)]
    pub modifiers: Vec<ModifierEntry>,
    #[serde(default)]
    pub constraints: Vec<Constraint>,
    /// Armature pose (one per bone).
    #[serde(default)]
    pub pose: Vec<Transform>,
    #[serde(default)]
    pub anim: AnimData,
    #[serde(default)]
    pub particles: Option<ParticleSystem>,
    #[serde(default)]
    pub collection: usize,
    #[serde(default = "yes")]
    pub visible: bool,
    /// Rigid body settings (0.3.0).
    #[serde(default)]
    pub rigid_body: Option<crate::physics::RigidBody>,
    /// Cloth or soft body settings (0.3.0).
    #[serde(default)]
    pub softbody: Option<crate::physics::SoftSim>,
    /// Collider for cloth / soft bodies (0.3.0).
    #[serde(default)]
    pub collision: Option<crate::physics::Collider>,
    /// Simulated rigid-body transforms per frame (0.3.0).
    #[serde(default)]
    pub xf_cache: Option<crate::physics::XfCache>,
    /// Simulated cloth / soft-body vertex positions per frame (0.3.0).
    #[serde(default)]
    pub sim_cache: Option<crate::physics::PointCache>,
    /// Drivers: channels computed from expressions (0.3.0).
    #[serde(default)]
    pub drivers: Vec<crate::drivers::Driver>,
    /// 0.5.0: force field, fluid, hair, dynamic paint, rigid-body constraint (+ in-memory caches).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext5: Option<Box<crate::v5::forces::ObjExt5>>,
    /// 0.5.0 constraints (Child Of, Damped Track, Stretch To, Copy Transforms, Limit Rotation/Scale, Floor, Follow Path).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints5: Vec<crate::v5::anim5::Constraint5>,
}
fn yes() -> bool {
    true
}

impl Object {
    pub fn mesh(&self) -> Option<&Mesh> {
        if let ObjectData::Mesh(m) = &self.data { Some(m) } else { None }
    }
    pub fn mesh_mut(&mut self) -> Option<&mut Mesh> {
        if let ObjectData::Mesh(m) = &mut self.data { Some(m) } else { None }
    }
    pub fn armature(&self) -> Option<&Armature> {
        if let ObjectData::Armature(a) = &self.data { Some(a) } else { None }
    }
    pub fn armature_mut(&mut self) -> Option<&mut Armature> {
        if let ObjectData::Armature(a) = &mut self.data { Some(a) } else { None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Material {
    pub name: String,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emission: [f32; 3],
    #[serde(default = "one")]
    pub emission_strength: f32,
    pub base_color_tex: Option<usize>,
    pub normal_tex: Option<usize>,
    #[serde(default)]
    pub metal_rough_tex: Option<usize>,
    #[serde(default)]
    pub emission_tex: Option<usize>,
    #[serde(default = "one")]
    pub normal_strength: f32,
    #[serde(default)]
    pub double_sided: bool,
    /// Optional shader node tree; when present it drives the values above.
    #[serde(default)]
    pub nodes: Option<NodeTree>,
    /// 0.5.0 Principled extras (subsurface, sheen, coat, anisotropy, transmission/IOR, volume,
    /// procedural textures). Missing in older files = defaults.
    #[serde(default, skip_serializing_if = "crate::v5::shade::PrincipledExt::is_default")]
    pub ext: crate::v5::shade::PrincipledExt,
}

impl Default for Material {
    fn default() -> Self {
        Material {
            name: "Material".into(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emission: [0.0; 3],
            emission_strength: 1.0,
            base_color_tex: None,
            normal_tex: None,
            metal_rough_tex: None,
            emission_tex: None,
            normal_strength: 1.0,
            double_sided: false,
            nodes: None,
            ext: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ImageTex {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// RGBA8 pixels.
    #[serde(with = "crate::project::b64")]
    pub rgba: std::sync::Arc<Vec<u8>>,
    /// 0.4.0: full linear radiance of an .hdr/.exr image as Radiance RGBE (4 bytes per pixel);
    /// empty for ordinary 8-bit images (and in files from 0.3.0 and older).
    #[serde(default, with = "crate::project::b64", skip_serializing_if = "arc_empty")]
    pub hdr_rgbe: std::sync::Arc<Vec<u8>>,
}

fn arc_empty(v: &std::sync::Arc<Vec<u8>>) -> bool {
    v.is_empty()
}

impl ImageTex {
    pub fn from_bytes(name: &str, bytes: &[u8]) -> anyhow::Result<Self> {
        if crate::hdri::is_hdr(bytes, "") {
            let (w, h, px) = crate::hdri::decode_linear(bytes)?;
            return Ok(ImageTex { name: name.into(), width: w, height: h, rgba: std::sync::Arc::new(crate::hdri::preview_rgba(&px)), hdr_rgbe: std::sync::Arc::new(crate::hdri::encode_rgbe(&px)) });
        }
        let img = image::load_from_memory(bytes)?.to_rgba8();
        Ok(ImageTex { name: name.into(), width: img.width(), height: img.height(), rgba: std::sync::Arc::new(img.into_raw()), hdr_rgbe: Default::default() })
    }
    pub fn new_blank(name: &str, w: u32, h: u32, color: [u8; 4]) -> Self {
        ImageTex { name: name.into(), width: w, height: h, rgba: std::sync::Arc::new(color.repeat((w * h) as usize)), hdr_rgbe: Default::default() }
    }
    pub fn from_rgba(name: &str, w: u32, h: u32, rgba: Vec<u8>) -> Self {
        ImageTex { name: name.into(), width: w, height: h, rgba: std::sync::Arc::new(rgba), hdr_rgbe: Default::default() }
    }
    pub fn is_hdr(&self) -> bool {
        self.hdr_rgbe.len() == (self.width * self.height * 4) as usize && !self.hdr_rgbe.is_empty()
    }
    /// Linear RGB at (u, v): the float radiance for HDR images, sRGB-decoded pixels otherwise.
    pub fn sample_linear(&self, u: f32, v: f32) -> [f32; 3] {
        if self.width == 0 || self.height == 0 {
            return [1.0; 3];
        }
        let x = ((u.rem_euclid(1.0)) * self.width as f32) as u32 % self.width;
        let y = (((1.0 - v).rem_euclid(1.0)) * self.height as f32) as u32 % self.height;
        let i = ((y * self.width + x) * 4) as usize;
        if self.is_hdr() {
            let p = &self.hdr_rgbe;
            return crate::hdri::from_rgbe([p[i], p[i + 1], p[i + 2], p[i + 3]]);
        }
        std::array::from_fn(|k| crate::hdri::srgb_to_lin(self.rgba[i + k] as f32 / 255.0))
    }
    pub fn to_png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        use image::ImageEncoder;
        let _ = enc.write_image(&self.rgba, self.width, self.height, image::ExtendedColorType::Rgba8);
        out
    }
    pub fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        if self.width == 0 || self.height == 0 {
            return [1.0; 4];
        }
        let x = ((u.rem_euclid(1.0)) * self.width as f32) as u32 % self.width;
        let y = (((1.0 - v).rem_euclid(1.0)) * self.height as f32) as u32 % self.height;
        let i = ((y * self.width + x) * 4) as usize;
        std::array::from_fn(|k| self.rgba[i + k] as f32 / 255.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Collection {
    pub name: String,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Units {
    Meters,
    /// Roblox studs (1 stud = 0.28 m).
    Studs,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Scene {
    pub objects: Vec<Object>,
    pub materials: Vec<Material>,
    pub images: Vec<ImageTex>,
    pub actions: Vec<Action>,
    pub collections: Vec<Collection>,
    pub frame: f32,
    pub frame_start: i32,
    pub frame_end: i32,
    pub fps: f32,
    pub next_id: u64,
    pub active: Option<u64>,
    pub selected: Vec<u64>,
    pub world_color: [f32; 3],
    pub units: Units,
    pub active_camera: Option<u64>,
    #[serde(default)]
    pub cursor: Vec3,
    /// Physics world settings (0.3.0).
    #[serde(default)]
    pub physics: crate::physics::PhysicsWorld,
    /// World lighting: HDRI and strength (0.3.0; `world_color` stays the base color).
    #[serde(default)]
    pub world: crate::render::World,
    /// Render engine settings (0.3.0).
    #[serde(default)]
    pub render: crate::render::RenderConfig,
    /// 0.5.0: F-curve modifiers, NLA blend modes, pose library.
    #[serde(default, skip_serializing_if = "crate::v5::anim5::Anim5::is_empty")]
    pub anim5: crate::v5::anim5::Anim5,
    /// 0.5.0: compositor node graph (runs after a render when enabled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compositor: Option<crate::v5::compositor::CompTree>,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            objects: vec![],
            materials: vec![Material::default()],
            images: vec![],
            actions: vec![],
            collections: vec![Collection { name: "Collection".into(), visible: true }],
            frame: 1.0,
            frame_start: 1,
            frame_end: 120,
            fps: 24.0,
            next_id: 1,
            active: None,
            selected: vec![],
            world_color: [0.05, 0.05, 0.06],
            units: Units::Meters,
            active_camera: None,
            cursor: Vec3::ZERO,
            physics: Default::default(),
            world: Default::default(),
            render: Default::default(),
            anim5: Default::default(),
            compositor: None,
        }
    }
}

impl Scene {
    /// Blender-like startup scene: cube, light, camera.
    pub fn startup() -> Self {
        let mut s = Scene::default();
        let cube = s.add_object("Cube", ObjectData::Mesh(crate::primitives::cube(2.0)));
        s.object_mut(cube).unwrap().materials = vec![0];
        let l = s.add_object("Light", ObjectData::Light(Light::default()));
        s.object_mut(l).unwrap().xf.loc = Vec3::new(4.1, 1.0, 5.9);
        let c = s.add_object("Camera", ObjectData::Camera(Camera::default()));
        {
            let o = s.object_mut(c).unwrap();
            o.xf.loc = Vec3::new(7.36, -6.93, 4.96);
            o.xf.rot = Vec3::new(63.6f32.to_radians(), 0.0, 46.7f32.to_radians());
        }
        s.active_camera = Some(c);
        s.active = Some(cube);
        s.selected = vec![cube];
        s
    }

    pub fn add_object(&mut self, name: &str, data: ObjectData) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let name = self.unique_name(name);
        self.objects.push(Object {
            id,
            name,
            data,
            xf: Transform::default(),
            parent: None,
            parent_bone: None,
            materials: vec![],
            modifiers: vec![],
            constraints: vec![],
            pose: vec![],
            anim: AnimData::default(),
            particles: None,
            collection: 0,
            visible: true,
            rigid_body: None,
            softbody: None,
            collision: None,
            xf_cache: None,
            sim_cache: None,
            drivers: vec![],
            ext5: None,
            constraints5: vec![],
        });
        id
    }

    pub fn unique_name(&self, base: &str) -> String {
        if !self.objects.iter().any(|o| o.name == base) {
            return base.to_string();
        }
        for i in 1.. {
            let n = format!("{base}.{i:03}");
            if !self.objects.iter().any(|o| o.name == n) {
                return n;
            }
        }
        unreachable!()
    }

    pub fn object(&self, id: u64) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }
    pub fn object_mut(&mut self, id: u64) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id)
    }
    pub fn by_name(&self, name: &str) -> Option<&Object> {
        self.objects.iter().find(|o| o.name == name)
    }
    pub fn id_of(&self, name: &str) -> Option<u64> {
        self.by_name(name).map(|o| o.id)
    }
    pub fn active_object(&self) -> Option<&Object> {
        self.active.and_then(|id| self.object(id))
    }
    pub fn active_object_mut(&mut self) -> Option<&mut Object> {
        let id = self.active?;
        self.object_mut(id)
    }

    pub fn remove_object(&mut self, id: u64) {
        let parent_of_removed = self.object(id).and_then(|o| o.parent);
        self.objects.retain(|o| o.id != id);
        for o in &mut self.objects {
            if o.parent == Some(id) {
                o.parent = parent_of_removed;
                o.parent_bone = None;
            }
            o.modifiers.retain(|m| m.kind.references() != Some(id));
            o.constraints.retain(|c| constraint_target(c) != Some(id));
            o.constraints5.retain(|c| c.target() != Some(id));
        }
        self.selected.retain(|&s| s != id);
        if self.active == Some(id) {
            self.active = self.selected.first().copied();
        }
        if self.active_camera == Some(id) {
            self.active_camera = None;
        }
    }

    /// World matrix (rest transforms + parenting; animation applied by eval).
    pub fn world_matrix(&self, id: u64) -> Mat4 {
        let mut m = Mat4::IDENTITY;
        let mut cur = self.object(id);
        let mut guard = 0;
        while let Some(o) = cur {
            m = o.xf.matrix() * m;
            cur = o.parent.and_then(|p| self.object(p));
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        m
    }

    pub fn add_material(&mut self, mut m: Material) -> usize {
        if self.materials.iter().any(|x| x.name == m.name) {
            m.name = format!("{}.{:03}", m.name, self.materials.len());
        }
        self.materials.push(m);
        self.materials.len() - 1
    }

    pub fn unit_scale(&self) -> f32 {
        match self.units {
            Units::Meters => 1.0,
            Units::Studs => 0.28,
        }
    }

    pub fn children(&self, id: u64) -> Vec<u64> {
        self.objects.iter().filter(|o| o.parent == Some(id)).map(|o| o.id).collect()
    }

    /// Ordered so parents precede children.
    pub fn hierarchy_order(&self) -> Vec<u64> {
        let mut out = Vec::new();
        fn rec(s: &Scene, id: u64, out: &mut Vec<u64>) {
            out.push(id);
            for c in s.children(id) {
                if !out.contains(&c) {
                    rec(s, c, out);
                }
            }
        }
        for o in &self.objects {
            if o.parent.map(|p| self.object(p).is_none()).unwrap_or(true) {
                rec(self, o.id, &mut out);
            }
        }
        for o in &self.objects {
            if !out.contains(&o.id) {
                out.push(o.id);
            }
        }
        out
    }

    pub fn total_tris(&self) -> usize {
        self.objects.iter().filter_map(|o| o.mesh()).map(|m| m.tri_count()).sum()
    }
}

pub fn constraint_target(c: &Constraint) -> Option<u64> {
    match c {
        Constraint::CopyLocation { target, .. }
        | Constraint::CopyRotation { target, .. }
        | Constraint::CopyScale { target, .. }
        | Constraint::TrackTo { target, .. }
        | Constraint::Ik { target, .. } => Some(*target),
        Constraint::LimitLocation { .. } => None,
    }
}
