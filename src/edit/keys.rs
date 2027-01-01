//! Disk spellings are independent of display names and case-insensitive lookups.
use crate::{
    ResourceIndexEntry, Result, RsbError, UnpackedFile, normalize_path, path_key,
    validate_dictionary_name,
};
use std::collections::{HashMap, HashSet};

pub(super) struct KeyStyle {
    uppercase: bool,
    backslash: bool,
}

impl KeyStyle {
    pub(super) fn detect(items: &[ResourceIndexEntry]) -> Self {
        let uppercase = items
            .iter()
            .all(|e| !e.path.bytes().any(|b| b.is_ascii_lowercase()));
        let backslash = (uppercase || items.iter().any(|e| e.path.contains('\\')))
            && !items.iter().any(|e| e.path.contains('/'));
        Self {
            uppercase,
            backslash,
        }
    }
    pub(super) fn encode(&self, name: &str) -> String {
        let mut path = if self.backslash {
            name.replace('/', "\\")
        } else {
            name.to_owned()
        };
        if self.uppercase {
            path.make_ascii_uppercase();
        }
        path
    }
}

/// Disk keys for one bundle. Reuse existing spellings and follow the outer
/// directory's case and separator convention for new resources.
pub struct RsbResourceKeys<'a> {
    style: KeyStyle,
    original: HashMap<String, &'a str>,
}

impl<'a> RsbResourceKeys<'a> {
    pub fn new(index: &'a [ResourceIndexEntry]) -> Self {
        Self {
            style: KeyStyle::detect(index),
            original: index
                .iter()
                .map(|entry| (path_key(&entry.path), entry.path.as_str()))
                .collect(),
        }
    }

    fn disk_path(&self, path: &str, lookup: &str) -> String {
        match self.original.get(lookup) {
            Some(&original) => original.to_owned(),
            None => self.style.encode(&normalize_path(path)),
        }
    }

    /// Summarize a file packed with this key set, keeping its exact dictionary
    /// spelling separate from the caller's display path.
    pub fn packed_file(&self, file: &UnpackedFile) -> super::PackedFile {
        super::PackedFile {
            disk_path: self.disk_path(&file.path, &path_key(&file.path)),
            texture: file
                .texture
                .as_ref()
                .map(|entry| super::PackedTexture::new(entry.clone(), &file.data)),
        }
    }

    /// Pack a packet for this archive without changing caller-owned display paths.
    pub fn pack(
        &self,
        writer: &mut (impl std::io::Write + std::io::Seek),
        files: &[UnpackedFile],
        version: u32,
        flags: u32,
        profile: crate::RsgProfile,
    ) -> Result<()> {
        crate::rsg::pack::pack_indexed(writer, files, version, flags, profile, Some(self))
    }

    /// Return one inner dictionary key per file, in the input order.
    /// Check collisions before sorting or building the prefix dictionary.
    pub fn encode(&self, files: &[UnpackedFile]) -> Result<Vec<String>> {
        let mut used = HashSet::with_capacity(files.len());
        files
            .iter()
            .map(|file| {
                let lookup = path_key(&file.path);
                let name = self.disk_path(&file.path, &lookup);
                validate_dictionary_name(&name)?;
                if name.chars().count() > 1023 && !self.original.contains_key(&lookup) {
                    return Err(RsbError::Other(format!(
                        "resource path exceeds 1023 bytes: {name}"
                    )));
                }
                if lookup.is_empty() || !used.insert(lookup) {
                    return Err(RsbError::Other(format!(
                        "empty or duplicate RSG path {}",
                        file.path
                    )));
                }
                Ok(name)
            })
            .collect()
    }
}
