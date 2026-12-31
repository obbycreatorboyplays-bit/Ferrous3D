//! Drivers (0.3.0): object channels computed every evaluation from an expression and variables
//! that read other objects' transforms. Expressions use Python syntax. Simple math expressions are
//! evaluated by a fast built-in evaluator; anything else (conditionals, comprehensions, `math`
//! module calls the built-in evaluator doesn't know) goes to RustPython through a hook installed
//! by the scripting crate (`rb_script::install_driver_hook`).
use crate::anim::Channel;
use crate::scene::Scene;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum DriverVarKind {
    /// One component of another object's location / rotation (radians) / scale.
    Transform { object: u64, channel: Channel, index: u8, #[serde(default)] world_space: bool },
    /// Distance between two objects' world origins.
    Distance { a: u64, b: u64 },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DriverVar {
    pub name: String,
    pub kind: DriverVarKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Driver {
    /// Driven channel: Location / Rotation (radians) / Scale with `index`, or ShapeKey(k).
    pub channel: Channel,
    pub index: u8,
    pub expression: String,
    pub variables: Vec<DriverVar>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Last error, for the UI (not saved).
    #[serde(skip)]
    pub error: Option<String>,
}
fn yes() -> bool {
    true
}

pub type PyHook = fn(&str, &[(String, f64)]) -> Result<f64, String>;
static PY_HOOK: OnceLock<PyHook> = OnceLock::new();

/// Install the Python fallback evaluator (done by rb-script).
pub fn set_python_hook(h: PyHook) {
    let _ = PY_HOOK.set(h);
}
pub fn has_python() -> bool {
    PY_HOOK.get().is_some()
}

/// Evaluate a driver expression with variables. Built-in evaluator first, then Python.
pub fn eval_expression(expr: &str, vars: &[(String, f64)]) -> Result<f64, String> {
    match Parser::new(expr, vars).parse() {
        Ok(v) => Ok(v),
        Err(e) => match PY_HOOK.get() {
            Some(h) => h(expr, vars),
            None => Err(e),
        },
    }
}

fn var_value(scene: &Scene, k: &DriverVarKind) -> Result<f64, String> {
    match k {
        DriverVarKind::Transform { object, channel, index, world_space } => {
            let o = scene.object(*object).ok_or("driver variable: object missing")?;
            let xf = if *world_space { crate::scene::Transform::from_matrix(scene.world_matrix(*object)) } else { o.xf };
            let v: Vec3 = match channel {
                Channel::Location => xf.loc,
                Channel::Rotation => xf.rot,
                Channel::Scale => xf.scale,
                Channel::ShapeKey(sk) => {
                    let m = o.mesh().ok_or("driver variable: not a mesh")?;
                    return Ok(m.shape_keys.get(*sk as usize).map(|s| s.value).unwrap_or(0.0) as f64);
                }
            };
            Ok(v[(*index as usize).min(2)] as f64)
        }
        DriverVarKind::Distance { a, b } => {
            let pa = scene.world_matrix(*a).transform_point3(Vec3::ZERO);
            let pb = scene.world_matrix(*b).transform_point3(Vec3::ZERO);
            Ok(pa.distance(pb) as f64)
        }
    }
}

/// Apply all enabled drivers in the scene at `frame` (after animation, before parenting).
pub fn apply_drivers(scene: &mut Scene, frame: f32) {
    if !scene.objects.iter().any(|o| !o.drivers.is_empty()) {
        return;
    }
    // two passes so drivers reading driven objects settle (simple dependency handling)
    for _ in 0..2 {
        for oi in 0..scene.objects.len() {
            for di in 0..scene.objects[oi].drivers.len() {
                let d = scene.objects[oi].drivers[di].clone();
                if !d.enabled {
                    continue;
                }
                let mut vars: Vec<(String, f64)> = vec![("frame".into(), frame as f64)];
                let mut err = None;
                for v in &d.variables {
                    match var_value(scene, &v.kind) {
                        Ok(x) => vars.push((v.name.clone(), x)),
                        Err(e) => err = Some(e),
                    }
                }
                let r = match err {
                    Some(e) => Err(e),
                    None => eval_expression(&d.expression, &vars),
                };
                let o = &mut scene.objects[oi];
                match r {
                    Ok(val) if val.is_finite() => {
                        let val = val as f32;
                        let i = (d.index as usize).min(2);
                        match d.channel {
                            Channel::Location => o.xf.loc[i] = val,
                            Channel::Rotation => o.xf.rot[i] = val,
                            Channel::Scale => o.xf.scale[i] = val,
                            Channel::ShapeKey(k) => {
                                if let Some(sk) = o.mesh_mut().and_then(|m| m.shape_keys.get_mut(k as usize)) {
                                    sk.value = val;
                                }
                            }
                        }
                        o.drivers[di].error = None;
                    }
                    Ok(_) => o.drivers[di].error = Some("result is not a finite number".into()),
                    Err(e) => o.drivers[di].error = Some(e),
                }
            }
        }
    }
}

// ---------------------------------------------------------------- built-in expression evaluator

struct Parser<'a> {
    s: Vec<char>,
    i: usize,
    vars: HashMap<&'a str, f64>,
}

impl<'a> Parser<'a> {
    fn new(src: &str, vars: &'a [(String, f64)]) -> Self {
        Parser { s: src.chars().collect(), i: 0, vars: vars.iter().map(|(k, v)| (k.as_str(), *v)).collect() }
    }
    fn parse(&mut self) -> Result<f64, String> {
        let v = self.ternary()?;
        self.ws();
        if self.i < self.s.len() {
            return Err(format!("unexpected '{}' at {}", self.s[self.i], self.i));
        }
        Ok(v)
    }
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_whitespace() {
            self.i += 1;
        }
    }
    fn eat(&mut self, t: &str) -> bool {
        self.ws();
        let c: Vec<char> = t.chars().collect();
        if self.s.len() >= self.i + c.len() && self.s[self.i..self.i + c.len()] == c[..] {
            // don't split identifiers/keywords
            if c[0].is_alphabetic() {
                if let Some(n) = self.s.get(self.i + c.len()) {
                    if n.is_alphanumeric() || *n == '_' {
                        return false;
                    }
                }
            }
            self.i += c.len();
            true
        } else {
            false
        }
    }
    // a if cond else b
    fn ternary(&mut self) -> Result<f64, String> {
        let a = self.or()?;
        let save = self.i;
        if self.eat("if") {
            let c = self.or()?;
            if !self.eat("else") {
                return Err("expected else".into());
            }
            let b = self.ternary()?;
            return Ok(if c != 0.0 { a } else { b });
        }
        self.i = save;
        Ok(a)
    }
    fn or(&mut self) -> Result<f64, String> {
        let mut a = self.and()?;
        while self.eat("or") {
            let b = self.and()?;
            a = if a != 0.0 { a } else { b };
        }
        Ok(a)
    }
    fn and(&mut self) -> Result<f64, String> {
        let mut a = self.not()?;
        while self.eat("and") {
            let b = self.not()?;
            a = if a == 0.0 { a } else { b };
        }
        Ok(a)
    }
    fn not(&mut self) -> Result<f64, String> {
        if self.eat("not") {
            let v = self.not()?;
            return Ok(if v == 0.0 { 1.0 } else { 0.0 });
        }
        self.cmp()
    }
    fn cmp(&mut self) -> Result<f64, String> {
        let a = self.add()?;
        for (op, f) in [("<=", 0), (">=", 1), ("==", 2), ("!=", 3), ("<", 4), (">", 5)] {
            if self.eat(op) {
                let b = self.add()?;
                let r = match f {
                    0 => a <= b,
                    1 => a >= b,
                    2 => a == b,
                    3 => a != b,
                    4 => a < b,
                    _ => a > b,
                };
                return Ok(if r { 1.0 } else { 0.0 });
            }
        }
        Ok(a)
    }
    fn add(&mut self) -> Result<f64, String> {
        let mut a = self.mul()?;
        loop {
            if self.eat("+") {
                a += self.mul()?;
            } else if self.eat("-") {
                a -= self.mul()?;
            } else {
                return Ok(a);
            }
        }
    }
    fn mul(&mut self) -> Result<f64, String> {
        let mut a = self.unary()?;
        loop {
            self.ws();
            if self.s.get(self.i) == Some(&'*') && self.s.get(self.i + 1) == Some(&'*') {
                return Ok(a);
            }
            if self.eat("//") {
                let b = self.unary()?;
                a = (a / b).floor();
            } else if self.eat("*") {
                a *= self.unary()?;
            } else if self.eat("/") {
                let b = self.unary()?;
                if b == 0.0 {
                    return Err("division by zero".into());
                }
                a /= b;
            } else if self.eat("%") {
                let b = self.unary()?;
                a = a - b * (a / b).floor(); // Python modulo
            } else {
                return Ok(a);
            }
        }
    }
    fn unary(&mut self) -> Result<f64, String> {
        if self.eat("-") {
            return Ok(-self.unary()?);
        }
        if self.eat("+") {
            return self.unary();
        }
        self.pow()
    }
    fn pow(&mut self) -> Result<f64, String> {
        let a = self.atom()?;
        if self.eat("**") {
            let b = self.unary()?; // right-assoc, binds tighter than unary on the left
            return Ok(a.powf(b));
        }
        Ok(a)
    }
    fn atom(&mut self) -> Result<f64, String> {
        self.ws();
        let Some(&c) = self.s.get(self.i) else { return Err("unexpected end".into()) };
        if c == '(' {
            self.i += 1;
            let v = self.ternary()?;
            if !self.eat(")") {
                return Err("expected )".into());
            }
            return Ok(v);
        }
        if c.is_ascii_digit() || c == '.' {
            let st = self.i;
            while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == '.') {
                self.i += 1;
            }
            if self.i < self.s.len() && (self.s[self.i] == 'e' || self.s[self.i] == 'E') {
                let save = self.i;
                self.i += 1;
                if self.i < self.s.len() && (self.s[self.i] == '-' || self.s[self.i] == '+') {
                    self.i += 1;
                }
                if self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                    while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                        self.i += 1;
                    }
                } else {
                    self.i = save;
                }
            }
            let t: String = self.s[st..self.i].iter().collect();
            return t.parse::<f64>().map_err(|_| format!("bad number '{t}'"));
        }
        if c.is_alphabetic() || c == '_' {
            let st = self.i;
            while self.i < self.s.len() && (self.s[self.i].is_alphanumeric() || self.s[self.i] == '_' || self.s[self.i] == '.') {
                self.i += 1;
            }
            let mut name: String = self.s[st..self.i].iter().collect();
            if let Some(stripped) = name.strip_prefix("math.") {
                name = stripped.to_string();
            }
            self.ws();
            if self.s.get(self.i) == Some(&'(') {
                self.i += 1;
                let mut args = vec![];
                self.ws();
                if self.s.get(self.i) != Some(&')') {
                    loop {
                        args.push(self.ternary()?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                }
                if !self.eat(")") {
                    return Err("expected )".into());
                }
                return call(&name, &args);
            }
            return match name.as_str() {
                "pi" => Ok(std::f64::consts::PI),
                "e" => Ok(std::f64::consts::E),
                "tau" => Ok(std::f64::consts::TAU),
                "True" => Ok(1.0),
                "False" => Ok(0.0),
                _ => self.vars.get(name.as_str()).copied().ok_or_else(|| format!("unknown name '{name}'")),
            };
        }
        Err(format!("unexpected '{c}'"))
    }
}

fn call(name: &str, a: &[f64]) -> Result<f64, String> {
    let need = |n: usize| if a.len() == n { Ok(()) } else { Err(format!("{name}() takes {n} argument(s)")) };
    Ok(match name {
        "sin" => { need(1)?; a[0].sin() }
        "cos" => { need(1)?; a[0].cos() }
        "tan" => { need(1)?; a[0].tan() }
        "asin" => { need(1)?; a[0].asin() }
        "acos" => { need(1)?; a[0].acos() }
        "atan" => { need(1)?; a[0].atan() }
        "atan2" => { need(2)?; a[0].atan2(a[1]) }
        "sqrt" => { need(1)?; a[0].sqrt() }
        "exp" => { need(1)?; a[0].exp() }
        "log" => if a.len() == 2 { a[0].ln() / a[1].ln() } else { need(1)?; a[0].ln() },
        "log10" => { need(1)?; a[0].log10() }
        "abs" | "fabs" => { need(1)?; a[0].abs() }
        "floor" => { need(1)?; a[0].floor() }
        "ceil" => { need(1)?; a[0].ceil() }
        "round" => { need(1)?; a[0].round() }
        "int" | "trunc" => { need(1)?; a[0].trunc() }
        "float" => { need(1)?; a[0] }
        "radians" => { need(1)?; a[0].to_radians() }
        "degrees" => { need(1)?; a[0].to_degrees() }
        "pow" => { need(2)?; a[0].powf(a[1]) }
        "fmod" => { need(2)?; a[0] % a[1] }
        "min" if !a.is_empty() => a.iter().copied().fold(f64::INFINITY, f64::min),
        "max" if !a.is_empty() => a.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        "clamp" => if a.len() == 1 { a[0].clamp(0.0, 1.0) } else { need(3)?; a[0].clamp(a[1].min(a[2]), a[2].max(a[1])) },
        "lerp" => { need(3)?; a[0] + (a[1] - a[0]) * a[2] }
        "smoothstep" => { need(3)?; let t = ((a[2] - a[0]) / (a[1] - a[0])).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
        "sign" => { need(1)?; if a[0] > 0.0 { 1.0 } else if a[0] < 0.0 { -1.0 } else { 0.0 } }
        _ => return Err(format!("unknown function '{name}'")),
    })
}
