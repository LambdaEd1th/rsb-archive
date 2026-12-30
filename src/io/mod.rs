pub mod reader;
mod tables;
pub mod writer;

pub(crate) fn fixed_name(dest: &mut [u8], name: &str) -> crate::Result<()> {
    if name.len() >= dest.len() || name.contains('\0') {
        return Err(crate::RsbError::Other(format!(
            "name cannot be stored in a {}-byte fixed field",
            dest.len()
        )));
    }
    dest.fill(0);
    dest[..name.len()].copy_from_slice(name.as_bytes());
    Ok(())
}
