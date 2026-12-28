//! The binary encoding of every record and sidecar: bincode, fixed-width little-endian.

use bincode::config::{Configuration, Fixint, LittleEndian, NoLimit};
use serde::de::DeserializeOwned;
use serde::Serialize;

use piramid_core::error::{Result, StorageError};

// one place for this on purpose. if one side writes with a different setting than the other side
// reads, you dont get an error, you get garbage.
/// The bincode configuration every stored byte is written and read with.
const CONFIG: Configuration<LittleEndian, Fixint, NoLimit> = bincode::config::legacy();

/// Encode a value into its stored bytes.
pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    Ok(bincode::serde::encode_to_vec(value, CONFIG)?)
}

// used to peek: read only the version number first, and then decide if we can read the rest.
/// Decode a value from the start of bytes, ignoring any bytes after it.
pub fn decode_prefix<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let (value, _) = bincode::serde::decode_from_slice(bytes, CONFIG)?;
    Ok(value)
}

/// Decode a value from its stored bytes. Bytes left after the value are an error.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let (value, read) = bincode::serde::decode_from_slice(bytes, CONFIG)?;
    if read != bytes.len() {
        return Err(StorageError::CorruptedData(format!(
            "{} trailing bytes after decoded value",
            bytes.len() - read
        ))
        .into());
    }
    Ok(value)
}
