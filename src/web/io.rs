//! Publication is transactional. The JS host checks overwrite policy before dispatch
//! and replaces the page snapshot only after validation of the response and bytes.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) fn response(f: impl FnOnce() -> Result<Value, String>) -> String {
    match f() {
        Ok(Value::Object(mut fields)) => {
            fields.insert("ok".into(), Value::Bool(true));
            Value::Object(fields).to_string()
        }
        Ok(_) => error_json("Invalid media result"),
        Err(e) => error_json(e),
    }
}

pub(crate) fn error_json(message: impl AsRef<str>) -> String {
    json!({"ok":false,"error":message.as_ref()}).to_string()
}

pub(crate) fn validate_input(path: &str) -> Result<(), String> {
    super::fs::read(path).map(|_| ()).map_err(|e| e.to_string())
}

pub(crate) struct TempOutput(PathBuf);
impl TempOutput {
    pub(crate) fn new(output: &str, _overwrite: bool) -> Result<Self, String> {
        if output.trim().is_empty() {
            return Err("Empty output path".into());
        }
        Ok(Self(output.into()))
    }
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
    pub(crate) fn commit(self) -> Result<PathBuf, String> {
        if super::size() == 0 {
            return Err("Empty media output".into());
        }
        Ok(self.0)
    }
}
pub(crate) fn output_size(_: &Path) -> i64 {
    super::size() as i64
}
