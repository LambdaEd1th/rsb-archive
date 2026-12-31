use crate::ptx::color::Rgba8;

pub const ETC1_MODIFIERS: [[i32; 2]; 8] = [
    [2, 8],
    [5, 17],
    [9, 29],
    [13, 42],
    [18, 60],
    [24, 80],
    [33, 106],
    [47, 183],
];

/// Decode one standard ETC1 block, in selector order (x * 4 + y).
pub fn decode_etc1_block(temp: u64, result: &mut [Rgba8]) {
    let diffbit = ((temp >> 33) & 1) == 1;
    let flipbit = ((temp >> 32) & 1) == 1;
    let r1;
    let r2;
    let g1;
    let g2;
    let b1;
    let b2;

    if diffbit {
        let mut r = ((temp >> 59) & 0x1F) as i32;
        let mut g = ((temp >> 51) & 0x1F) as i32;
        let mut b = ((temp >> 43) & 0x1F) as i32;

        r1 = (r << 3) | ((r & 0x1C) >> 2);
        g1 = (g << 3) | ((g & 0x1C) >> 2);
        b1 = (b << 3) | ((b & 0x1C) >> 2);

        // The three-bit color deltas are signed.
        let dr = (((temp >> 56) & 0x7) as i32) << 29 >> 29;
        let dg = (((temp >> 48) & 0x7) as i32) << 29 >> 29;
        let db = (((temp >> 40) & 0x7) as i32) << 29 >> 29;

        r += dr;
        g += dg;
        b += db;

        r2 = (r << 3) | ((r & 0x1C) >> 2);
        g2 = (g << 3) | ((g & 0x1C) >> 2);
        b2 = (b << 3) | ((b & 0x1C) >> 2);
    } else {
        r1 = (((temp >> 60) & 0xF) * 0x11) as i32;
        g1 = (((temp >> 52) & 0xF) * 0x11) as i32;
        b1 = (((temp >> 44) & 0xF) * 0x11) as i32;
        r2 = (((temp >> 56) & 0xF) * 0x11) as i32;
        g2 = (((temp >> 48) & 0xF) * 0x11) as i32;
        b2 = (((temp >> 40) & 0xF) * 0x11) as i32;
    }

    let table1 = ((temp >> 37) & 0x7) as usize;
    let table2 = ((temp >> 34) & 0x7) as usize;

    for i in 0..4 {
        for j in 0..4 {
            // Note: ETC1 pixel selectors are usually Column-Major (x*4 + y).
            // i is x, j is y.
            let val = ((temp >> ((i << 2) | j)) & 0x1) as usize;
            let neg = ((temp >> (((i << 2) | j) + 16)) & 0x1) == 1;

            let add;
            // flipbit = 1: Top/Bottom (Split Y). Subblock 1 if y < 2.
            // flipbit = 0: Left/Right (Split X). Subblock 1 if x < 2.
            if (flipbit && j < 2) || (!flipbit && i < 2) {
                add = ETC1_MODIFIERS[table1][val] * if neg { -1 } else { 1 };
                result[(i << 2) | j] = Rgba8::new(
                    color_clamp(r1 + add),
                    color_clamp(g1 + add),
                    color_clamp(b1 + add),
                    255,
                );
            } else {
                add = ETC1_MODIFIERS[table2][val] * if neg { -1 } else { 1 };
                result[(i << 2) | j] = Rgba8::new(
                    color_clamp(r2 + add),
                    color_clamp(g2 + add),
                    color_clamp(b2 + add),
                    255,
                );
            }
        }
    }
}

pub fn color_clamp(color: i32) -> u8 {
    color.clamp(0, 255) as u8
}
