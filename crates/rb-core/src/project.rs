//! .rblend project files (gzip-compressed JSON) and undo history.
use crate::scene::Scene;
use anyhow::{bail, Result};
use std::io::{Read, Write};

pub mod b64 {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;
    pub fn serialize<S: Serializer>(v: &Arc<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(v.as_slice()))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Vec<u8>>, D::Error> {
        let s = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD.decode(s).map(Arc::new).map_err(serde::de::Error::custom)
    }
}

const MAGIC: &[u8] = b"RBLEND1\n";

pub fn save(scene: &Scene) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(scene)?;
    let mut out = MAGIC.to_vec();
    let mut enc = flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
    enc.write_all(&json)?;
    enc.finish()?;
    Ok(out)
}

pub fn load(bytes: &[u8]) -> Result<Scene> {
    if !bytes.starts_with(MAGIC) {
        bail!("not a .rblend file");
    }
    let mut dec = flate2::read::GzDecoder::new(&bytes[MAGIC.len()..]);
    let mut json = Vec::new();
    dec.read_to_end(&mut json)?;
    Ok(serde_json::from_slice(&json)?)
}

/// Snapshot undo stack (images share pixel buffers via Arc, so snapshots are cheap).
#[derive(Default)]
pub struct History {
    undo: Vec<(String, Scene)>,
    redo: Vec<(String, Scene)>,
    pub limit: usize,
}

impl History {
    pub fn new() -> Self {
        History { undo: vec![], redo: vec![], limit: 48 }
    }
    /// Record state *before* an operation.
    pub fn push(&mut self, label: &str, before: &Scene) {
        self.undo.push((label.to_string(), before.clone()));
        if self.undo.len() > self.limit.max(1) {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    pub fn undo(&mut self, cur: &mut Scene) -> Option<String> {
        let (l, s) = self.undo.pop()?;
        self.redo.push((l.clone(), std::mem::replace(cur, s)));
        Some(l)
    }
    pub fn redo(&mut self, cur: &mut Scene) -> Option<String> {
        let (l, s) = self.redo.pop()?;
        self.undo.push((l.clone(), std::mem::replace(cur, s)));
        Some(l)
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn labels(&self) -> Vec<String> {
        self.undo.iter().map(|x| x.0.clone()).collect()
    }
}
