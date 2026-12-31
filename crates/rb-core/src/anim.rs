//! Keyframe animation: actions, f-curves, NLA-lite strips.
use crate::scene::{Scene, Transform};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Interp {
    Constant,
    Linear,
    Bezier,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Channel {
    Location,
    Rotation,
    Scale,
    /// Shape key value (index into mesh.shape_keys).
    ShapeKey(u16),
}

/// Bezier handle types (0.3.0), as in Blender's graph editor.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum HandleType {
    /// Smooth, flattened at extremes (Blender's default "Auto Clamped").
    #[default]
    AutoClamped,
    /// Smooth through neighbours.
    Auto,
    /// Points at the neighbouring keys (sharp corners).
    Vector,
    /// User handles kept on one line.
    Aligned,
    /// User handles moved independently.
    Free,
}

/// What a curve does before its first and after its last key (0.3.0).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Extrapolation {
    #[default]
    Constant,
    Linear,
    /// Repeat the keyed range (like the Cycles F-modifier).
    Cyclic,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Key {
    pub frame: f32,
    pub value: f32,
    pub interp: Interp,
    #[serde(default)]
    pub handle_type: HandleType,
    /// Absolute (frame, value) of the left/right handles for Aligned/Free handles.
    #[serde(default)]
    pub left: Option<[f32; 2]>,
    #[serde(default)]
    pub right: Option<[f32; 2]>,
}

impl Key {
    pub fn new(frame: f32, value: f32, interp: Interp) -> Self {
        Key { frame, value, interp, handle_type: HandleType::AutoClamped, left: None, right: None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FCurve {
    /// Bone name for pose channels, None for object channels.
    pub bone: Option<String>,
    pub channel: Channel,
    pub index: u8,
    pub keys: Vec<Key>,
    #[serde(default)]
    pub extrapolation: Extrapolation,
}

impl FCurve {
    pub fn insert(&mut self, frame: f32, value: f32, interp: Interp) {
        match self.keys.iter_mut().find(|k| (k.frame - frame).abs() < 1e-4) {
            Some(k) => {
                let dv = value - k.value;
                k.value = value;
                k.interp = interp;
                // user handles move with their key
                if let Some(l) = k.left.as_mut() {
                    l[1] += dv;
                }
                if let Some(r) = k.right.as_mut() {
                    r[1] += dv;
                }
            }
            None => {
                self.keys.push(Key::new(frame, value, interp));
                self.sort();
            }
        }
    }

    pub fn sort(&mut self) {
        self.keys.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap_or(std::cmp::Ordering::Equal));
    }

    /// Slope used by automatic handles at key `j`.
    fn auto_slope(&self, j: usize) -> f32 {
        let k = &self.keys;
        if k.len() < 2 {
            return 0.0;
        }
        if j == 0 || j + 1 >= k.len() {
            // ends: flat, unless extrapolating linearly with auto (non-clamped) handles
            if self.extrapolation == Extrapolation::Linear {
                let (a, b) = if j == 0 { (k[0], k[1]) } else { (k[j - 1], k[j]) };
                return (b.value - a.value) / (b.frame - a.frame).max(1e-6);
            }
            return 0.0;
        }
        let (p, c, n) = (k[j - 1], k[j], k[j + 1]);
        if k[j].handle_type == HandleType::AutoClamped && (c.value - p.value) * (n.value - c.value) <= 0.0 {
            return 0.0; // extreme: flat (clamped)
        }
        (n.value - p.value) / (n.frame - p.frame).max(1e-6)
    }

    /// Absolute handle positions (left, right) of key `j`, as drawn in the graph editor.
    pub fn handles(&self, j: usize) -> ([f32; 2], [f32; 2]) {
        let k = &self.keys;
        let c = k[j];
        let dl = if j > 0 { (c.frame - k[j - 1].frame) / 3.0 } else if k.len() > 1 { (k[1].frame - c.frame) / 3.0 } else { 1.0 };
        let dr = if j + 1 < k.len() { (k[j + 1].frame - c.frame) / 3.0 } else if j > 0 { (c.frame - k[j - 1].frame) / 3.0 } else { 1.0 };
        match c.handle_type {
            HandleType::AutoClamped | HandleType::Auto => {
                let s = self.auto_slope(j);
                ([c.frame - dl, c.value - s * dl], [c.frame + dr, c.value + s * dr])
            }
            HandleType::Vector => {
                // end keys mirror their one neighbour-facing handle
                let toward = |n: usize, d: f32| (k[n].value - c.value) / 3.0 * (d / ((k[n].frame - c.frame).abs() / 3.0).max(1e-6));
                let l = if j > 0 { [c.frame - dl, c.value + (k[j - 1].value - c.value) / 3.0] } else if k.len() > 1 { [c.frame - dl, c.value - toward(1, dl)] } else { [c.frame - dl, c.value] };
                let r = if j + 1 < k.len() { [c.frame + dr, c.value + (k[j + 1].value - c.value) / 3.0] } else if j > 0 { [c.frame + dr, c.value - toward(j - 1, dr)] } else { [c.frame + dr, c.value] };
                (l, r)
            }
            HandleType::Aligned | HandleType::Free => {
                let s = self.auto_slope(j);
                (c.left.unwrap_or([c.frame - dl, c.value - s * dl]), c.right.unwrap_or([c.frame + dr, c.value + s * dr]))
            }
        }
    }

    /// Move a handle of key `j` (side 0 = left, 1 = right). Auto handles become Aligned.
    pub fn set_handle(&mut self, j: usize, side: usize, pos: [f32; 2]) {
        if j >= self.keys.len() {
            return;
        }
        let (l, r) = self.handles(j);
        let k = &mut self.keys[j];
        if matches!(k.handle_type, HandleType::AutoClamped | HandleType::Auto | HandleType::Vector) {
            k.handle_type = HandleType::Aligned;
        }
        k.left = Some(l);
        k.right = Some(r);
        // keep handles on their side of the key
        let mut p = pos;
        if side == 0 {
            p[0] = p[0].min(k.frame - 1e-3);
            k.left = Some(p);
        } else {
            p[0] = p[0].max(k.frame + 1e-3);
            k.right = Some(p);
        }
        if k.handle_type == HandleType::Aligned {
            // rotate the other handle onto the same line, keeping its length
            let (moved, other) = if side == 0 { (k.left.unwrap(), k.right.unwrap()) } else { (k.right.unwrap(), k.left.unwrap()) };
            let d = [k.frame - moved[0], k.value - moved[1]];
            let dl = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-6);
            let ol = ((other[0] - k.frame).powi(2) + (other[1] - k.value).powi(2)).sqrt();
            let np = [k.frame + d[0] / dl * ol, k.value + d[1] / dl * ol];
            if side == 0 {
                k.right = Some(np);
            } else {
                k.left = Some(np);
            }
        }
    }

    /// Move key `j` to (frame, value); its user handles move with it. Keeps keys sorted;
    /// returns the key's new index.
    pub fn move_key(&mut self, j: usize, frame: f32, value: f32) -> usize {
        if j >= self.keys.len() {
            return j;
        }
        let k = &mut self.keys[j];
        let (df, dv) = (frame - k.frame, value - k.value);
        k.frame = frame;
        k.value = value;
        for h in [&mut k.left, &mut k.right].into_iter().flatten() {
            h[0] += df;
            h[1] += dv;
        }
        let moved = *k;
        self.sort();
        self.keys.iter().position(|x| *x == moved).unwrap_or(j)
    }

    fn eval_inside(&self, f: f32) -> f32 {
        let k = &self.keys;
        let i = k.iter().rposition(|x| x.frame <= f).unwrap_or(0).min(k.len() - 2);
        let (a, b) = (k[i], k[i + 1]);
        let span = (b.frame - a.frame).max(1e-6);
        let t = ((f - a.frame) / span).clamp(0.0, 1.0);
        match a.interp {
            Interp::Constant => {
                if f >= b.frame { b.value } else { a.value }
            }
            Interp::Linear => a.value + (b.value - a.value) * t,
            Interp::Bezier => {
                let p1 = self.handles(i).1;
                let p2 = self.handles(i + 1).0;
                // keep handles inside the segment so x(t) stays monotonic (Blender does the same)
                let x1 = p1[0].clamp(a.frame, b.frame);
                let x2 = p2[0].clamp(a.frame, b.frame);
                let y1 = if (p1[0] - a.frame).abs() > 1e-9 { a.value + (p1[1] - a.value) * (x1 - a.frame) / (p1[0] - a.frame) } else { p1[1] };
                let y2 = if (b.frame - p2[0]).abs() > 1e-9 { b.value + (p2[1] - b.value) * (b.frame - x2) / (b.frame - p2[0]) } else { p2[1] };
                let bez = |p0: f32, p1: f32, p2: f32, p3: f32, t: f32| {
                    let u = 1.0 - t;
                    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
                };
                // solve x(s) = f by bisection (x is monotonic)
                let (mut lo, mut hi) = (0.0f32, 1.0f32);
                let mut s = t;
                for _ in 0..40 {
                    let x = bez(a.frame, x1, x2, b.frame, s);
                    if (x - f).abs() < 1e-6 {
                        break;
                    }
                    if x < f {
                        lo = s;
                    } else {
                        hi = s;
                    }
                    s = 0.5 * (lo + hi);
                }
                bez(a.value, y1, y2, b.value, s)
            }
        }
    }

    pub fn eval(&self, f: f32) -> f32 {
        let k = &self.keys;
        if k.is_empty() {
            return 0.0;
        }
        let (first, last) = (k[0], k[k.len() - 1]);
        if k.len() == 1 {
            return first.value;
        }
        if f < first.frame || f > last.frame {
            match self.extrapolation {
                Extrapolation::Constant => return if f < first.frame { first.value } else { last.value },
                Extrapolation::Linear => {
                    if f < first.frame {
                        let slope = if first.interp == Interp::Bezier {
                            let l = self.handles(0).0;
                            (first.value - l[1]) / (first.frame - l[0]).max(1e-6)
                        } else {
                            (k[1].value - first.value) / (k[1].frame - first.frame).max(1e-6)
                        };
                        return first.value + (f - first.frame) * slope;
                    }
                    let n = k.len();
                    let slope = if k[n - 2].interp == Interp::Bezier {
                        let r = self.handles(n - 1).1;
                        (r[1] - last.value) / (r[0] - last.frame).max(1e-6)
                    } else if k[n - 2].interp == Interp::Constant {
                        0.0
                    } else {
                        (last.value - k[n - 2].value) / (last.frame - k[n - 2].frame).max(1e-6)
                    };
                    return last.value + (f - last.frame) * slope;
                }
                Extrapolation::Cyclic => {
                    let len = (last.frame - first.frame).max(1e-6);
                    let ff = first.frame + (f - first.frame).rem_euclid(len);
                    return self.eval_inside(ff);
                }
            }
        }
        if f >= last.frame {
            return last.value;
        }
        self.eval_inside(f)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct Action {
    pub name: String,
    pub curves: Vec<FCurve>,
}

impl Action {
    pub fn range(&self) -> (f32, f32) {
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        for c in &self.curves {
            for k in &c.keys {
                lo = lo.min(k.frame);
                hi = hi.max(k.frame);
            }
        }
        if lo > hi { (0.0, 0.0) } else { (lo, hi) }
    }
    pub fn curve_mut(&mut self, bone: Option<&str>, ch: Channel, idx: u8) -> &mut FCurve {
        let pos = self.curves.iter().position(|c| c.bone.as_deref() == bone && c.channel == ch && c.index == idx);
        match pos {
            Some(p) => &mut self.curves[p],
            None => {
                self.curves.push(FCurve { bone: bone.map(|s| s.to_string()), channel: ch, index: idx, keys: vec![], extrapolation: Extrapolation::Constant });
                self.curves.last_mut().unwrap()
            }
        }
    }
    pub fn key_frames(&self) -> Vec<f32> {
        let mut v: Vec<f32> = self.curves.iter().flat_map(|c| c.keys.iter().map(|k| k.frame)).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        v
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct NlaStrip {
    pub action: usize,
    pub start: f32,
    pub repeat: f32,
    pub influence: f32,
    pub mute: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct AnimData {
    pub action: Option<usize>,
    #[serde(default)]
    pub nla: Vec<NlaStrip>,
}

fn apply_curve(c: &FCurve, v: f32, xf: &mut Transform, w: f32, mode: crate::v5::anim5::BlendMode) {
    let i = c.index as usize;
    let target = match c.channel {
        Channel::Location => &mut xf.loc,
        Channel::Rotation => &mut xf.rot,
        Channel::Scale => &mut xf.scale,
        Channel::ShapeKey(_) => return,
    };
    if i < 3 {
        target[i] = crate::v5::anim5::blend(target[i], v, w, mode);
    }
}

/// Evaluate animation into object transforms / poses / shape keys at `frame`.
pub fn evaluate(scene: &mut Scene, frame: f32) {
    let actions = scene.actions.clone();
    let a5 = scene.anim5.clone();
    for o in scene.objects.iter_mut() {
        let mut layers: Vec<(usize, f32, f32, crate::v5::anim5::BlendMode)> = Vec::new(); // (action, local frame, influence, blend)
        for (si, s) in o.anim.nla.iter().enumerate() {
            if s.mute || s.action >= actions.len() {
                continue;
            }
            let (lo, hi) = actions[s.action].range();
            let len = (hi - lo).max(1.0);
            let total = len * s.repeat.max(0.01);
            if frame >= s.start && frame <= s.start + total {
                let local = lo + ((frame - s.start) % len);
                let local = if frame >= s.start + total { hi } else { local };
                layers.push((s.action, local, s.influence.clamp(0.0, 1.0), a5.blend_of(o.id, si)));
            }
        }
        if let Some(a) = o.anim.action {
            if a < actions.len() {
                layers.push((a, frame, 1.0, Default::default()));
            }
        }
        for (ai, f, w, mode) in layers {
            for (ci, c) in actions[ai].curves.iter().enumerate() {
                let val = crate::v5::anim5::eval_curve(c, f, &a5.fmods, ai, ci);
                if c.keys.is_empty() {
                    continue;
                }
                match &c.bone {
                    None => {
                        if let Channel::ShapeKey(k) = c.channel {
                            if let Some(m) = o.mesh_mut() {
                                if let Some(sk) = m.shape_keys.get_mut(k as usize) {
                                    sk.value = crate::v5::anim5::blend(sk.value, val, w, mode);
                                }
                            }
                        } else {
                            apply_curve(c, val, &mut o.xf, w, mode);
                        }
                    }
                    Some(b) => {
                        let idx = o.armature().and_then(|a| a.find(b));
                        if let Some(i) = idx {
                            if o.pose.len() <= i {
                                o.pose.resize(i + 1, Transform::default());
                            }
                            apply_curve(c, val, &mut o.pose[i], w, mode);
                        }
                    }
                }
            }
        }
    }
}

/// Insert keyframes for an object's (or bone's) channel(s) at `frame` with current values.
pub fn insert_keyframe(scene: &mut Scene, obj: u64, bone: Option<&str>, channels: &[Channel], frame: f32, interp: Interp) -> Result<usize, String> {
    let (xf, aname, mut action) = {
        let o = scene.object(obj).ok_or("no such object")?;
        let xf = match bone {
            None => o.xf,
            Some(b) => {
                let a = o.armature().ok_or("not an armature")?;
                let i = a.find(b).ok_or("no such bone")?;
                o.pose.get(i).copied().unwrap_or_default()
            }
        };
        (xf, format!("{}Action", o.name), o.anim.action)
    };
    if action.is_none() {
        scene.actions.push(Action { name: aname, curves: vec![] });
        action = Some(scene.actions.len() - 1);
        scene.object_mut(obj).unwrap().anim.action = action;
    }
    let shape_vals: Vec<f32> = scene.object(obj).and_then(|o| o.mesh()).map(|m| m.shape_keys.iter().map(|k| k.value).collect()).unwrap_or_default();
    let act = &mut scene.actions[action.unwrap()];
    let mut n = 0;
    for &ch in channels {
        match ch {
            Channel::ShapeKey(k) => {
                let v = *shape_vals.get(k as usize).ok_or("no such shape key")?;
                act.curve_mut(None, ch, 0).insert(frame, v, interp);
                n += 1;
            }
            _ => {
                let v = match ch {
                    Channel::Location => xf.loc,
                    Channel::Rotation => xf.rot,
                    _ => xf.scale,
                };
                for i in 0..3u8 {
                    act.curve_mut(bone, ch, i).insert(frame, v[i as usize], interp);
                    n += 1;
                }
            }
        }
    }
    Ok(n)
}

pub fn delete_keyframe(scene: &mut Scene, obj: u64, frame: f32) -> usize {
    let Some(a) = scene.object(obj).and_then(|o| o.anim.action) else { return 0 };
    let mut n = 0;
    if let Some(act) = scene.actions.get_mut(a) {
        for c in &mut act.curves {
            let before = c.keys.len();
            c.keys.retain(|k| (k.frame - frame).abs() > 1e-4);
            n += before - c.keys.len();
        }
    }
    n
}

pub fn set_interpolation(scene: &mut Scene, obj: u64, interp: Interp) {
    if let Some(a) = scene.object(obj).and_then(|o| o.anim.action) {
        if let Some(act) = scene.actions.get_mut(a) {
            for c in &mut act.curves {
                for k in &mut c.keys {
                    k.interp = interp;
                }
            }
        }
    }
}
