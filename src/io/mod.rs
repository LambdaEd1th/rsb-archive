pub mod reader;
mod tables;
pub mod writer;

pub(crate) fn fixed_name(dest: &mut [u8], name: &str) -> crate::Result<()> {
    crate::validate_dictionary_name(name)?;
    if name.chars().count() >= dest.len() {
        return Err(crate::RsbError::Other(format!(
            "name cannot be stored in a {}-byte fixed field",
            dest.len()
        )));
    }
    dest.fill(0);
    for (out, ch) in dest.iter_mut().zip(name.chars()) {
        *out = ch as u8;
    }
    Ok(())
}

/// Fixed names use the same reversible byte mapping as dictionary keys.
pub(crate) fn record_name(row: &[u8]) -> String {
    row.iter()
        .take(128)
        .take_while(|&&b| b != 0)
        .map(|&b| char::from(b))
        .collect()
}
