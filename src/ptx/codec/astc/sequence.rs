//! Bounded integer sequences. The bitstream contains low bits interleaved
//! with a group of five trits or three quints, sometimes ending mid-group.

use super::decoder_core::{
    ENCODING_MAP, IntegerEncoding, IntegerEncodingType, quint_index, trit_index,
};
use std::sync::LazyLock;

pub(super) const LEVELS: [usize; 21] = [
    2, 3, 4, 5, 6, 8, 10, 12, 16, 20, 24, 32, 40, 48, 64, 80, 96, 128, 160, 192, 256,
];

static COLORS: LazyLock<Vec<Quant>> =
    LazyLock::new(|| LEVELS[4..].iter().map(|&n| Quant::new(n, false)).collect());
static WEIGHTS: LazyLock<Vec<Quant>> =
    LazyLock::new(|| LEVELS[..12].iter().map(|&n| Quant::new(n, true)).collect());

// Choose the smallest bit pattern for each tuple so that the missing
// high bits in an incomplete group are zero.
pub(super) static TRITS: LazyLock<[u8; 243]> = LazyLock::new(|| {
    let mut table = [0; 243];
    for bits in (0..=255).rev() {
        table[trit_index(bits)] = bits;
    }
    table
});
pub(super) static QUINTS: LazyLock<[u8; 125]> = LazyLock::new(|| {
    let mut table = [0; 125];
    for bits in (0..=127).rev() {
        table[quint_index(bits)] = bits;
    }
    table
});

/// Nearest representable color or weight and its inverse bitstream code.
pub(super) struct Quant {
    encoding: IntegerEncoding,
    pub levels: usize,
    nearest: [u8; 256],
    codes: [u8; 256],
}

impl Quant {
    fn new(levels: usize, weights: bool) -> Self {
        let encoding = ENCODING_MAP[levels - 1];
        let mut codes = [0u8; 256];
        let mut values = [0u8; 256];
        for (code, value) in values[..levels].iter_mut().enumerate() {
            *value = encoding.unquantize(code as u32, weights);
            codes[*value as usize] = code as u8;
        }
        values[..levels].sort_unstable();
        let mut i = 0;
        let nearest = std::array::from_fn(|v| {
            while i + 1 < levels && v * 2 > values[i] as usize + values[i + 1] as usize {
                i += 1;
            }
            values[i]
        });
        Self {
            encoding,
            levels,
            nearest,
            codes,
        }
    }

    pub fn colors(count: usize, available: u32) -> Option<&'static Self> {
        // Endpoint counts are even and the smallest single-plane header
        // leaves 111 bits before weights. Cache this small, fixed lookup.
        static TABLE: LazyLock<[[Option<&'static Quant>; 112]; 9]> = LazyLock::new(|| {
            std::array::from_fn(|i| {
                std::array::from_fn(|bits| {
                    let end = COLORS.partition_point(|q| q.bits((i + 1) * 2) <= bits as u32);
                    COLORS[..end].last()
                })
            })
        });
        TABLE[count / 2 - 1][available as usize]
    }

    pub fn weights(levels: u32) -> &'static Self {
        &WEIGHTS[LEVELS
            .binary_search(&(levels as usize))
            .expect("valid ASTC weight range")]
    }

    pub fn bits(&self, count: usize) -> u32 {
        self.encoding.get_bit_length(count as u32)
    }

    #[inline]
    pub fn nearest(&self, value: u8) -> u8 {
        self.nearest[value as usize]
    }

    #[cfg(feature = "gpu-core")]
    pub(super) fn append_gpu_codes(&self, words: &mut Vec<u32>, weight: bool) -> u32 {
        let radix = match self.encoding.encoding {
            IntegerEncodingType::JustBits => 0,
            IntegerEncodingType::Trit => 3,
            IntegerEncodingType::Quint => 5,
        };
        let start = words.len() as u32;
        words.push(self.encoding.num_bits | (radix << 8));
        for value in 0..=if weight { 64 } else { 255 } {
            let decoded = self.nearest(value);
            let code = self.codes[decoded as usize];
            words.push(u32::from(decoded) | (u32::from(code) << 8));
        }
        start
    }

    pub fn pack(&self, values: &[u8]) -> u128 {
        let n = self.encoding.num_bits;
        let (radix, widths, table): (usize, &[u32], &[u8]) = match self.encoding.encoding {
            IntegerEncodingType::JustBits => {
                let mut word = 0;
                for &v in values.iter().rev() {
                    word = (word << n) | u128::from(self.codes[v as usize]);
                }
                return word;
            }
            IntegerEncodingType::Trit => (3, &[2, 2, 1, 2, 1], &*TRITS),
            IntegerEncodingType::Quint => (5, &[3, 2, 2], &*QUINTS),
        };
        let mut word = 0;
        let mut shift = 0;
        for group in values.chunks(widths.len()) {
            let index = group.iter().rev().fold(0, |acc, &v| {
                acc * radix + (self.codes[v as usize] >> n) as usize
            });
            let mut digits = table[index];
            for (&v, &width) in group.iter().zip(widths) {
                let low = self.codes[v as usize] & ((1 << n) - 1);
                word |= u128::from(low) << shift;
                shift += n;
                word |= u128::from(digits & ((1 << width) - 1)) << shift;
                shift += width;
                digits >>= width;
            }
            debug_assert_eq!(digits, 0);
        }
        debug_assert_eq!(shift, self.bits(values.len()));
        word
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digit_tables_round_trip_every_tuple_and_truncated_tail() {
        for (i, &bits) in TRITS.iter().enumerate() {
            assert_eq!(trit_index(bits), i);
            for len in 1..=5 {
                if i < 3usize.pow(len) {
                    assert!((bits as u32) < (1 << (len * 8).div_ceil(5)));
                }
            }
        }
        for (i, &bits) in QUINTS.iter().enumerate() {
            assert_eq!(quint_index(bits), i);
            for len in 1..=3 {
                if i < 5usize.pow(len) {
                    assert!((bits as u32) < (1 << (len * 7).div_ceil(3)));
                }
            }
        }
    }

    #[test]
    fn quantizers_cover_their_range_without_drift() {
        for (table, max) in [(&*WEIGHTS, 64), (&*COLORS, 255)] {
            for q in table {
                assert_eq!((q.nearest(0), q.nearest(max)), (0, max));
                for i in 0..q.levels {
                    let v = q.encoding.unquantize(i as u32, max == 64);
                    assert_eq!(q.nearest(v), v);
                    assert_eq!(q.codes[v as usize] as usize, i);
                }
            }
        }
    }
}
