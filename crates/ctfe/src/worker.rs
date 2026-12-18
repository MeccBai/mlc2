use super::{Layout, WORKER_ARGUMENT};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

pub(super) fn execute(
    worker: &Path,
    library: &Path,
    entry: &str,
    args: &[u8],
    layout: &Layout,
    timeout: Duration,
    report: fn(&[u8]),
) -> Result<(Value, Vec<u8>), String> {
    static POOL: OnceLock<mlc_host::Pool> = OnceLock::new();
    let pool = POOL.get_or_init(|| mlc_host::Pool::new(worker, WORKER_ARGUMENT));
    // The binary tail is passed to the bridge without JSON conversions.
    let path = library.canonicalize().map_err(|e| e.to_string())?;
    let mut request = serde_json::to_vec(&(path, entry, layout)).map_err(|e| e.to_string())?;
    request.push(b'\n');
    request.extend_from_slice(args);
    read_worker_result(|| pool.execute_with_failure_output(&request, timeout, report))
}

fn read_worker_result(
    mut run: impl FnMut() -> Result<(Vec<u8>, Vec<u8>), String>,
) -> Result<(Value, Vec<u8>), String> {
    let (response, log) = run()?;
    if let Ok(value) = serde_json::from_slice(&response) {
        return Ok((value, log));
    }
    let (response, log) = run()?;
    let value = serde_json::from_slice(&response)
        .map_err(|error| format!("Invalid CTFE result after retry: {error}"))?;
    Ok((value, log))
}

#[test]
fn retries_a_malformed_worker_result() {
    let mut responses = [(b"{".to_vec(), vec![]), (b"42".to_vec(), vec![1])].into_iter();
    let result = read_worker_result(|| Ok(responses.next().unwrap())).unwrap();
    assert_eq!(result, (serde_json::json!(42), vec![1]));
}

pub fn worker() -> Result<(), String> {
    let mut libraries = HashMap::<PathBuf, mlc_host::Library>::new();
    mlc_host::serve(|request| {
        let end = request
            .iter()
            .position(|b| *b == b'\n')
            .ok_or("Missing CTFE request header")?;
        let (path, entry, layout): (PathBuf, String, Layout) =
            serde_json::from_slice(&request[..end]).map_err(|e| e.to_string())?;
        let library = match libraries.entry(path) {
            std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let library = mlc_host::Library::open(slot.key())?;
                slot.insert(library)
            }
        };
        let args = &request[end + 1..];
        let mut aligned = vec![0u128; args.len().div_ceil(16).max(1)];
        let mut output = vec![0u128; layout.size().div_ceil(16).max(1)];
        // Bridge and layout are generated together by the compiler. Copy any
        // library-backed strings before releasing the aligned argument storage.
        let value = unsafe {
            std::ptr::copy_nonoverlapping(args.as_ptr(), aligned.as_mut_ptr().cast(), args.len());
            let function = library.entry(&entry)?;
            function(
                output.as_mut_ptr().cast(),
                mlc_host::output,
                aligned.as_ptr().cast(),
            );
            read(&layout, output.as_ptr().cast())
        };
        serde_json::to_vec(&value).map_err(|e| e.to_string())
    })
}
unsafe fn read(layout: &Layout, data: *const u8) -> Value {
    unsafe {
        match layout {
            Layout::Integer {
                size,
                signed,
                boolean,
            } => {
                let mut raw = [0u8; 16];
                #[cfg(target_endian = "little")]
                let n = {
                    std::ptr::copy_nonoverlapping(data, raw.as_mut_ptr(), *size);
                    u128::from_le_bytes(raw)
                };
                #[cfg(target_endian = "big")]
                let n = {
                    std::ptr::copy_nonoverlapping(data, raw.as_mut_ptr().add(16 - size), *size);
                    u128::from_be_bytes(raw)
                };
                let text = if *boolean {
                    (n & 1 != 0).to_string()
                } else if *signed {
                    let shift = 128 - size * 8;
                    ((n << shift) as i128 >> shift).to_string()
                } else {
                    n.to_string()
                };
                Value::String(text)
            }
            Layout::Float { size } => Value::String(
                if *size == 4 {
                    std::ptr::read_unaligned(data.cast::<f32>()) as f64
                } else {
                    std::ptr::read_unaligned(data.cast::<f64>())
                }
                .to_string(),
            ),
            Layout::String {
                data_offset,
                length_offset,
                ..
            } => {
                let pointer = std::ptr::read_unaligned(data.add(*data_offset).cast::<*const u8>());
                let length =
                    std::ptr::read_unaligned(data.add(*length_offset).cast::<u64>()) as usize;
                Value::String(if length == 0 {
                    String::new()
                } else {
                    String::from_utf8_lossy(std::slice::from_raw_parts(pointer, length))
                        .into_owned()
                })
            }
            Layout::Array {
                stride,
                length,
                element,
                ..
            } => Value::Array(
                (0..*length)
                    .map(|i| read(element, data.add(i * stride)))
                    .collect(),
            ),
            Layout::Aggregate { fields, .. } => Value::Array(
                fields
                    .iter()
                    .map(|(offset, field)| read(field, data.add(*offset)))
                    .collect(),
            ),
        }
    }
}

pub(super) fn worker_path(executable: &Path) -> Result<PathBuf, String> {
    let name = format!("mlc-build{}", mlc_manifest::EXE_SUFFIX);
    executable
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .map(|root| root.join(&name))
        .find(|path| path.is_file())
        .ok_or_else(|| {
            format!(
                "CTFE worker not found beside {} or its build directory ancestors",
                executable.display()
            )
        })
}

#[cfg(test)]
mod worker_path_tests {
    use super::*;
    #[test]
    fn finds_workers_in_installations_and_both_cargo_test_layouts() {
        let root = tempfile::tempdir().unwrap();
        let worker = root
            .path()
            .join(format!("mlc-build{}", mlc_manifest::EXE_SUFFIX));
        std::fs::write(&worker, []).unwrap();
        for path in [
            "mlc-build-test.exe",
            "deps/mlc-build-test.exe",
            "build/mlc/hash/out/mlc-build-test.exe",
        ] {
            assert_eq!(worker_path(&root.path().join(path)).unwrap(), worker);
        }
    }
}
