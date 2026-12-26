use serde::{Serialize, de::DeserializeOwned};

const MAGIC: &[u8; 8] = b"MLCSYM\0\0";

pub fn to_binary<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    encode_into(Vec::new(), value)
}

pub(super) fn encode_into(mut bytes: Vec<u8>, value: &impl Serialize) -> Result<Vec<u8>, String> {
    bytes.extend_from_slice(MAGIC);
    bytes.extend(super::FORMAT_VERSION.to_le_bytes());
    // Tagged enum contents deserialize through Serde's self-describing model.
    // Preserve field names so struct variants remain compatible with Temp nodes.
    value
        .serialize(&mut rmp_serde::Serializer::new(&mut bytes).with_struct_map())
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

pub fn from_binary<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    if bytes.len() < 12 || &bytes[..8] != MAGIC {
        return Err("Invalid binary artifact header".into());
    }
    if bytes[8..12] != super::FORMAT_VERSION.to_le_bytes() {
        let found = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        return Err(format!(
            "Unsupported artifact build number {found} (expected {}). Run `mlc setup` for standard packages, regenerate external .sym files, and rebuild the project with `mlc build`.",
            super::FORMAT_VERSION
        ));
    }
    let mut decoder = rmp_serde::Deserializer::new(std::io::Cursor::new(&bytes[12..]));
    let value = T::deserialize(&mut decoder).map_err(|error| error.to_string())?;
    if decoder.position() != (bytes.len() - 12) as u64 {
        return Err("Trailing bytes in binary artifact".into());
    }
    Ok(value)
}
