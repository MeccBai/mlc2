use super::*;

pub(super) fn failure_message(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(64 * 1024).read_to_end(&mut bytes))
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

pub(super) fn read_worker_result(
    result: &std::path::Path,
    mut run: impl FnMut() -> Result<(), String>,
) -> Result<serde_json::Value, String> {
    let read = || {
        std::fs::read(result)
            .map_err(|error| error.to_string())
            .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
    };
    run()?;
    if let Ok(value) = read() {
        return Ok(value);
    }
    match std::fs::remove_file(result) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Cannot clear invalid CTFE result ({}): {error}",
                result.display()
            ));
        }
    }
    run()?;
    read().map_err(|error| {
        format!(
            "Invalid CTFE result after retry ({}): {error}",
            result.display()
        )
    })
}

#[cfg(test)]
#[test]
fn retries_a_malformed_worker_result() {
    let directory = tempfile::tempdir().unwrap();
    let result = directory
        .path()
        .join("result")
        .with_extension(mlc_manifest::JSON_EXTENSION);
    let mut runs = 0;
    let value = read_worker_result(&result, || {
        assert!(!result.exists());
        runs += 1;
        let bytes = if runs == 1 { "{" } else { "42" };
        std::fs::write(&result, bytes).map_err(|error| error.to_string())
    })
    .unwrap();
    assert_eq!(value, serde_json::json!(42));
    assert_eq!(runs, 2);
}

pub fn worker() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(2).collect();
    if args.len() != 3 {
        return Err("Invalid constant worker arguments".into());
    }
    let layout: Layout =
        serde_json::from_slice(&std::fs::read(&args[1]).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let library = platform::Library::open(Path::new(&args[0]))?;
    let mut output = vec![0u128; layout.size().div_ceil(16).max(1)];
    let value = unsafe {
        let function = library.entry()?;
        function(output.as_mut_ptr().cast(), worker_output);
        read(&layout, output.as_ptr().cast())
    };
    // Copy library-backed strings before unloading the library.
    let encoded = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    std::fs::write(&args[2], encoded).map_err(|e| e.to_string())?;
    Ok(())
}

extern "C" fn worker_output(text: *const u8, len: u64, newline: i32) {
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static REMAINING: AtomicUsize = AtomicUsize::new(64 * 1024);
    let wanted = len.saturating_add(u64::from(newline != 0));
    let available = REMAINING
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |budget| {
            Some(budget.saturating_sub(wanted.min(budget as u64) as usize))
        })
        .unwrap_or_default();
    let written = len.min(available as u64) as usize;
    let mut output = std::io::stdout().lock();
    if written != 0 {
        let _ = output.write_all(unsafe { std::slice::from_raw_parts(text, written) });
    }
    if newline != 0 && written < available {
        let _ = output.write_all(b"\n");
    }
    let _ = output.flush();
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
            Layout::Pointer { .. } => {
                Value::String(std::ptr::read_unaligned(data.cast::<usize>()).to_string())
            }
            Layout::String => {
                let pointer = std::ptr::read_unaligned(data.cast::<*const u8>());
                let length =
                    std::ptr::read_unaligned(data.add(std::mem::size_of::<usize>()).cast::<u64>())
                        as usize;
                Value::String(if length == 0 {
                    String::new()
                } else {
                    String::from_utf8_lossy(std::slice::from_raw_parts(pointer, length))
                        .into_owned()
                })
            }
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
