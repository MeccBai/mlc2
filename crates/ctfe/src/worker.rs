//! Shared host transport. Only the caller and its generated bridge know the payload.
use super::WORKER_ARGUMENT;
use mlc_builder::artifacts::{from_binary, to_binary};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

#[derive(serde::Serialize, serde::Deserialize)]
struct Header {
    library: PathBuf,
    entry: String,
    scratch: usize,
}

fn request(header: &Header, args: &[u8]) -> Result<Vec<u8>, String> {
    let header = to_binary(header)?;
    let len = u32::try_from(header.len()).map_err(|_| "Host request header too large")?;
    let mut bytes = Vec::with_capacity(4 + header.len() + args.len());
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(args);
    Ok(bytes)
}

fn parse(bytes: &[u8]) -> Result<(Header, &[u8]), String> {
    let (len, rest) = bytes
        .split_at_checked(4)
        .ok_or("Missing host request header")?;
    let len = u32::from_le_bytes(len.try_into().unwrap()) as usize;
    let (header, args) = rest.split_at_checked(len).ok_or("Truncated host header")?;
    Ok((from_binary(header)?, args))
}

pub(super) fn execute(
    worker: &Path,
    library: &Path,
    entry: &str,
    args: &[u8],
    scratch: usize,
    timeout: Duration,
    report: fn(&[u8]),
) -> Result<(Vec<u8>, Vec<u8>), String> {
    static POOL: OnceLock<mlc_host::Pool> = OnceLock::new();
    let pool = POOL.get_or_init(|| mlc_host::Pool::new(worker, WORKER_ARGUMENT));
    let header = Header {
        library: library.canonicalize().map_err(|e| e.to_string())?,
        entry: entry.into(),
        scratch,
    };
    // A rejected check carries its explanation in this worker's transcript.
    // Capture it before the pool releases the worker, even for parallel calls.
    let mut explanation = String::new();
    pool.execute_with_failure_output(&request(&header, args)?, timeout, |bytes| {
        report(bytes);
        explanation = String::from_utf8_lossy(bytes).trim_end().to_owned();
    })
    // An explicit override may intentionally reject without printing anything.
    .map_err(|reason| {
        if reason.is_empty() {
            explanation
        } else {
            reason
        }
    })
}

// The generated bridge calls this synchronously with live storage. In particular
// a returned string can refer to the argument buffer or the loaded library.
unsafe extern "C" fn append(context: *mut u8, data: *const u8, len: u64) {
    if len == 0 {
        return;
    }
    unsafe {
        let result = &mut *context.cast::<Vec<u8>>();
        result.extend_from_slice(std::slice::from_raw_parts(data, len as usize));
    }
}

pub fn worker() -> Result<(), String> {
    let mut libraries = HashMap::<PathBuf, mlc_host::Library>::new();
    mlc_host::serve(|request| {
        let (header, args) = parse(request)?;
        let library = match libraries.entry(header.library) {
            std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let library = mlc_host::Library::open(slot.key())?;
                slot.insert(library)
            }
        };
        let mut aligned = vec![0u128; args.len().div_ceil(16).max(1)];
        let mut scratch = vec![0u128; header.scratch.div_ceil(16).max(1)];
        let mut result = Vec::<u8>::new();
        unsafe {
            std::ptr::copy_nonoverlapping(args.as_ptr(), aligned.as_mut_ptr().cast(), args.len());
            let function = library.entry(&header.entry)?;
            function(
                scratch.as_mut_ptr().cast(),
                mlc_host::output,
                aligned.as_mut_ptr().cast(),
                args.len() as u64,
                append,
                std::ptr::from_mut(&mut result).cast(),
            );
        }
        Ok(result)
    })
}

#[test]
fn opaque_arguments_preserve_binary_and_reject_incomplete_headers() {
    let h = Header {
        library: "a.dll".into(),
        entry: "test".into(),
        scratch: 16,
    };
    let args = b"\0\n\xff";
    let bytes = request(&h, args).unwrap();
    let (header, data) = parse(&bytes).unwrap();
    assert_eq!(header.scratch, 16);
    assert_eq!(data, args);
    for n in 0..bytes.len() - args.len() {
        assert!(parse(&bytes[..n]).is_err());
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
