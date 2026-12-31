//! Geometry nodes (0.3.0): a node graph evaluated as a modifier.
//!
//! Geometry flows through geometry sockets (mesh, point cloud, instances). Field sockets (float,
//! vector, bool, int) are evaluated lazily per element in the context of the geometry node that
//! asks for them, like Blender: e.g. a Position node plugged into Set Position's Offset gives every
//! vertex its own position. Distribute Points on Faces publishes Normal and Rotation fields as
//! attributes on its points, so Instance on Points can read them.
use crate::mesh::{Face, Mesh};
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[path = "geonodes_v5.rs"]
mod geonodes_v5;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum SockType {
    Geometry,
    Float,
    Int,
    Bool,
    Vector,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum GVal {
    F(f32),
    I(i32),
    B(bool),
    V(Vec3),
}

impl GVal {
    pub fn as_f(&self) -> f32 {
        match *self {
            GVal::F(x) => x,
            GVal::I(i) => i as f32,
            GVal::B(b) => b as i32 as f32,
            GVal::V(v) => (v.x + v.y + v.z) / 3.0,
        }
    }
    pub fn as_v(&self) -> Vec3 {
        match *self {
            GVal::V(v) => v,
            other => Vec3::splat(other.as_f()),
        }
    }
    pub fn from_json(t: SockType, v: &serde_json::Value) -> Option<GVal> {
        Some(match t {
            SockType::Float => GVal::F(v.as_f64()? as f32),
            SockType::Int => GVal::I(v.as_f64()? as i32),
            SockType::Bool => GVal::B(v.as_bool().or_else(|| v.as_f64().map(|x| x != 0.0))?),
            SockType::Vector => match v.as_array() {
                Some(a) if a.len() >= 3 => GVal::V(Vec3::new(a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32)),
                _ => GVal::V(Vec3::splat(v.as_f64()? as f32)),
            },
            SockType::Geometry => return None,
        })
    }
    pub fn to_json(&self) -> serde_json::Value {
        match *self {
            GVal::F(x) => serde_json::json!(x),
            GVal::I(x) => serde_json::json!(x),
            GVal::B(x) => serde_json::json!(x),
            GVal::V(v) => serde_json::json!(v.to_array()),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MathOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
    Minimum,
    Maximum,
    Modulo,
    Sine,
    Cosine,
    Absolute,
    Sqrt,
    MultiplyAdd,
    Floor,
    Fract,
    Snap,
    LessThan,
    GreaterThan,
}

impl MathOp {
    pub const ALL: [MathOp; 18] = [MathOp::Add, MathOp::Subtract, MathOp::Multiply, MathOp::Divide, MathOp::Power, MathOp::Minimum, MathOp::Maximum, MathOp::Modulo, MathOp::Sine, MathOp::Cosine, MathOp::Absolute, MathOp::Sqrt, MathOp::MultiplyAdd, MathOp::Floor, MathOp::Fract, MathOp::Snap, MathOp::LessThan, MathOp::GreaterThan];
    pub fn parse(s: &str) -> Option<MathOp> {
        let s = s.to_ascii_lowercase().replace(['_', ' '], "");
        MathOp::ALL.iter().copied().find(|o| format!("{o:?}").to_ascii_lowercase() == s).or(match s.as_str() {
            "sub" => Some(MathOp::Subtract),
            "mul" => Some(MathOp::Multiply),
            "div" => Some(MathOp::Divide),
            "pow" => Some(MathOp::Power),
            "min" => Some(MathOp::Minimum),
            "max" => Some(MathOp::Maximum),
            "mod" => Some(MathOp::Modulo),
            "sin" => Some(MathOp::Sine),
            "cos" => Some(MathOp::Cosine),
            "abs" => Some(MathOp::Absolute),
            _ => None,
        })
    }
    fn apply(self, a: f32, b: f32, c: f32) -> f32 {
        match self {
            MathOp::Add => a + b,
            MathOp::Subtract => a - b,
            MathOp::Multiply => a * b,
            MathOp::Divide => if b != 0.0 { a / b } else { 0.0 },
            MathOp::Power => a.powf(b),
            MathOp::Minimum => a.min(b),
            MathOp::Maximum => a.max(b),
            MathOp::Modulo => if b != 0.0 { a % b } else { 0.0 },
            MathOp::Sine => a.sin(),
            MathOp::Cosine => a.cos(),
            MathOp::Absolute => a.abs(),
            MathOp::Sqrt => a.max(0.0).sqrt(),
            MathOp::MultiplyAdd => a * b + c,
            MathOp::Floor => a.floor(),
            MathOp::Fract => a - a.floor(),
            MathOp::Snap => if b != 0.0 { (a / b).floor() * b } else { a },
            MathOp::LessThan => (a < b) as i32 as f32,
            MathOp::GreaterThan => (a > b) as i32 as f32,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum VecOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Scale,
    Cross,
    Dot,
    Length,
    Distance,
    Normalize,
    Minimum,
    Maximum,
}

impl VecOp {
    pub const ALL: [VecOp; 12] = [VecOp::Add, VecOp::Subtract, VecOp::Multiply, VecOp::Divide, VecOp::Scale, VecOp::Cross, VecOp::Dot, VecOp::Length, VecOp::Distance, VecOp::Normalize, VecOp::Minimum, VecOp::Maximum];
    pub fn parse(s: &str) -> Option<VecOp> {
        let s = s.to_ascii_lowercase().replace(['_', ' '], "");
        VecOp::ALL.iter().copied().find(|o| format!("{o:?}").to_ascii_lowercase() == s).or(match s.as_str() {
            "crossproduct" => Some(VecOp::Cross),
            "dotproduct" => Some(VecOp::Dot),
            _ => None,
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum RandType {
    Float,
    Vector,
    Int,
    Bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum GeoNodeKind {
    GroupInput,
    GroupOutput,
    MeshCube,
    MeshUvSphere,
    MeshIcoSphere,
    MeshCylinder,
    MeshCone,
    MeshGrid,
    MeshLine,
    Transform,
    SetPosition,
    JoinGeometry,
    InstanceOnPoints,
    DistributePointsOnFaces,
    RealizeInstances,
    MeshToPoints,
    Subdivide,
    SubdivisionSurface,
    ExtrudeMesh,
    MergeByDistance,
    Math { op: MathOp },
    VectorMath { op: VecOp },
    RandomValue { data: RandType },
    Position,
    Normal,
    Index,
    Value,
    Vector,
    CombineXyz,
    SeparateXyz,
    // ---- 0.5.0
    /// Curve primitives
    CurveLine,
    CurveCircle,
    ResampleCurve,
    CurveToMesh,
    MeshToCurve,
    FillCurve,
    MeshBoolean { op: crate::csg::BoolOp },
    /// Voxel remesh of the mesh (Mesh to Volume + Volume to Mesh in one node)
    VoxelRemesh,
    MeshToVolume,
    PointsToVolume,
    VolumeToMesh,
    DeleteGeometry,
    SeparateGeometry,
    /// Switch between two geometries (`field` false) or two vector fields (`field` true)
    Switch { field: bool },
    Compare { op: CmpOp },
    BooleanMath { op: BoolMathOp },
    MapRange,
    NoiseTexture,
    VoronoiTexture,
    Raycast,
    GeometryProximity,
    SampleIndex,
    CaptureAttribute,
    StoreNamedAttribute { name: String },
    NamedAttribute { name: String },
    SceneTime,
    /// Repeat zone: runs `body` (its Group Input is the previous iteration's geometry) N times
    Repeat { body: Box<GeoTree> },
    /// Simulation zone: `body` advances the state one frame; cached per frame
    Simulation { body: Box<GeoTree> },
    /// Node group from the tree's library (geometry in, geometry out)
    Group { name: String },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum CmpOp {
    LessThan,
    LessEqual,
    GreaterThan,
    GreaterEqual,
    Equal,
    NotEqual,
}

impl CmpOp {
    pub fn parse(s: &str) -> Option<CmpOp> {
        Some(match s.to_ascii_lowercase().replace(['_', ' '], "").as_str() {
            "lessthan" | "lt" | "<" => CmpOp::LessThan,
            "lessequal" | "le" | "<=" => CmpOp::LessEqual,
            "greaterthan" | "gt" | ">" => CmpOp::GreaterThan,
            "greaterequal" | "ge" | ">=" => CmpOp::GreaterEqual,
            "equal" | "eq" | "==" => CmpOp::Equal,
            "notequal" | "ne" | "!=" => CmpOp::NotEqual,
            _ => return None,
        })
    }
    fn apply(self, a: f32, b: f32, eps: f32) -> bool {
        match self {
            CmpOp::LessThan => a < b,
            CmpOp::LessEqual => a <= b,
            CmpOp::GreaterThan => a > b,
            CmpOp::GreaterEqual => a >= b,
            CmpOp::Equal => (a - b).abs() <= eps,
            CmpOp::NotEqual => (a - b).abs() > eps,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BoolMathOp {
    And,
    Or,
    Not,
    Nand,
    Nor,
    Xor,
    Xnor,
}

impl BoolMathOp {
    pub fn parse(s: &str) -> Option<BoolMathOp> {
        Some(match s.to_ascii_lowercase().as_str() {
            "and" => BoolMathOp::And,
            "or" => BoolMathOp::Or,
            "not" => BoolMathOp::Not,
            "nand" => BoolMathOp::Nand,
            "nor" => BoolMathOp::Nor,
            "xor" => BoolMathOp::Xor,
            "xnor" => BoolMathOp::Xnor,
            _ => return None,
        })
    }
}

pub struct SockSpec {
    pub name: &'static str,
    pub ty: SockType,
    pub default: Option<GVal>,
}
const fn s(name: &'static str, ty: SockType, default: Option<GVal>) -> SockSpec {
    SockSpec { name, ty, default }
}
use SockType::*;

/// Unlinked field sockets that default to an implicit field rather than a constant.
pub fn implicit_field(kind: &GeoNodeKind, socket: &str) -> Option<&'static str> {
    match (kind, socket) {
        (GeoNodeKind::SetPosition, "Position") => Some("position"),
        (GeoNodeKind::RandomValue { .. }, "ID") => Some("index"),
        (GeoNodeKind::NoiseTexture | GeoNodeKind::VoronoiTexture, "Vector") => Some("position"),
        (GeoNodeKind::Raycast | GeoNodeKind::GeometryProximity, "Source Position") => Some("position"),
        _ => None,
    }
}

impl GeoNodeKind {
    pub const ALL_NAMES: [&'static str; 59] = [
        "GroupInput", "GroupOutput", "MeshCube", "MeshUvSphere", "MeshIcoSphere", "MeshCylinder", "MeshCone", "MeshGrid", "MeshLine", "Transform", "SetPosition", "JoinGeometry", "InstanceOnPoints",
        "DistributePointsOnFaces", "RealizeInstances", "MeshToPoints", "Subdivide", "SubdivisionSurface", "ExtrudeMesh", "MergeByDistance", "Math", "VectorMath", "RandomValue", "Position", "Normal", "Index",
        "Value", "Vector", "CombineXyz", "SeparateXyz", "CurveLine", "CurveCircle", "ResampleCurve", "CurveToMesh", "MeshToCurve", "FillCurve", "MeshBoolean", "VoxelRemesh", "MeshToVolume",
        "PointsToVolume", "VolumeToMesh", "DeleteGeometry", "SeparateGeometry", "Switch", "Compare", "BooleanMath", "MapRange", "NoiseTexture", "VoronoiTexture", "Raycast", "GeometryProximity", "SampleIndex",
        "CaptureAttribute", "StoreNamedAttribute", "NamedAttribute", "SceneTime", "Repeat", "Simulation", "Group",
    ];

    /// Parse a node type name (Blender-ish names accepted: "Mesh Cube", "cube", "set_position", ...).
    pub fn parse(name: &str, op: Option<&str>) -> Option<GeoNodeKind> {
        let n = name.to_ascii_lowercase().replace(['_', ' ', '-'], "");
        let n = n.strip_prefix("geometrynode").unwrap_or(&n).to_string();
        Some(match n.as_str() {
            "groupinput" | "input" => GeoNodeKind::GroupInput,
            "groupoutput" | "output" => GeoNodeKind::GroupOutput,
            "meshcube" | "cube" => GeoNodeKind::MeshCube,
            "meshuvsphere" | "uvsphere" | "sphere" => GeoNodeKind::MeshUvSphere,
            "meshicosphere" | "icosphere" => GeoNodeKind::MeshIcoSphere,
            "meshcylinder" | "cylinder" => GeoNodeKind::MeshCylinder,
            "meshcone" | "cone" => GeoNodeKind::MeshCone,
            "meshgrid" | "grid" => GeoNodeKind::MeshGrid,
            "meshline" | "line" => GeoNodeKind::MeshLine,
            "transform" | "transformgeometry" => GeoNodeKind::Transform,
            "setposition" => GeoNodeKind::SetPosition,
            "joingeometry" | "join" => GeoNodeKind::JoinGeometry,
            "instanceonpoints" => GeoNodeKind::InstanceOnPoints,
            "distributepointsonfaces" | "distribute" | "distributepoints" => GeoNodeKind::DistributePointsOnFaces,
            "realizeinstances" | "realize" => GeoNodeKind::RealizeInstances,
            "meshtopoints" => GeoNodeKind::MeshToPoints,
            "subdivide" | "subdividemesh" => GeoNodeKind::Subdivide,
            "subdivisionsurface" | "subsurf" => GeoNodeKind::SubdivisionSurface,
            "extrudemesh" | "extrude" => GeoNodeKind::ExtrudeMesh,
            "mergebydistance" | "merge" => GeoNodeKind::MergeByDistance,
            "math" => GeoNodeKind::Math { op: op.and_then(MathOp::parse).unwrap_or(MathOp::Add) },
            "vectormath" => GeoNodeKind::VectorMath { op: op.and_then(VecOp::parse).unwrap_or(VecOp::Add) },
            "randomvalue" | "random" => GeoNodeKind::RandomValue {
                data: match op.map(|o| o.to_ascii_lowercase()) {
                    Some(o) if o.starts_with("vec") => RandType::Vector,
                    Some(o) if o.starts_with("int") => RandType::Int,
                    Some(o) if o.starts_with("bool") => RandType::Bool,
                    _ => RandType::Float,
                },
            },
            "position" | "inputposition" => GeoNodeKind::Position,
            "normal" | "inputnormal" => GeoNodeKind::Normal,
            "index" | "inputindex" => GeoNodeKind::Index,
            "value" => GeoNodeKind::Value,
            "vector" => GeoNodeKind::Vector,
            "combinexyz" => GeoNodeKind::CombineXyz,
            "separatexyz" => GeoNodeKind::SeparateXyz,
            "curveline" => GeoNodeKind::CurveLine,
            "curvecircle" | "circle" => GeoNodeKind::CurveCircle,
            "resamplecurve" | "resample" => GeoNodeKind::ResampleCurve,
            "curvetomesh" => GeoNodeKind::CurveToMesh,
            "meshtocurve" => GeoNodeKind::MeshToCurve,
            "fillcurve" => GeoNodeKind::FillCurve,
            "meshboolean" | "boolean" => GeoNodeKind::MeshBoolean {
                op: match op.map(|o| o.to_ascii_lowercase()) {
                    Some(o) if o.starts_with("uni") => crate::csg::BoolOp::Union,
                    Some(o) if o.starts_with("int") => crate::csg::BoolOp::Intersect,
                    _ => crate::csg::BoolOp::Difference,
                },
            },
            "voxelremesh" | "remesh" => GeoNodeKind::VoxelRemesh,
            "meshtovolume" => GeoNodeKind::MeshToVolume,
            "pointstovolume" => GeoNodeKind::PointsToVolume,
            "volumetomesh" => GeoNodeKind::VolumeToMesh,
            "deletegeometry" | "delete" => GeoNodeKind::DeleteGeometry,
            "separategeometry" | "separate" => GeoNodeKind::SeparateGeometry,
            "switch" => GeoNodeKind::Switch { field: matches!(op.map(|o| o.to_ascii_lowercase()).as_deref(), Some("field" | "vector" | "float")) },
            "compare" => GeoNodeKind::Compare { op: op.and_then(CmpOp::parse).unwrap_or(CmpOp::GreaterThan) },
            "booleanmath" => GeoNodeKind::BooleanMath { op: op.and_then(BoolMathOp::parse).unwrap_or(BoolMathOp::And) },
            "maprange" => GeoNodeKind::MapRange,
            "noisetexture" | "noise" => GeoNodeKind::NoiseTexture,
            "voronoitexture" | "voronoi" => GeoNodeKind::VoronoiTexture,
            "raycast" => GeoNodeKind::Raycast,
            "geometryproximity" | "proximity" => GeoNodeKind::GeometryProximity,
            "sampleindex" => GeoNodeKind::SampleIndex,
            "captureattribute" | "capture" => GeoNodeKind::CaptureAttribute,
            "storenamedattribute" | "store" => GeoNodeKind::StoreNamedAttribute { name: op.unwrap_or("attribute").to_string() },
            "namedattribute" => GeoNodeKind::NamedAttribute { name: op.unwrap_or("attribute").to_string() },
            "scenetime" | "time" => GeoNodeKind::SceneTime,
            "repeat" | "repeatzone" => GeoNodeKind::Repeat { body: Box::new(GeoTree::new_default()) },
            "simulation" | "simulationzone" => GeoNodeKind::Simulation { body: Box::new(GeoTree::new_default()) },
            "group" | "nodegroup" => GeoNodeKind::Group { name: op.unwrap_or("Group").to_string() },
            _ => return None,
        })
    }

    pub fn title(&self) -> String {
        match self {
            GeoNodeKind::Math { op } => format!("Math ({op:?})"),
            GeoNodeKind::VectorMath { op } => format!("Vector Math ({op:?})"),
            GeoNodeKind::RandomValue { data } => format!("Random Value ({data:?})"),
            GeoNodeKind::MeshBoolean { op } => format!("Mesh Boolean ({op:?})"),
            GeoNodeKind::Compare { op } => format!("Compare ({op:?})"),
            GeoNodeKind::BooleanMath { op } => format!("Boolean Math ({op:?})"),
            GeoNodeKind::Switch { field } => if *field { "Switch (Field)".into() } else { "Switch".into() },
            GeoNodeKind::StoreNamedAttribute { name } => format!("Store Named Attribute ({name})"),
            GeoNodeKind::NamedAttribute { name } => format!("Named Attribute ({name})"),
            GeoNodeKind::Repeat { .. } => "Repeat Zone".into(),
            GeoNodeKind::Simulation { .. } => "Simulation Zone".into(),
            GeoNodeKind::Group { name } => format!("Group ({name})"),
            k => {
                let n = format!("{k:?}");
                let mut out = String::new();
                for (i, c) in n.chars().enumerate() {
                    if i > 0 && c.is_uppercase() {
                        out.push(' ');
                    }
                    out.push(c);
                }
                out.replace("Uv", "UV").replace("Xyz", "XYZ")
            }
        }
    }

    pub fn inputs(&self) -> Vec<SockSpec> {
        let f = |x: f32| Some(GVal::F(x));
        let i = |x: i32| Some(GVal::I(x));
        let v = |x: f32, y: f32, z: f32| Some(GVal::V(Vec3::new(x, y, z)));
        let t = Some(GVal::B(true));
        match self {
            GeoNodeKind::GroupInput => vec![],
            GeoNodeKind::GroupOutput => vec![s("Geometry", Geometry, None)],
            GeoNodeKind::MeshCube => vec![s("Size", Vector, v(1.0, 1.0, 1.0))],
            GeoNodeKind::MeshUvSphere => vec![s("Segments", Int, i(32)), s("Rings", Int, i(16)), s("Radius", Float, f(1.0))],
            GeoNodeKind::MeshIcoSphere => vec![s("Radius", Float, f(1.0)), s("Subdivisions", Int, i(1))],
            GeoNodeKind::MeshCylinder => vec![s("Vertices", Int, i(32)), s("Radius", Float, f(1.0)), s("Depth", Float, f(2.0))],
            GeoNodeKind::MeshCone => vec![s("Vertices", Int, i(32)), s("Radius Top", Float, f(0.0)), s("Radius Bottom", Float, f(1.0)), s("Depth", Float, f(2.0))],
            GeoNodeKind::MeshGrid => vec![s("Size X", Float, f(1.0)), s("Size Y", Float, f(1.0)), s("Vertices X", Int, i(3)), s("Vertices Y", Int, i(3))],
            GeoNodeKind::MeshLine => vec![s("Count", Int, i(10)), s("Offset", Vector, v(0.0, 0.0, 1.0))],
            GeoNodeKind::Transform => vec![s("Geometry", Geometry, None), s("Translation", Vector, v(0.0, 0.0, 0.0)), s("Rotation", Vector, v(0.0, 0.0, 0.0)), s("Scale", Vector, v(1.0, 1.0, 1.0))],
            GeoNodeKind::SetPosition => vec![s("Geometry", Geometry, None), s("Selection", Bool, t), s("Position", Vector, None), s("Offset", Vector, v(0.0, 0.0, 0.0))],
            GeoNodeKind::JoinGeometry => vec![s("Geometry", Geometry, None)],
            GeoNodeKind::InstanceOnPoints => vec![s("Points", Geometry, None), s("Selection", Bool, t), s("Instance", Geometry, None), s("Rotation", Vector, v(0.0, 0.0, 0.0)), s("Scale", Vector, v(1.0, 1.0, 1.0))],
            GeoNodeKind::DistributePointsOnFaces => vec![s("Mesh", Geometry, None), s("Selection", Bool, t), s("Density", Float, f(10.0)), s("Seed", Int, i(0))],
            GeoNodeKind::RealizeInstances => vec![s("Geometry", Geometry, None)],
            GeoNodeKind::MeshToPoints => vec![s("Mesh", Geometry, None), s("Selection", Bool, t)],
            GeoNodeKind::Subdivide => vec![s("Mesh", Geometry, None), s("Level", Int, i(1))],
            GeoNodeKind::SubdivisionSurface => vec![s("Mesh", Geometry, None), s("Level", Int, i(1))],
            GeoNodeKind::ExtrudeMesh => vec![s("Mesh", Geometry, None), s("Selection", Bool, t), s("Offset Scale", Float, f(1.0)), s("Individual", Bool, t)],
            GeoNodeKind::MergeByDistance => vec![s("Geometry", Geometry, None), s("Selection", Bool, t), s("Distance", Float, f(0.001))],
            GeoNodeKind::Math { .. } => vec![s("A", Float, f(0.5)), s("B", Float, f(0.5)), s("C", Float, f(0.0))],
            GeoNodeKind::VectorMath { .. } => vec![s("A", Vector, v(0.0, 0.0, 0.0)), s("B", Vector, v(0.0, 0.0, 0.0)), s("Scale", Float, f(1.0))],
            GeoNodeKind::RandomValue { data } => {
                let (mn, mx) = match data {
                    RandType::Vector => (v(0.0, 0.0, 0.0), v(1.0, 1.0, 1.0)),
                    RandType::Int => (i(0), i(100)),
                    _ => (f(0.0), f(1.0)),
                };
                let ty = if *data == RandType::Vector { Vector } else { Float };
                vec![s("Min", ty, mn), s("Max", ty, mx), s("Probability", Float, f(0.5)), s("ID", Int, None), s("Seed", Int, i(0))]
            }
            GeoNodeKind::Position | GeoNodeKind::Normal | GeoNodeKind::Index => vec![],
            GeoNodeKind::Value => vec![s("Value", Float, f(0.0))],
            GeoNodeKind::Vector => vec![s("Vector", Vector, v(0.0, 0.0, 0.0))],
            GeoNodeKind::CombineXyz => vec![s("X", Float, f(0.0)), s("Y", Float, f(0.0)), s("Z", Float, f(0.0))],
            GeoNodeKind::SeparateXyz => vec![s("Vector", Vector, v(0.0, 0.0, 0.0))],
            GeoNodeKind::CurveLine => vec![s("Start", Vector, v(0.0, 0.0, 0.0)), s("End", Vector, v(0.0, 0.0, 1.0))],
            GeoNodeKind::CurveCircle => vec![s("Resolution", Int, i(32)), s("Radius", Float, f(1.0))],
            GeoNodeKind::ResampleCurve => vec![s("Curve", Geometry, None), s("Count", Int, i(10))],
            GeoNodeKind::CurveToMesh => vec![s("Curve", Geometry, None), s("Profile Curve", Geometry, None), s("Fill Caps", Bool, Some(GVal::B(false)))],
            GeoNodeKind::MeshToCurve => vec![s("Mesh", Geometry, None)],
            GeoNodeKind::FillCurve => vec![s("Curve", Geometry, None)],
            GeoNodeKind::MeshBoolean { .. } => vec![s("Mesh 1", Geometry, None), s("Mesh 2", Geometry, None)],
            GeoNodeKind::VoxelRemesh => vec![s("Mesh", Geometry, None), s("Voxel Size", Float, f(0.1))],
            GeoNodeKind::MeshToVolume => vec![s("Mesh", Geometry, None), s("Voxel Size", Float, f(0.1))],
            GeoNodeKind::PointsToVolume => vec![s("Points", Geometry, None), s("Radius", Float, f(0.5)), s("Voxel Size", Float, f(0.1))],
            GeoNodeKind::VolumeToMesh => vec![s("Volume", Geometry, None), s("Threshold", Float, f(0.0))],
            GeoNodeKind::DeleteGeometry => vec![s("Geometry", Geometry, None), s("Selection", Bool, Some(GVal::B(false))), s("Faces", Bool, Some(GVal::B(false)))],
            GeoNodeKind::SeparateGeometry => vec![s("Geometry", Geometry, None), s("Selection", Bool, t)],
            GeoNodeKind::Switch { field } => {
                if *field {
                    vec![s("Switch", Bool, Some(GVal::B(false))), s("False", Vector, v(0.0, 0.0, 0.0)), s("True", Vector, v(0.0, 0.0, 0.0))]
                } else {
                    vec![s("Switch", Bool, Some(GVal::B(false))), s("False", Geometry, None), s("True", Geometry, None)]
                }
            }
            GeoNodeKind::Compare { .. } => vec![s("A", Float, f(0.0)), s("B", Float, f(0.0)), s("Epsilon", Float, f(0.001))],
            GeoNodeKind::BooleanMath { .. } => vec![s("A", Bool, Some(GVal::B(false))), s("B", Bool, Some(GVal::B(false)))],
            GeoNodeKind::MapRange => vec![s("Value", Float, f(1.0)), s("From Min", Float, f(0.0)), s("From Max", Float, f(1.0)), s("To Min", Float, f(0.0)), s("To Max", Float, f(1.0)), s("Clamp", Bool, t)],
            GeoNodeKind::NoiseTexture => vec![s("Vector", Vector, None), s("Scale", Float, f(5.0)), s("Detail", Float, f(2.0)), s("Roughness", Float, f(0.5))],
            GeoNodeKind::VoronoiTexture => vec![s("Vector", Vector, None), s("Scale", Float, f(5.0)), s("Randomness", Float, f(1.0))],
            GeoNodeKind::Raycast => vec![s("Target Geometry", Geometry, None), s("Source Position", Vector, None), s("Ray Direction", Vector, v(0.0, 0.0, -1.0)), s("Ray Length", Float, f(100.0))],
            GeoNodeKind::GeometryProximity => vec![s("Target", Geometry, None), s("Source Position", Vector, None)],
            GeoNodeKind::SampleIndex => vec![s("Geometry", Geometry, None), s("Value", Vector, v(0.0, 0.0, 0.0)), s("Index", Int, i(0))],
            GeoNodeKind::CaptureAttribute => vec![s("Geometry", Geometry, None), s("Value", Vector, v(0.0, 0.0, 0.0))],
            GeoNodeKind::StoreNamedAttribute { .. } => vec![s("Geometry", Geometry, None), s("Selection", Bool, t), s("Value", Vector, v(0.0, 0.0, 0.0))],
            GeoNodeKind::NamedAttribute { .. } | GeoNodeKind::SceneTime => vec![],
            GeoNodeKind::Repeat { .. } => vec![s("Geometry", Geometry, None), s("Iterations", Int, i(1))],
            GeoNodeKind::Simulation { .. } => vec![s("Geometry", Geometry, None), s("Start Frame", Int, i(1))],
            GeoNodeKind::Group { .. } => vec![s("Geometry", Geometry, None)],
        }
    }

    pub fn outputs(&self) -> Vec<(&'static str, SockType)> {
        match self {
            GeoNodeKind::GroupInput => vec![("Geometry", Geometry)],
            GeoNodeKind::GroupOutput => vec![],
            GeoNodeKind::MeshCube | GeoNodeKind::MeshUvSphere | GeoNodeKind::MeshIcoSphere | GeoNodeKind::MeshCylinder | GeoNodeKind::MeshCone | GeoNodeKind::MeshGrid | GeoNodeKind::MeshLine => vec![("Mesh", Geometry)],
            GeoNodeKind::Transform | GeoNodeKind::SetPosition | GeoNodeKind::JoinGeometry | GeoNodeKind::RealizeInstances | GeoNodeKind::MergeByDistance => vec![("Geometry", Geometry)],
            GeoNodeKind::InstanceOnPoints => vec![("Instances", Geometry)],
            GeoNodeKind::DistributePointsOnFaces => vec![("Points", Geometry), ("Normal", Vector), ("Rotation", Vector)],
            GeoNodeKind::MeshToPoints => vec![("Points", Geometry)],
            GeoNodeKind::Subdivide | GeoNodeKind::SubdivisionSurface | GeoNodeKind::ExtrudeMesh => vec![("Mesh", Geometry)],
            GeoNodeKind::Math { .. } => vec![("Value", Float)],
            GeoNodeKind::VectorMath { .. } => vec![("Vector", Vector), ("Value", Float)],
            GeoNodeKind::RandomValue { data } => vec![("Value", if *data == RandType::Vector { Vector } else { Float })],
            GeoNodeKind::Position => vec![("Position", Vector)],
            GeoNodeKind::Normal => vec![("Normal", Vector)],
            GeoNodeKind::Index => vec![("Index", Int)],
            GeoNodeKind::Value => vec![("Value", Float)],
            GeoNodeKind::Vector => vec![("Vector", Vector)],
            GeoNodeKind::CombineXyz => vec![("Vector", Vector)],
            GeoNodeKind::SeparateXyz => vec![("X", Float), ("Y", Float), ("Z", Float)],
            GeoNodeKind::CurveLine | GeoNodeKind::CurveCircle | GeoNodeKind::ResampleCurve | GeoNodeKind::MeshToCurve => vec![("Curve", Geometry)],
            GeoNodeKind::CurveToMesh | GeoNodeKind::FillCurve | GeoNodeKind::MeshBoolean { .. } | GeoNodeKind::VoxelRemesh | GeoNodeKind::VolumeToMesh => vec![("Mesh", Geometry)],
            GeoNodeKind::MeshToVolume | GeoNodeKind::PointsToVolume => vec![("Volume", Geometry)],
            GeoNodeKind::DeleteGeometry | GeoNodeKind::StoreNamedAttribute { .. } | GeoNodeKind::Repeat { .. } | GeoNodeKind::Simulation { .. } | GeoNodeKind::Group { .. } => vec![("Geometry", Geometry)],
            GeoNodeKind::SeparateGeometry => vec![("Selection", Geometry), ("Inverted", Geometry)],
            GeoNodeKind::Switch { field } => vec![("Output", if *field { Vector } else { Geometry })],
            GeoNodeKind::Compare { .. } | GeoNodeKind::BooleanMath { .. } => vec![("Result", Bool)],
            GeoNodeKind::MapRange => vec![("Result", Float)],
            GeoNodeKind::NoiseTexture => vec![("Fac", Float), ("Color", Vector)],
            GeoNodeKind::VoronoiTexture => vec![("Distance", Float), ("Color", Vector)],
            GeoNodeKind::Raycast => vec![("Is Hit", Bool), ("Hit Position", Vector), ("Hit Normal", Vector), ("Hit Distance", Float)],
            GeoNodeKind::GeometryProximity => vec![("Position", Vector), ("Distance", Float)],
            GeoNodeKind::SampleIndex => vec![("Value", Vector)],
            GeoNodeKind::CaptureAttribute => vec![("Geometry", Geometry), ("Attribute", Vector)],
            GeoNodeKind::NamedAttribute { .. } => vec![("Attribute", Vector)],
            GeoNodeKind::SceneTime => vec![("Seconds", Float), ("Frame", Float)],
        }
    }

    fn is_field_node(&self) -> bool {
        matches!(
            self,
            GeoNodeKind::Math { .. } | GeoNodeKind::VectorMath { .. } | GeoNodeKind::RandomValue { .. } | GeoNodeKind::Position | GeoNodeKind::Normal | GeoNodeKind::Index | GeoNodeKind::Value | GeoNodeKind::Vector | GeoNodeKind::CombineXyz | GeoNodeKind::SeparateXyz
                | GeoNodeKind::Switch { field: true } | GeoNodeKind::Compare { .. } | GeoNodeKind::BooleanMath { .. } | GeoNodeKind::MapRange | GeoNodeKind::NoiseTexture | GeoNodeKind::VoronoiTexture
                | GeoNodeKind::Raycast | GeoNodeKind::GeometryProximity | GeoNodeKind::SampleIndex | GeoNodeKind::NamedAttribute { .. } | GeoNodeKind::SceneTime
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GeoNode {
    pub id: u32,
    pub kind: GeoNodeKind,
    pub pos: [f32; 2],
    /// Values of unlinked input sockets (missing = socket default).
    #[serde(default)]
    pub values: BTreeMap<String, GVal>,
}

impl GeoNode {
    pub fn value(&self, socket: &str) -> Option<GVal> {
        self.values.get(socket).copied().or_else(|| self.kind.inputs().into_iter().find(|s| s.name == socket).and_then(|s| s.default))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GeoLink {
    pub from: u32,
    pub from_socket: String,
    pub to: u32,
    pub to_socket: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct GeoTree {
    pub nodes: Vec<GeoNode>,
    pub links: Vec<GeoLink>,
    pub next_id: u32,
    /// 0.5.0: reusable node groups (geometry in, geometry out) used by Group nodes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, GeoTree>,
}

impl GeoTree {
    /// Group Input -> Group Output (passes the mesh through), like a new Geometry Nodes modifier.
    pub fn new_default() -> Self {
        let mut t = GeoTree::default();
        let i = t.add(GeoNodeKind::GroupInput, [0.0, 0.0]);
        let o = t.add(GeoNodeKind::GroupOutput, [400.0, 0.0]);
        t.links.push(GeoLink { from: i, from_socket: "Geometry".into(), to: o, to_socket: "Geometry".into() });
        t
    }
    pub fn add(&mut self, kind: GeoNodeKind, pos: [f32; 2]) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(GeoNode { id, kind, pos, values: BTreeMap::new() });
        id
    }
    pub fn node(&self, id: u32) -> Option<&GeoNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn node_mut(&mut self, id: u32) -> Option<&mut GeoNode> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }
    pub fn remove(&mut self, id: u32) {
        self.nodes.retain(|n| n.id != id);
        self.links.retain(|l| l.from != id && l.to != id);
    }
    pub fn output(&self) -> Option<&GeoNode> {
        self.nodes.iter().find(|n| n.kind == GeoNodeKind::GroupOutput)
    }
    /// Resolve a socket name (case-insensitive, or index "0","1"...).
    pub fn input_name(&self, node: u32, socket: &str) -> Option<&'static str> {
        let n = self.node(node)?;
        let ins = n.kind.inputs();
        if let Ok(k) = socket.parse::<usize>() {
            return ins.get(k).map(|s| s.name);
        }
        let alias = match socket.to_ascii_lowercase().as_str() {
            "value" | "value_000" => Some("A"),
            "value_001" => Some("B"),
            "value_002" => Some("C"),
            "vector" if matches!(n.kind, GeoNodeKind::VectorMath { .. }) => Some("A"),
            "vector_001" => Some("B"),
            _ => None,
        };
        ins.iter().find(|s| s.name.eq_ignore_ascii_case(socket)).map(|s| s.name).or_else(|| alias.and_then(|a| ins.iter().find(|s| s.name == a).map(|s| s.name)))
    }
    pub fn output_name(&self, node: u32, socket: &str) -> Option<&'static str> {
        let n = self.node(node)?;
        let outs = n.kind.outputs();
        if let Ok(k) = socket.parse::<usize>() {
            return outs.get(k).map(|s| s.0);
        }
        outs.iter().find(|s| s.0.eq_ignore_ascii_case(socket)).map(|s| s.0).or_else(|| outs.first().filter(|_| socket.is_empty()).map(|s| s.0))
    }
    /// Link output socket to input socket. Replaces an existing link into the input (except Join's multi-input).
    pub fn link(&mut self, from: u32, from_socket: &str, to: u32, to_socket: &str) -> Result<(), String> {
        let fs = self.output_name(from, from_socket).ok_or_else(|| format!("node {from} has no output '{from_socket}'"))?;
        let ts = self.input_name(to, to_socket).ok_or_else(|| format!("node {to} has no input '{to_socket}'"))?;
        if from == to || self.depends_on(from, to) {
            return Err("link would create a cycle".into());
        }
        let multi = matches!(self.node(to).map(|n| &n.kind), Some(GeoNodeKind::JoinGeometry));
        if !multi {
            self.links.retain(|l| !(l.to == to && l.to_socket == ts));
        }
        self.links.retain(|l| !(l.from == from && l.from_socket == fs && l.to == to && l.to_socket == ts));
        self.links.push(GeoLink { from, from_socket: fs.into(), to, to_socket: ts.into() });
        Ok(())
    }
    /// True if `a` (transitively) takes input from `b`.
    pub fn depends_on(&self, a: u32, b: u32) -> bool {
        let mut stack = vec![a];
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = stack.pop() {
            if n == b {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            for l in self.links.iter().filter(|l| l.to == n) {
                stack.push(l.from);
            }
        }
        false
    }
    pub fn unlink(&mut self, to: u32, to_socket: &str) -> usize {
        let before = self.links.len();
        let ts = self.input_name(to, to_socket).unwrap_or("");
        self.links.retain(|l| !(l.to == to && l.to_socket == ts));
        before - self.links.len()
    }
    fn links_into(&self, to: u32, socket: &str) -> Vec<&GeoLink> {
        self.links.iter().filter(|l| l.to == to && l.to_socket == socket).collect()
    }

    /// Serialize as a compact JSON graph (used by MCP / Python).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "nodes": self.nodes.iter().map(|n| {
                let mut v = serde_json::json!({"id": n.id, "type": format!("{:?}", n.kind).split([' ', '{']).next().unwrap_or("").to_string(), "title": n.kind.title(), "pos": n.pos});
                match &n.kind {
                    GeoNodeKind::Math { op } => v["operation"] = serde_json::json!(format!("{op:?}")),
                    GeoNodeKind::VectorMath { op } => v["operation"] = serde_json::json!(format!("{op:?}")),
                    GeoNodeKind::RandomValue { data } => v["data_type"] = serde_json::json!(format!("{data:?}")),
                    _ => {}
                }
                let vals: serde_json::Map<String, serde_json::Value> = n.values.iter().map(|(k, x)| (k.clone(), x.to_json())).collect();
                if !vals.is_empty() { v["inputs"] = serde_json::Value::Object(vals); }
                v
            }).collect::<Vec<_>>(),
            "links": self.links.iter().map(|l| serde_json::json!({"from": l.from, "from_socket": l.from_socket, "to": l.to, "to_socket": l.to_socket})).collect::<Vec<_>>(),
        })
    }

    /// Set an unlinked input's value from JSON.
    pub fn set_value(&mut self, node: u32, socket: &str, v: &serde_json::Value) -> Result<(), String> {
        let name = self.input_name(node, socket).ok_or_else(|| format!("node {node} has no input '{socket}'"))?;
        let n = self.node_mut(node).unwrap();
        let spec = n.kind.inputs().into_iter().find(|s| s.name == name).unwrap();
        let gv = GVal::from_json(spec.ty, v).ok_or_else(|| format!("bad value for '{name}'"))?;
        n.values.insert(name.into(), gv);
        Ok(())
    }
}

// ---------------------------------------------------------------- geometry

#[derive(Clone, Debug)]
pub enum FV {
    F(Vec<f32>),
    V(Vec<Vec3>),
}

impl FV {
    fn len(&self) -> usize {
        match self {
            FV::F(v) => v.len(),
            FV::V(v) => v.len(),
        }
    }
    fn f(&self, i: usize) -> f32 {
        match self {
            FV::F(v) => v.get(i).copied().unwrap_or(0.0),
            FV::V(v) => v.get(i).map(|x| (x.x + x.y + x.z) / 3.0).unwrap_or(0.0),
        }
    }
    fn v(&self, i: usize) -> Vec3 {
        match self {
            FV::V(v) => v.get(i).copied().unwrap_or(Vec3::ZERO),
            FV::F(v) => Vec3::splat(v.get(i).copied().unwrap_or(0.0)),
        }
    }
    fn to_f(&self) -> Vec<f32> {
        (0..self.len()).map(|i| self.f(i)).collect()
    }
    fn to_v(&self) -> Vec<Vec3> {
        (0..self.len()).map(|i| self.v(i)).collect()
    }
    fn subset(&self, idx: &[usize]) -> FV {
        match self {
            FV::F(v) => FV::F(idx.iter().map(|&i| v.get(i).copied().unwrap_or(0.0)).collect()),
            FV::V(v) => FV::V(idx.iter().map(|&i| v.get(i).copied().unwrap_or(Vec3::ZERO)).collect()),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Points {
    pub pos: Vec<Vec3>,
    pub attrs: HashMap<String, FV>,
}

#[derive(Clone, Debug)]
pub struct Instance {
    pub geo: Arc<Geometry>,
    pub xf: Mat4,
}

#[derive(Clone, Debug, Default)]
pub struct Geometry {
    pub mesh: Option<Mesh>,
    pub points: Option<Points>,
    pub instances: Vec<Instance>,
    /// 0.5.0: curves (poly splines)
    pub curves: Option<Curves>,
    /// 0.5.0: a signed-distance volume (negative inside)
    pub volume: Option<Arc<crate::v5::geom::Grid>>,
    /// 0.5.0: per-vertex attributes of `mesh` (captured / named)
    pub mesh_attrs: HashMap<String, FV>,
}

#[derive(Clone, Debug, Default)]
pub struct Spline {
    pub pts: Vec<Vec3>,
    pub cyclic: bool,
    pub radius: Vec<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct Curves {
    pub splines: Vec<Spline>,
}

impl Curves {
    pub fn point_count(&self) -> usize {
        self.splines.iter().map(|s| s.pts.len()).sum()
    }
}

impl Geometry {
    pub fn from_mesh(m: Mesh) -> Self {
        Geometry { mesh: Some(m), ..Default::default() }
    }
    pub fn from_points(pos: Vec<Vec3>) -> Self {
        Geometry { points: Some(Points { pos, attrs: HashMap::new() }), ..Default::default() }
    }
    fn transform(&mut self, xf: Mat4) {
        if let Some(m) = &mut self.mesh {
            m.transform(xf);
        }
        if let Some(p) = &mut self.points {
            for q in p.pos.iter_mut() {
                *q = xf.transform_point3(*q);
            }
        }
        for i in self.instances.iter_mut() {
            i.xf = xf * i.xf;
        }
        if let Some(c) = &mut self.curves {
            for sp in c.splines.iter_mut() {
                for q in sp.pts.iter_mut() {
                    *q = xf.transform_point3(*q);
                }
            }
        }
    }
    /// Flatten instances into real geometry (recursively).
    pub fn realize(&self) -> Geometry {
        let mut out = Geometry { mesh: self.mesh.clone(), points: self.points.clone(), instances: vec![], curves: self.curves.clone(), volume: self.volume.clone(), mesh_attrs: self.mesh_attrs.clone() };
        for inst in &self.instances {
            let mut g = inst.geo.realize();
            g.transform(inst.xf);
            join_into(&mut out, g);
        }
        out
    }
    pub fn instance_count(&self) -> usize {
        self.instances.len()
    }
}

fn merge_attrs(d: &mut HashMap<String, FV>, n0: usize, s: &HashMap<String, FV>, n1: usize) {
    let keys: std::collections::BTreeSet<String> = d.keys().chain(s.keys()).cloned().collect();
    for k in keys {
        let a = d.remove(&k);
        let b = s.get(&k);
        let merged = match (a, b) {
            (Some(FV::V(mut x)), Some(y)) => {
                x.resize(n0, Vec3::ZERO);
                x.extend(y.to_v());
                FV::V(x)
            }
            (Some(FV::F(mut x)), Some(y)) => {
                x.resize(n0, 0.0);
                x.extend(y.to_f());
                FV::F(x)
            }
            (Some(FV::V(mut x)), None) => {
                x.resize(n0 + n1, Vec3::ZERO);
                FV::V(x)
            }
            (Some(FV::F(mut x)), None) => {
                x.resize(n0 + n1, 0.0);
                FV::F(x)
            }
            (None, Some(FV::V(y))) => FV::V(std::iter::repeat_n(Vec3::ZERO, n0).chain(y.iter().copied()).collect()),
            (None, Some(FV::F(y))) => FV::F(std::iter::repeat_n(0.0, n0).chain(y.iter().copied()).collect()),
            (None, None) => continue,
        };
        d.insert(k, merged);
    }
}

fn join_into(dst: &mut Geometry, src: Geometry) {
    if let Some(m) = src.mesh {
        match &mut dst.mesh {
            Some(d) => {
                let n0 = d.verts.len();
                merge_attrs(&mut dst.mesh_attrs, n0, &src.mesh_attrs, m.verts.len());
                d.append(&m)
            }
            None => {
                dst.mesh = Some(m);
                dst.mesh_attrs = src.mesh_attrs;
            }
        }
    }
    if let Some(c) = src.curves {
        match &mut dst.curves {
            Some(d) => d.splines.extend(c.splines),
            None => dst.curves = Some(c),
        }
    }
    if src.volume.is_some() {
        dst.volume = src.volume;
    }
    if let Some(p) = src.points {
        match &mut dst.points {
            Some(d) => {
                let (n0, n1) = (d.pos.len(), p.pos.len());
                let keys: std::collections::BTreeSet<String> = d.attrs.keys().chain(p.attrs.keys()).cloned().collect();
                for k in keys {
                    let a = d.attrs.remove(&k);
                    let b = p.attrs.get(&k);
                    let merged = match (a, b) {
                        (Some(FV::V(mut x)), Some(y)) => {
                            x.extend(y.to_v());
                            FV::V(x)
                        }
                        (Some(FV::F(mut x)), Some(y)) => {
                            x.extend(y.to_f());
                            FV::F(x)
                        }
                        (Some(FV::V(mut x)), None) => {
                            x.extend(std::iter::repeat_n(Vec3::ZERO, n1));
                            FV::V(x)
                        }
                        (Some(FV::F(mut x)), None) => {
                            x.extend(std::iter::repeat_n(0.0, n1));
                            FV::F(x)
                        }
                        (None, Some(FV::V(y))) => FV::V(std::iter::repeat_n(Vec3::ZERO, n0).chain(y.iter().copied()).collect()),
                        (None, Some(FV::F(y))) => FV::F(std::iter::repeat_n(0.0, n0).chain(y.iter().copied()).collect()),
                        (None, None) => continue,
                    };
                    d.attrs.insert(k, merged);
                }
                d.pos.extend(p.pos);
            }
            None => dst.points = Some(p),
        }
    }
    dst.instances.extend(src.instances);
}

/// Per-element context for evaluating fields.
struct Ctx<'a> {
    pos: &'a [Vec3],
    normals: Vec<Vec3>,
    attrs: Option<&'a HashMap<String, FV>>,
}

fn vertex_normals(m: &Mesh) -> Vec<Vec3> {
    crate::modifiers::vertex_normals(m)
}

// ---------------------------------------------------------------- evaluation

struct Eval<'a> {
    tree: &'a GeoTree,
    input: Geometry,
    memo: HashMap<(u32, String), Geometry>,
    depth: usize,
    /// scene frame and fps (Scene Time, Simulation zones)
    frame: f32,
    fps: f32,
    /// node group library of the root tree
    lib: &'a BTreeMap<String, GeoTree>,
}

/// Frame context for geometry-node evaluation (set by the modifier stack for the frame being evaluated).
pub static EVAL_FRAME: std::sync::Mutex<(f32, f32)> = std::sync::Mutex::new((1.0, 24.0));

type SimKey = u64;
/// Simulation zone cache: per zone (hash of its body + input), geometry by frame.
static SIM_CACHE: std::sync::Mutex<Option<HashMap<SimKey, BTreeMap<i32, Geometry>>>> = std::sync::Mutex::new(None);

fn hash_str(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn mesh_hash(m: Option<&Mesh>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if let Some(m) = m {
        m.verts.len().hash(&mut h);
        m.faces.len().hash(&mut h);
        for v in m.verts.iter().step_by((m.verts.len() / 64).max(1)) {
            v.x.to_bits().hash(&mut h);
            v.y.to_bits().hash(&mut h);
            v.z.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// Clear cached simulation zones (e.g. after editing the tree).
pub fn clear_sim_cache() {
    if let Ok(mut c) = SIM_CACHE.lock() {
        *c = None;
    }
}

fn hash3(a: u32, b: u32, c: u32) -> u32 {
    // PCG-ish integer hash (stable across platforms)
    let mut x = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77) ^ c.wrapping_mul(0xC2B2_AE3D);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}
fn hash_f(a: u32, b: u32, c: u32) -> f32 {
    (hash3(a, b, c) >> 8) as f32 / (1u32 << 24) as f32
}

impl<'a> Eval<'a> {
    fn node(&self, id: u32) -> Result<&'a GeoNode, String> {
        self.tree.node(id).ok_or_else(|| format!("missing node {id}"))
    }

    /// Geometry arriving at an input socket (joined when several links, empty when unlinked).
    fn geo_in(&mut self, node: u32, socket: &str) -> Result<Geometry, String> {
        let links: Vec<GeoLink> = self.tree.links_into(node, socket).into_iter().cloned().collect();
        let mut out = Geometry::default();
        for l in links {
            let g = self.geo_out(l.from, &l.from_socket)?;
            join_into(&mut out, g);
        }
        Ok(out)
    }

    fn geo_out(&mut self, id: u32, socket: &str) -> Result<Geometry, String> {
        let n = self.node(id)?;
        if n.kind.outputs().iter().find(|o| o.0 == socket).map(|o| o.1) != Some(SockType::Geometry) {
            return Err(format!("'{}' output '{}' is not geometry", n.kind.title(), socket));
        }
        let key = (id, socket.to_string());
        if let Some(g) = self.memo.get(&key) {
            return Ok(g.clone());
        }
        self.depth += 1;
        if self.depth > 256 {
            return Err("node graph too deep (cycle?)".into());
        }
        let g = self.compute(n, socket)?;
        self.depth -= 1;
        self.memo.insert(key, g.clone());
        Ok(g)
    }

    /// Constant (non-field) value of an input: uses the first element of a field if linked.
    fn val(&mut self, node: &GeoNode, socket: &str) -> Result<GVal, String> {
        let links = self.tree.links_into(node.id, socket);
        if let Some(l) = links.first() {
            let dummy = [Vec3::ZERO];
            let ctx = Ctx { pos: &dummy, normals: vec![Vec3::Z], attrs: None };
            let f = self.field_out(l.from, &l.from_socket.clone(), &ctx)?;
            return Ok(match f {
                FV::F(v) => GVal::F(v.first().copied().unwrap_or(0.0)),
                FV::V(v) => GVal::V(v.first().copied().unwrap_or(Vec3::ZERO)),
            });
        }
        node.value(socket).ok_or_else(|| format!("'{}' input '{}' needs a link", node.kind.title(), socket))
    }

    /// Field value of an input socket evaluated over `ctx` elements.
    fn field_in(&mut self, node: &GeoNode, socket: &str, ctx: &Ctx) -> Result<FV, String> {
        let n = ctx.pos.len();
        let links: Vec<GeoLink> = self.tree.links_into(node.id, socket).into_iter().cloned().collect();
        if let Some(l) = links.first() {
            let f = self.field_out(l.from, &l.from_socket, ctx)?;
            // broadcast single values
            return Ok(match f {
                FV::F(v) if v.len() == 1 && n != 1 => FV::F(vec![v[0]; n]),
                FV::V(v) if v.len() == 1 && n != 1 => FV::V(vec![v[0]; n]),
                f => f,
            });
        }
        if let Some(imp) = implicit_field(&node.kind, socket) {
            return Ok(match imp {
                "position" => FV::V(ctx.pos.to_vec()),
                _ => FV::F((0..n).map(|i| i as f32).collect()),
            });
        }
        let v = node.value(socket).ok_or_else(|| format!("'{}' input '{}' has no value", node.kind.title(), socket))?;
        Ok(match v {
            GVal::V(x) => FV::V(vec![x; n]),
            o => FV::F(vec![o.as_f(); n]),
        })
    }

    fn field_out(&mut self, id: u32, socket: &str, ctx: &Ctx) -> Result<FV, String> {
        let node = self.node(id)?;
        let n = ctx.pos.len();
        if !node.kind.is_field_node() {
            // anonymous attribute published by a geometry node (e.g. Distribute's Normal)
            let key = format!("__{}_{}", id, socket);
            if let Some(a) = ctx.attrs.and_then(|m| m.get(&key)) {
                if a.len() == n {
                    return Ok(a.clone());
                }
            }
            return Err(format!("'{}' output '{}' isn't available on this geometry", node.kind.title(), socket));
        }
        self.depth += 1;
        if self.depth > 256 {
            return Err("node graph too deep (cycle?)".into());
        }
        let r = match &node.kind {
            GeoNodeKind::Position => FV::V(ctx.pos.to_vec()),
            GeoNodeKind::Normal => FV::V(ctx.normals.clone()),
            GeoNodeKind::Index => FV::F((0..n).map(|i| i as f32).collect()),
            GeoNodeKind::Value => FV::F(vec![node.value("Value").map(|v| v.as_f()).unwrap_or(0.0); n]),
            GeoNodeKind::Vector => FV::V(vec![node.value("Vector").map(|v| v.as_v()).unwrap_or(Vec3::ZERO); n]),
            GeoNodeKind::Math { op } => {
                let a = self.field_in(node, "A", ctx)?;
                let b = self.field_in(node, "B", ctx)?;
                let c = self.field_in(node, "C", ctx)?;
                FV::F((0..n).map(|i| op.apply(a.f(i), b.f(i), c.f(i))).collect())
            }
            GeoNodeKind::VectorMath { op } => {
                let a = self.field_in(node, "A", ctx)?;
                let b = self.field_in(node, "B", ctx)?;
                let sc = self.field_in(node, "Scale", ctx)?;
                let mut vv = Vec::with_capacity(n);
                let mut ff = Vec::with_capacity(n);
                for i in 0..n {
                    let (x, y) = (a.v(i), b.v(i));
                    let (v, f) = match op {
                        VecOp::Add => (x + y, 0.0),
                        VecOp::Subtract => (x - y, 0.0),
                        VecOp::Multiply => (x * y, 0.0),
                        VecOp::Divide => (Vec3::new(if y.x != 0.0 { x.x / y.x } else { 0.0 }, if y.y != 0.0 { x.y / y.y } else { 0.0 }, if y.z != 0.0 { x.z / y.z } else { 0.0 }), 0.0),
                        VecOp::Scale => (x * sc.f(i), 0.0),
                        VecOp::Cross => (x.cross(y), 0.0),
                        VecOp::Dot => (Vec3::ZERO, x.dot(y)),
                        VecOp::Length => (Vec3::ZERO, x.length()),
                        VecOp::Distance => (Vec3::ZERO, x.distance(y)),
                        VecOp::Normalize => (x.normalize_or_zero(), 0.0),
                        VecOp::Minimum => (x.min(y), 0.0),
                        VecOp::Maximum => (x.max(y), 0.0),
                    };
                    vv.push(v);
                    ff.push(f);
                }
                if socket == "Value" { FV::F(ff) } else { FV::V(vv) }
            }
            GeoNodeKind::RandomValue { data } => {
                let mn = self.field_in(node, "Min", ctx)?;
                let mx = self.field_in(node, "Max", ctx)?;
                let prob = self.field_in(node, "Probability", ctx)?;
                let idf = self.field_in(node, "ID", ctx)?;
                let seed = self.field_in(node, "Seed", ctx)?;
                match data {
                    RandType::Vector => FV::V((0..n).map(|i| {
                        let (id, sd) = (idf.f(i) as i64 as u32, seed.f(i) as i64 as u32);
                        let r = Vec3::new(hash_f(id, sd, 0), hash_f(id, sd, 1), hash_f(id, sd, 2));
                        mn.v(i) + (mx.v(i) - mn.v(i)) * r
                    }).collect()),
                    RandType::Float => FV::F((0..n).map(|i| {
                        let r = hash_f(idf.f(i) as i64 as u32, seed.f(i) as i64 as u32, 0);
                        mn.f(i) + (mx.f(i) - mn.f(i)) * r
                    }).collect()),
                    RandType::Int => FV::F((0..n).map(|i| {
                        let r = hash_f(idf.f(i) as i64 as u32, seed.f(i) as i64 as u32, 0);
                        let (a, b) = (mn.f(i).round(), mx.f(i).round());
                        (a + ((b - a + 1.0) * r).floor()).min(b)
                    }).collect()),
                    RandType::Bool => FV::F((0..n).map(|i| (hash_f(idf.f(i) as i64 as u32, seed.f(i) as i64 as u32, 0) < prob.f(i)) as i32 as f32).collect()),
                }
            }
            GeoNodeKind::CombineXyz => {
                let (x, y, z) = (self.field_in(node, "X", ctx)?, self.field_in(node, "Y", ctx)?, self.field_in(node, "Z", ctx)?);
                FV::V((0..n).map(|i| Vec3::new(x.f(i), y.f(i), z.f(i))).collect())
            }
            GeoNodeKind::SeparateXyz => {
                let v = self.field_in(node, "Vector", ctx)?;
                let k = match socket {
                    "Y" => 1,
                    "Z" => 2,
                    _ => 0,
                };
                FV::F((0..n).map(|i| v.v(i)[k]).collect())
            }
            _ => self.field_out_v5(node, socket, ctx)?,
        };
        self.depth -= 1;
        Ok(r)
    }

    fn compute(&mut self, n: &GeoNode, socket: &str) -> Result<Geometry, String> {
        let gi = |x: GVal| x.as_f().round() as i64;
        if let Some(g) = self.compute_v5(n, socket)? {
            return Ok(g);
        }
        Ok(match &n.kind {
            GeoNodeKind::GroupInput => self.input.clone(),
            GeoNodeKind::GroupOutput => return Err("Group Output has no outputs".into()),
            GeoNodeKind::MeshCube => {
                let sz = self.val(n, "Size")?.as_v();
                let mut m = crate::primitives::cube(1.0);
                m.transform(Mat4::from_scale(sz));
                Geometry::from_mesh(m)
            }
            GeoNodeKind::MeshUvSphere => {
                let seg = gi(self.val(n, "Segments")?).clamp(3, 1024) as usize;
                let rings = gi(self.val(n, "Rings")?).clamp(2, 1024) as usize;
                Geometry::from_mesh(crate::primitives::uv_sphere(self.val(n, "Radius")?.as_f(), seg, rings))
            }
            GeoNodeKind::MeshIcoSphere => {
                let sd = gi(self.val(n, "Subdivisions")?).clamp(1, 6) as usize;
                Geometry::from_mesh(crate::primitives::ico_sphere(self.val(n, "Radius")?.as_f(), sd - 1))
            }
            GeoNodeKind::MeshCylinder => {
                let v = gi(self.val(n, "Vertices")?).clamp(3, 1024) as usize;
                Geometry::from_mesh(crate::primitives::cylinder(self.val(n, "Radius")?.as_f(), self.val(n, "Depth")?.as_f(), v))
            }
            GeoNodeKind::MeshCone => {
                let v = gi(self.val(n, "Vertices")?).clamp(3, 1024) as usize;
                Geometry::from_mesh(crate::primitives::cone(self.val(n, "Radius Bottom")?.as_f(), self.val(n, "Radius Top")?.as_f(), self.val(n, "Depth")?.as_f(), v))
            }
            GeoNodeKind::MeshGrid => {
                let vx = gi(self.val(n, "Vertices X")?).clamp(2, 1000) as usize;
                let vy = gi(self.val(n, "Vertices Y")?).clamp(2, 1000) as usize;
                let mut m = grid_xy(vx - 1, vy - 1);
                m.transform(Mat4::from_scale(Vec3::new(self.val(n, "Size X")?.as_f(), self.val(n, "Size Y")?.as_f(), 1.0)));
                Geometry::from_mesh(m)
            }
            GeoNodeKind::MeshLine => {
                let c = gi(self.val(n, "Count")?).clamp(1, 100_000) as usize;
                let off = self.val(n, "Offset")?.as_v();
                let pos: Vec<Vec3> = (0..c).map(|i| off * i as f32).collect();
                // a line is a mesh of loose vertices; it works as points for instancing
                Geometry::from_points(pos)
            }
            GeoNodeKind::Transform => {
                let mut g = self.geo_in(n.id, "Geometry")?;
                let t = self.val(n, "Translation")?.as_v();
                let r = self.val(n, "Rotation")?.as_v();
                let sc = self.val(n, "Scale")?.as_v();
                g.transform(Mat4::from_scale_rotation_translation(sc, Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x), t));
                g
            }
            GeoNodeKind::SetPosition => {
                let mut g = self.geo_in(n.id, "Geometry")?;
                if let Some(mut m) = g.mesh.take() {
                    let normals = vertex_normals(&m);
                    let pos = m.verts.clone();
                    let ctx = Ctx { pos: &pos, normals, attrs: Some(&g.mesh_attrs) };
                    let sel = self.field_in(n, "Selection", &ctx)?;
                    let p = self.field_in(n, "Position", &ctx)?;
                    let o = self.field_in(n, "Offset", &ctx)?;
                    for i in 0..m.verts.len() {
                        if sel.f(i) > 0.5 {
                            m.verts[i] = p.v(i) + o.v(i);
                        }
                    }
                    m.shape_keys.clear();
                    g.mesh = Some(m);
                }
                if let Some(mut pts) = g.points.take() {
                    let pos = pts.pos.clone();
                    let normals = pts.attrs.get("normal").map(|a| a.to_v()).unwrap_or_else(|| vec![Vec3::Z; pos.len()]);
                    let ctx = Ctx { pos: &pos, normals, attrs: Some(&pts.attrs) };
                    let sel = self.field_in(n, "Selection", &ctx)?;
                    let p = self.field_in(n, "Position", &ctx)?;
                    let o = self.field_in(n, "Offset", &ctx)?;
                    let newp: Vec<Vec3> = (0..pos.len()).map(|i| if sel.f(i) > 0.5 { p.v(i) + o.v(i) } else { pos[i] }).collect();
                    pts.pos = newp;
                    g.points = Some(pts);
                }
                g
            }
            GeoNodeKind::JoinGeometry => self.geo_in(n.id, "Geometry")?,
            GeoNodeKind::RealizeInstances => self.geo_in(n.id, "Geometry")?.realize(),
            GeoNodeKind::InstanceOnPoints => {
                let pts_geo = self.geo_in(n.id, "Points")?;
                let inst = Arc::new(self.geo_in(n.id, "Instance")?);
                // points come from a point cloud, or the vertices of a mesh
                let (pos, normals, attrs): (Vec<Vec3>, Vec<Vec3>, Option<HashMap<String, FV>>) = match (&pts_geo.points, &pts_geo.mesh) {
                    (Some(p), _) => (p.pos.clone(), p.attrs.get("normal").map(|a| a.to_v()).unwrap_or_else(|| vec![Vec3::Z; p.pos.len()]), Some(p.attrs.clone())),
                    (None, Some(m)) => (m.verts.clone(), vertex_normals(m), None),
                    _ => (vec![], vec![], None),
                };
                let ctx = Ctx { pos: &pos, normals, attrs: attrs.as_ref() };
                let sel = self.field_in(n, "Selection", &ctx)?;
                let rot = self.field_in(n, "Rotation", &ctx)?;
                let sc = self.field_in(n, "Scale", &ctx)?;
                let mut out = Geometry::default();
                if pos.len() > 200_000 {
                    return Err("too many instances (max 200000)".into());
                }
                for i in 0..pos.len() {
                    if sel.f(i) <= 0.5 {
                        continue;
                    }
                    let r = rot.v(i);
                    let xf = Mat4::from_scale_rotation_translation(sc.v(i), Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x), pos[i]);
                    out.instances.push(Instance { geo: inst.clone(), xf });
                }
                out
            }
            GeoNodeKind::DistributePointsOnFaces => {
                let g = self.geo_in(n.id, "Mesh")?;
                let Some(m) = g.mesh else { return Ok(Geometry::default()) };
                // selection is evaluated per face (at face centers)
                let centers: Vec<Vec3> = m.faces.iter().map(|f| m.face_center(f)).collect();
                let fnorm: Vec<Vec3> = m.faces.iter().map(|f| m.face_normal(f)).collect();
                let ctx = Ctx { pos: &centers, normals: fnorm.clone(), attrs: None };
                let sel = self.field_in(n, "Selection", &ctx)?;
                let dens = self.field_in(n, "Density", &ctx)?;
                let seed = self.val(n, "Seed")?.as_f() as i64 as u32;
                let (mut pos, mut nrm) = (vec![], vec![]);
                for (fi, f) in m.faces.iter().enumerate() {
                    if sel.f(fi) <= 0.5 {
                        continue;
                    }
                    let d = dens.f(fi).max(0.0);
                    let tri = crate::mesh::triangulate(&f.v.iter().map(|&v| m.verts[v as usize]).collect::<Vec<_>>());
                    for (ti, t) in tri.iter().enumerate() {
                        let (a, b, c) = (m.verts[f.v[t[0]] as usize], m.verts[f.v[t[1]] as usize], m.verts[f.v[t[2]] as usize]);
                        let area = (b - a).cross(c - a).length() * 0.5;
                        let expect = area * d;
                        let base = expect.floor() as u32;
                        let key = hash3(fi as u32, ti as u32, seed);
                        let count = base + (hash_f(key, 7, seed) < expect - base as f32) as u32;
                        if pos.len() + count as usize > 500_000 {
                            return Err("too many points (max 500000): lower the density".into());
                        }
                        for k in 0..count {
                            let (mut r1, mut r2) = (hash_f(key, k * 2 + 11, seed), hash_f(key, k * 2 + 12, seed));
                            if r1 + r2 > 1.0 {
                                r1 = 1.0 - r1;
                                r2 = 1.0 - r2;
                            }
                            pos.push(a + (b - a) * r1 + (c - a) * r2);
                            nrm.push(fnorm[fi]);
                        }
                    }
                }
                // rotation that aligns +Z with the normal (Euler XYZ, like Blender's output)
                let rot: Vec<Vec3> = nrm.iter().map(|nn| crate::scene::quat_to_euler(Quat::from_rotation_arc(Vec3::Z, nn.normalize_or(Vec3::Z)))).collect();
                let mut attrs = HashMap::new();
                attrs.insert("normal".to_string(), FV::V(nrm.clone()));
                attrs.insert(format!("__{}_Normal", n.id), FV::V(nrm));
                attrs.insert(format!("__{}_Rotation", n.id), FV::V(rot));
                Geometry { points: Some(Points { pos, attrs }), ..Default::default() }
            }
            GeoNodeKind::MeshToPoints => {
                let g = self.geo_in(n.id, "Mesh")?;
                let Some(m) = g.mesh else { return Ok(Geometry::default()) };
                let normals = vertex_normals(&m);
                let ctx = Ctx { pos: &m.verts, normals: normals.clone(), attrs: None };
                let sel = self.field_in(n, "Selection", &ctx)?;
                let idx: Vec<usize> = (0..m.verts.len()).filter(|&i| sel.f(i) > 0.5).collect();
                let mut attrs = HashMap::new();
                attrs.insert("normal".to_string(), FV::V(normals).subset(&idx));
                Geometry { points: Some(Points { pos: idx.iter().map(|&i| m.verts[i]).collect(), attrs }), ..Default::default() }
            }
            GeoNodeKind::Subdivide | GeoNodeKind::SubdivisionSurface => {
                let mut g = self.geo_in(n.id, "Mesh")?;
                let lvl = gi(self.val(n, "Level")?).clamp(0, 6) as usize;
                if let Some(m) = g.mesh.take() {
                    let out = if n.kind == GeoNodeKind::SubdivisionSurface {
                        crate::subdiv::catmull_clark(&m, lvl.min(4))
                    } else {
                        let mut m = m;
                        for _ in 0..lvl {
                            m.select_all(true);
                            crate::ops::subdivide(&mut m, 1);
                        }
                        m.select_all(false);
                        m
                    };
                    if out.faces.len() > 2_000_000 {
                        return Err("subdivision result too large".into());
                    }
                    g.mesh = Some(out);
                }
                g
            }
            GeoNodeKind::ExtrudeMesh => {
                let mut g = self.geo_in(n.id, "Mesh")?;
                if let Some(mut m) = g.mesh.take() {
                    let centers: Vec<Vec3> = m.faces.iter().map(|f| m.face_center(f)).collect();
                    let fnorm: Vec<Vec3> = m.faces.iter().map(|f| m.face_normal(f)).collect();
                    let ctx = Ctx { pos: &centers, normals: fnorm, attrs: None };
                    let sel = self.field_in(n, "Selection", &ctx)?;
                    let sc = self.field_in(n, "Offset Scale", &ctx)?;
                    let individual = self.val(n, "Individual")?.as_f() > 0.5;
                    let faces: Vec<usize> = (0..m.faces.len()).filter(|&i| sel.f(i) > 0.5).collect();
                    m.fix_arrays();
                    if individual {
                        for &fi in &faces {
                            m.select_all(false);
                            crate::ops::select_faces_verts(&mut m, &[fi]);
                            crate::ops::extrude(&mut m, sc.f(fi));
                        }
                    } else if !faces.is_empty() {
                        m.select_all(false);
                        crate::ops::select_faces_verts(&mut m, &faces);
                        let avg = faces.iter().map(|&i| sc.f(i)).sum::<f32>() / faces.len() as f32;
                        crate::ops::extrude(&mut m, avg);
                    }
                    m.select_all(false);
                    g.mesh = Some(m);
                }
                g
            }
            GeoNodeKind::MergeByDistance => {
                let mut g = self.geo_in(n.id, "Geometry")?;
                let d = self.val(n, "Distance")?.as_f().max(0.0);
                if let Some(mut m) = g.mesh.take() {
                    let normals = vertex_normals(&m);
                    let pos = m.verts.clone();
                    let ctx = Ctx { pos: &pos, normals, attrs: None };
                    let sel = self.field_in(n, "Selection", &ctx)?;
                    m.fix_arrays();
                    let all = (0..m.verts.len()).all(|i| sel.f(i) > 0.5);
                    for i in 0..m.verts.len() {
                        m.sel[i] = !all && sel.f(i) > 0.5;
                    }
                    crate::ops::remove_doubles(&mut m, d);
                    m.select_all(false);
                    g.mesh = Some(m);
                }
                if let Some(mut p) = g.points.take() {
                    let mut keep: Vec<usize> = vec![];
                    for i in 0..p.pos.len() {
                        if !keep.iter().any(|&k| p.pos[k].distance(p.pos[i]) <= d) {
                            keep.push(i);
                        }
                    }
                    p.attrs = p.attrs.iter().map(|(k, v)| (k.clone(), v.subset(&keep))).collect();
                    p.pos = keep.iter().map(|&i| p.pos[i]).collect();
                    g.points = Some(p);
                }
                g
            }
            k if k.is_field_node() => return Err(format!("'{}' outputs a field, not geometry", k.title())),
            _ => unreachable!(),
        })
    }
}

/// A grid of nx x ny cells, 1x1 meter, centered (Z up), with UVs.
fn grid_xy(nx: usize, ny: usize) -> Mesh {
    let mut m = Mesh::new();
    for j in 0..=ny {
        for i in 0..=nx {
            m.verts.push(Vec3::new(i as f32 / nx as f32 - 0.5, j as f32 / ny as f32 - 0.5, 0.0));
        }
    }
    let w = nx as u32 + 1;
    for j in 0..ny as u32 {
        for i in 0..nx as u32 {
            let a = j * w + i;
            let uv = |x: u32, y: u32| glam::Vec2::new(x as f32 / nx as f32, y as f32 / ny as f32);
            m.faces.push(Face::with_uv(vec![a, a + 1, a + w + 1, a + w], vec![uv(i, j), uv(i + 1, j), uv(i + 1, j + 1), uv(i, j + 1)]));
        }
    }
    m.fix_arrays();
    m
}

/// Evaluate the tree with `input` as the Group Input geometry. Returns the realized output mesh.
pub fn evaluate(tree: &GeoTree, input: &Mesh) -> Result<Mesh, String> {
    let out = tree.output().ok_or("the node tree has no Group Output")?;
    let (frame, fps) = EVAL_FRAME.lock().map(|g| *g).unwrap_or((1.0, 24.0));
    let mut ev = Eval { tree, input: Geometry::from_mesh(input.clone()), memo: HashMap::new(), depth: 0, frame, fps, lib: &tree.groups };
    let g = ev.geo_in(out.id, "Geometry")?.realize();
    let attrs = g.mesh_attrs.clone();
    let mut m = g.mesh.unwrap_or_default();
    // a named attribute called "color"/"col" becomes vertex colors
    if let Some(c) = attrs.get("color").or_else(|| attrs.get("col")).or_else(|| attrs.get("Col")) {
        if c.len() == m.verts.len() {
            m.colors = (0..m.verts.len()).map(|i| {
                let v = c.v(i);
                [v.x, v.y, v.z, 1.0]
            }).collect();
        }
    }
    // loose points (point clouds) are kept as vertices without faces
    if let Some(p) = g.points {
        for q in p.pos {
            m.verts.push(q);
        }
    }
    m.auto_smooth = input.auto_smooth;
    m.fix_arrays();
    m.select_all(false);
    Ok(m)
}

/// Statistics of the output geometry before realizing (for the UI / MCP).
pub fn inspect(tree: &GeoTree, input: &Mesh) -> Result<serde_json::Value, String> {
    let out = tree.output().ok_or("the node tree has no Group Output")?;
    let (frame, fps) = EVAL_FRAME.lock().map(|g| *g).unwrap_or((1.0, 24.0));
    let mut ev = Eval { tree, input: Geometry::from_mesh(input.clone()), memo: HashMap::new(), depth: 0, frame, fps, lib: &tree.groups };
    let g = ev.geo_in(out.id, "Geometry")?;
    let r = g.realize();
    Ok(serde_json::json!({
        "instances": g.instance_count(),
        "points": g.points.as_ref().map(|p| p.pos.len()).unwrap_or(0),
        "verts": r.mesh.as_ref().map(|m| m.verts.len()).unwrap_or(0),
        "faces": r.mesh.as_ref().map(|m| m.faces.len()).unwrap_or(0),
        "curves": r.curves.as_ref().map(|c| c.splines.len()).unwrap_or(0),
        "curve_points": r.curves.as_ref().map(|c| c.point_count()).unwrap_or(0),
        "volume": r.volume.as_ref().map(|v| v.n.to_vec()),
        "attributes": r.mesh_attrs.keys().filter(|k| !k.starts_with("__")).cloned().collect::<Vec<_>>(),
    }))
}

/// Ready-made graphs.
pub fn preset(name: &str) -> Option<GeoTree> {
    let mut t = GeoTree::default();
    let gin = t.add(GeoNodeKind::GroupInput, [0.0, 0.0]);
    let gout = t.add(GeoNodeKind::GroupOutput, [900.0, 0.0]);
    match name {
        "passthrough" | "default" => {
            t.link(gin, "Geometry", gout, "Geometry").ok()?;
        }
        "scatter" => {
            // input + small ico spheres scattered on its faces, random scale
            let dist = t.add(GeoNodeKind::DistributePointsOnFaces, [200.0, 120.0]);
            let ico = t.add(GeoNodeKind::MeshIcoSphere, [200.0, 320.0]);
            let rnd = t.add(GeoNodeKind::RandomValue { data: RandType::Float }, [200.0, 480.0]);
            let inst = t.add(GeoNodeKind::InstanceOnPoints, [450.0, 150.0]);
            let real = t.add(GeoNodeKind::RealizeInstances, [620.0, 150.0]);
            let join = t.add(GeoNodeKind::JoinGeometry, [760.0, 0.0]);
            t.node_mut(ico).unwrap().values.insert("Radius".into(), GVal::F(0.08));
            t.node_mut(rnd).unwrap().values.insert("Min".into(), GVal::F(0.5));
            t.node_mut(rnd).unwrap().values.insert("Max".into(), GVal::F(1.5));
            t.link(gin, "Geometry", dist, "Mesh").ok()?;
            t.link(dist, "Points", inst, "Points").ok()?;
            t.link(dist, "Rotation", inst, "Rotation").ok()?;
            t.link(ico, "Mesh", inst, "Instance").ok()?;
            t.link(rnd, "Value", inst, "Scale").ok()?;
            t.link(inst, "Instances", real, "Geometry").ok()?;
            t.link(gin, "Geometry", join, "Geometry").ok()?;
            t.link(real, "Geometry", join, "Geometry").ok()?;
            t.link(join, "Geometry", gout, "Geometry").ok()?;
        }
        "wave" => {
            // z += 0.25 * sin(4 * x)
            let pos = t.add(GeoNodeKind::Position, [0.0, 200.0]);
            let sep = t.add(GeoNodeKind::SeparateXyz, [150.0, 200.0]);
            let mul = t.add(GeoNodeKind::Math { op: MathOp::Multiply }, [300.0, 200.0]);
            let sin = t.add(GeoNodeKind::Math { op: MathOp::Sine }, [450.0, 200.0]);
            let amp = t.add(GeoNodeKind::Math { op: MathOp::Multiply }, [600.0, 200.0]);
            let comb = t.add(GeoNodeKind::CombineXyz, [700.0, 200.0]);
            let sub = t.add(GeoNodeKind::Subdivide, [200.0, 0.0]);
            let setp = t.add(GeoNodeKind::SetPosition, [750.0, 0.0]);
            t.node_mut(mul).unwrap().values.insert("B".into(), GVal::F(4.0));
            t.node_mut(amp).unwrap().values.insert("B".into(), GVal::F(0.25));
            t.node_mut(sub).unwrap().values.insert("Level".into(), GVal::I(3));
            t.link(pos, "Position", sep, "Vector").ok()?;
            t.link(sep, "X", mul, "A").ok()?;
            t.link(mul, "Value", sin, "A").ok()?;
            t.link(sin, "Value", amp, "A").ok()?;
            t.link(amp, "Value", comb, "Z").ok()?;
            t.link(gin, "Geometry", sub, "Mesh").ok()?;
            t.link(sub, "Mesh", setp, "Geometry").ok()?;
            t.link(comb, "Vector", setp, "Offset").ok()?;
            t.link(setp, "Geometry", gout, "Geometry").ok()?;
        }
        "array_line" => {
            // 5 copies of the input along X
            let line = t.add(GeoNodeKind::MeshLine, [200.0, 120.0]);
            let inst = t.add(GeoNodeKind::InstanceOnPoints, [450.0, 0.0]);
            let real = t.add(GeoNodeKind::RealizeInstances, [650.0, 0.0]);
            t.node_mut(line).unwrap().values.insert("Count".into(), GVal::I(5));
            t.node_mut(line).unwrap().values.insert("Offset".into(), GVal::V(Vec3::new(2.5, 0.0, 0.0)));
            t.link(line, "Mesh", inst, "Points").ok()?;
            t.link(gin, "Geometry", inst, "Instance").ok()?;
            t.link(inst, "Instances", real, "Geometry").ok()?;
            t.link(real, "Geometry", gout, "Geometry").ok()?;
        }
        _ => return None,
    }
    Some(t)
}
