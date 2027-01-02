//! Browser-only entry points. Each synchronous request borrows a set of immutable
//! input snapshots and returns metadata plus at most one output byte buffer.
//! No filesystem, network, JS callbacks, or managed Candle pointers enter Wasm.
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

pub(crate) mod backend;
pub(crate) mod fs;
pub(crate) mod io;

#[derive(Default)]
struct Job {
    staging: Vec<u8>,
    inputs: BTreeMap<String, Arc<[u8]>>,
    output: Vec<u8>,
    response: String,
}

thread_local! {
    static JOB: RefCell<Job> = RefCell::new(Job::default());
}

/// The page uploads a single input (path followed by bytes) or a short JSON request.
#[unsafe(no_mangle)]
pub extern "C" fn reserve(size: usize) -> *mut u8 {
    JOB.with_borrow_mut(|job| {
        job.staging.clear();
        if size > 268435456 || job.staging.try_reserve_exact(size).is_err() {
            return std::ptr::null_mut();
        }
        job.staging.resize(size, 0);
        job.staging.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn input(split: usize) -> bool {
    JOB.with_borrow_mut(|job| {
        if split > job.staging.len() {
            return false;
        }
        let (name, bytes) = job.staging.split_at(split);
        let Ok(key) = std::str::from_utf8(name) else {
            return false;
        };
        job.inputs.insert(key.into(), Arc::from(bytes));
        job.staging = Vec::new();
        true
    })
}

/// Arguments are supplied in the same order as the public Candle declarations.
fn dispatch(op: i32, v: &Value) -> String {
    let text = |i: usize| v[i].as_str().unwrap_or("");
    let num = |i: usize| v[i].as_i64().unwrap_or(0);
    let yes = |i: usize| v[i].as_bool().unwrap_or_else(|| num(i) != 0);
    match op {
        1 => crate::audio_probe_json(text(0)),
        2 => crate::audio_convert_json(text(0), text(1), text(2), num(3), num(4), num(5), yes(6)),
        3 => crate::audio_trim_json(
            text(0),
            text(1),
            text(2),
            num(3),
            num(4),
            num(5),
            num(6),
            num(7),
            yes(8),
        ),
        4 => crate::audio_merge_json(text(0), text(1), text(2), num(3), num(4), num(5), yes(6)),
        5 => crate::audio_normalize_json(
            text(0),
            text(1),
            text(2),
            v[3].as_f64().unwrap_or(f64::NAN),
            num(4),
            num(5),
            num(6),
            yes(7),
        ),
        6 => crate::audio_waveform_json(text(0), num(1)),
        7 => crate::audio_extract_pcm_json(text(0), text(1), text(2), num(3), num(4), yes(5)),
        8 => crate::audio_encode_pcm_json(
            text(0),
            text(1),
            text(2),
            num(3),
            num(4),
            text(5),
            num(6),
            yes(7),
        ),
        _ => io::error_json("Unknown browser media operation"),
    }
}

/// The adapter only publishes successful results to the page-local file map.
#[unsafe(no_mangle)]
pub extern "C" fn perform(op: i32) -> usize {
    let request = JOB.with_borrow_mut(|job| std::mem::take(&mut job.staging));
    let reply = match serde_json::from_slice(&request) {
        Ok(args) => dispatch(op, &args),
        Err(e) => io::error_json(e.to_string()),
    };
    JOB.with_borrow_mut(|job| {
        job.response = reply;
        job.inputs.clear();
        job.response.len()
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn response() -> *const u8 {
    JOB.with_borrow(|job| job.response.as_ptr())
}
#[unsafe(no_mangle)]
pub extern "C" fn output() -> *const u8 {
    JOB.with_borrow(|job| job.output.as_ptr())
}
#[unsafe(no_mangle)]
pub extern "C" fn size() -> usize {
    JOB.with_borrow(|job| job.output.len())
}
#[unsafe(no_mangle)]
pub extern "C" fn clear() {
    JOB.with_borrow_mut(|job| *job = Job::default());
}
