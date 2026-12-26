use serde::Serialize;
use serde_json::Value;

pub fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// The linker executable can outweigh all other inputs combined. Split large
/// digests within the build pool, keeping the exact same cache representation.
pub fn link_input_hash(bytes: &[u8]) -> String {
    if bytes.len() < 1024 * 1024 || rayon::current_thread_index().is_none() {
        return content_hash(bytes);
    }
    blake3::Hasher::new()
        .update_rayon(bytes)
        .finalize()
        .to_hex()
        .to_string()
}

/// JSON is only an internal canonical hashing representation, not the disk format.
/// Object keys are ordered; source spans do not affect the semantic fingerprint.
pub fn semantic_hash(value: &impl Serialize) -> Result<String, String> {
    let mut value = serde_json::to_value(value).map_err(|e| e.to_string())?;
    strip_positions(&mut value);
    canonical_hash(&value)
}

pub(super) fn canonical_hash(value: &Value) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    Ok(content_hash(&bytes))
}

pub(super) fn strip_positions(value: &mut Value) {
    match value {
        Value::Object(fields)
            if fields.len() == 3
                && fields.contains_key("start")
                && fields.contains_key("end")
                && fields.contains_key("context") =>
        {
            *value = Value::Null
        }
        Value::Object(fields) => {
            fields.retain(|key, _| !key.ends_with("_span"));
            fields.values_mut().for_each(strip_positions);
        }
        Value::Array(values) => values.iter_mut().for_each(strip_positions),
        _ => {}
    }
}

#[test]
fn link_input_digests_match_existing_cache_entries() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let data = vec![7; 1024 * 1024 + 1];
    for bytes in [&data[..31], &data[..]] {
        assert_eq!(pool.install(|| link_input_hash(bytes)), content_hash(bytes));
    }
}
