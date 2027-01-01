//! Display paths, single-byte dictionary names and case-insensitive lookup keys.
use super::records::NAME_BYTES;
use crate::{Result, RsbError};

/// Normalize separators for UI and lookup. Original dictionary bytes are retained on disk.
pub fn normalize_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for part in path
        .split(['\\', '/'])
        .filter(|s| !matches!(*s, "" | "." | ".."))
    {
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(part);
    }
    out
}

/// Canonical lookup key for resource and RSG dictionaries.
pub fn path_key(path: &str) -> String {
    let mut path = normalize_path(path);
    path.make_ascii_lowercase();
    path
}

/// Validate the reversible one-byte mapping used by PopCap's path dictionaries.
pub fn validate_dictionary_name(value: &str) -> Result<()> {
    if value.is_empty() || value.chars().any(|c| c == '\0' || u32::from(c) > 255) {
        return Err(RsbError::Other(format!(
            "name {value:?} cannot be stored losslessly in a single-byte RSB dictionary"
        )));
    }
    Ok(())
}

pub(crate) fn validate_storage_name(value: &str) -> Result<()> {
    validate_dictionary_name(value)?;
    if value.chars().count() >= NAME_BYTES {
        return Err(RsbError::Other(format!(
            "RSB name {value:?} exceeds {} bytes",
            NAME_BYTES - 1
        )));
    }
    Ok(())
}

/// Validate the fixed RSG name and its derived pool and optional simple group names.
pub fn validate_packet_name(name: &str, simple_group: bool) -> Result<()> {
    validate_storage_name(name)?;
    validate_storage_name(&format!("{name}_AutoPool"))?;
    if simple_group {
        validate_storage_name(&format!("{name}_CompositeShell"))?;
    }
    Ok(())
}
