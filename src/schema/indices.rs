//! Independent index spaces. The same integer can legitimately refer to three different records.
use super::dictionary::DictionaryValue;
use byteorder::{LE, ReadBytesExt, WriteBytesExt};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

macro_rules! index {
    ($name:ident) => {
        #[derive(
            Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub u32);

        impl $name {
            pub fn as_usize(self) -> usize {
                self.0 as usize
            }
        }
        impl TryFrom<usize> for $name {
            type Error = std::num::TryFromIntError;
            fn try_from(value: usize) -> Result<Self, Self::Error> {
                Ok(Self(u32::try_from(value)?))
            }
        }
    };
}
index!(PacketIndex);
index!(CompositeIndex);
index!(PoolIndex);

macro_rules! dictionary_value {
    ($name:ident) => {
        impl DictionaryValue for $name {
            fn read(reader: &mut impl Read) -> std::io::Result<Self> {
                Ok(Self(reader.read_u32::<LE>()?))
            }
            fn write(&self, writer: &mut impl Write) -> std::io::Result<()> {
                writer.write_u32::<LE>(self.0)
            }
        }
    };
}
dictionary_value!(PacketIndex);
dictionary_value!(CompositeIndex);

/// A value that can address a row in one of the two name dictionaries.
pub trait NameIndex: DictionaryValue {}
impl NameIndex for PacketIndex {}
impl NameIndex for CompositeIndex {}
