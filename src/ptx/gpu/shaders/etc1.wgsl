fn etc_modifiers(table: u32) -> vec2<i32> {
    let small = select(vec4<i32>(2, 5, 9, 13), vec4<i32>(18, 24, 33, 47), table >= 4u);
    let large = select(vec4<i32>(8, 17, 29, 42), vec4<i32>(60, 80, 106, 183), table >= 4u);
    return vec2<i32>(small[table & 3u], large[table & 3u]);
}

fn byte_swap(value: u32) -> u32 {
    return ((value & 0x000000ffu) << 24u)
        | ((value & 0x0000ff00u) << 8u)
        | ((value & 0x00ff0000u) >> 8u)
        | ((value & 0xff000000u) >> 24u);
}
