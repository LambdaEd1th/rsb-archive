const MODIFIERS: array<vec2<i32>, 8> = array(
    vec2<i32>(2, 8),
    vec2<i32>(5, 17),
    vec2<i32>(9, 29),
    vec2<i32>(13, 42),
    vec2<i32>(18, 60),
    vec2<i32>(24, 80),
    vec2<i32>(33, 106),
    vec2<i32>(47, 183),
);

fn byte_swap(value: u32) -> u32 {
    return ((value & 0x000000ffu) << 24u)
        | ((value & 0x0000ff00u) << 8u)
        | ((value & 0x00ff0000u) >> 8u)
        | ((value & 0xff000000u) >> 24u);
}
