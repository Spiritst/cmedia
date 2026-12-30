use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Contain codec panics at the Rust boundary, before returning to Candle's C ABI.
pub(crate) fn response(f: impl FnOnce() -> Result<Value, String>) -> String {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(Value::Object(fields))) => success_json(fields),
        Ok(Ok(_)) => error_json("invalid audio response"),
        Ok(Err(message)) => error_json(message),
        Err(_) => error_json("audio codec failed while processing input"),
    }
}

/// Build the standard `{"ok":false,"error":"..."}` JSON response.
pub(crate) fn error_json(message: impl AsRef<str>) -> String {
    json!({"ok": false, "error": message.as_ref()}).to_string()
}

/// Build a standard success response by inserting common fields.
pub(crate) fn success_json(mut fields: serde_json::Map<String, Value>) -> String {
    fields.insert("ok".into(), Value::Bool(true));
    Value::Object(fields).to_string()
}

/// Reject blank paths, missing inputs and directories before invoking a decoder.
pub(crate) fn validate_input(path: &str) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("input path is empty".into());
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read input {path}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("input is not a regular file: {path}"));
    }
    Ok(())
}

/// A temporary file in the destination directory that is atomically renamed
/// only after the encoder succeeds. A failed operation leaves no partial file.
pub(crate) struct TempOutput {
    temp: PathBuf,
    final_path: PathBuf,
    overwrite: bool,
    committed: bool,
}

impl TempOutput {
    /// Reserve a sibling temporary path and check overwrite policy up front.
    pub(crate) fn new(output: &str, overwrite: bool) -> Result<Self, String> {
        if output.trim().is_empty() {
            return Err("output path is empty".into());
        }
        let final_path = PathBuf::from(output);
        if final_path.exists() {
            if final_path.is_dir() {
                return Err(format!("output path is a directory: {output}"));
            }
            if !overwrite {
                return Err(format!(
                    "output already exists (pass overwrite: true to replace it): {output}"
                ));
            }
        }
        let parent = final_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        if !parent.exists() {
            std::fs::create_dir_all(&parent)
                .map_err(|e| format!("cannot create output directory {}: {e}", parent.display()))?;
        }
        let stem = final_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("audio");
        let extension = final_path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| format!(".{s}"))
            .unwrap_or_default();
        let pid = std::process::id();
        let temp = loop {
            let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".{stem}.candle-media-{pid}-{id}{extension}"));
            match std::fs::File::create_new(&path) {
                Ok(_) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
            }
        };
        Ok(Self {
            temp,
            final_path,
            overwrite,
            committed: false,
        })
    }

    /// Temporary path for the encoder.
    pub(crate) fn path(&self) -> &Path {
        &self.temp
    }

    /// Move the completed file into place, replacing the destination if allowed.
    pub(crate) fn commit(mut self) -> Result<PathBuf, String> {
        if output_size(&self.temp) == 0 {
            return Err("encoder produced an empty output".into());
        }
        if !self.overwrite {
            // Publish without replacing a destination created during encoding.
            std::fs::hard_link(&self.temp, &self.final_path)
                .map_err(|e| format!("cannot publish {}: {e}", self.final_path.display()))?;
            // Drop unlinks only the temporary name.
            return Ok(self.final_path.clone());
        }
        std::fs::rename(&self.temp, &self.final_path).map_err(|e| {
            format!(
                "cannot move output into place {}: {e}",
                self.final_path.display()
            )
        })?;
        self.committed = true;
        Ok(self.final_path.clone())
    }
}

impl Drop for TempOutput {
    /// Remove the temporary output if publication did not complete.
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

/// Size in bytes, or 0 when metadata is unavailable.
pub(crate) fn output_size(path: &Path) -> i64 {
    std::fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0)
}
