// One group refines one block. Lane zero scores the fast pass, other lanes
// try legal combinations of grid, precision, partitions and weight planes.
// See codec/astc/gpu/search.rs for the matching per-footprint data layout.
struct Params {
    width: u32, height: u32, bw: u32, bh: u32,
    cols: u32, rows: u32, refinements: u32, lanes: u32,
}

struct Choice {
    header: u32, gx: u32, gy: u32, plane: u32,
    wq: u32, cq: u32, taps: u32, labels: u32,
}

struct Tables {
    baseline: array<Choice, 3>,
    candidates: array<Choice, 128>,
    trits: array<u32, 243>,
    quints: array<u32, 125>,
    tail: array<u32>,
}

@group(0) @binding(0) var<storage, read> pixels: array<u32>;
@group(0) @binding(1) var<storage, read_write> blocks: array<vec4u>;
@group(0) @binding(2) var<uniform> p: Params;
@group(0) @binding(3) var<storage, read> tables: Tables;

var<workgroup> initial: vec4u;
var<workgroup> kind: u32;
var<workgroup> samples: vec2u;
var<workgroup> seed0: atomic<u32>;
var<workgroup> seed1: atomic<u32>;
var<workgroup> seed2: atomic<u32>;
var<workgroup> seed3: atomic<u32>;
var<workgroup> minimum: atomic<u32>;
var<workgroup> winner: atomic<u32>;

// Low and high endpoints for up to two partitions.
alias Pair = mat2x4f;
alias Lines = mat4x4f;

fn pair_at(lines: Lines, part: u32) -> Pair {
    if (part == 1u) { return Pair(lines[2], lines[3]); }
    return Pair(lines[0], lines[1]);
}

var<private> origin: vec2u;

// One plane has at most 64 nodes, two have at most 32 each. Matrices
// avoid Naga 31's invalid SPIR-V ArrayStride on private/function arrays.
var<private> f0: mat4x4f;
var<private> f1: mat4x4f;
var<private> f2: mat4x4f;
var<private> f3: mat4x4f;

fn read_node(i: u32) -> f32 {
    let c = (i >> 2u) & 3u;
    let r = i & 3u;
    switch i >> 4u {
        case 0u: { return f0[c][r]; }
        case 1u: { return f1[c][r]; }
        case 2u: { return f2[c][r]; }
        default: { return f3[c][r]; }
    }
}

fn write_node(i: u32, v: f32) {
    let c = (i >> 2u) & 3u;
    let r = i & 3u;
    switch i >> 4u {
        case 0u: { f0[c][r] = v; }
        case 1u: { f1[c][r] = v; }
        case 2u: { f2[c][r] = v; }
        default: { f3[c][r] = v; }
    }
}

fn node(m: Choice, i: u32) -> vec2f {
    var v = vec2f(read_node(i), 0);
    if (m.plane != 4u) { v.y = read_node(i + 32u); }
    return v;
}

fn store_node(m: Choice, i: u32, v: vec2f) {
    write_node(i, v.x);
    if (m.plane != 4u) { write_node(i + 32u, v.y); }
}

fn unpack(word: u32) -> vec4u {
    return (vec4u(word) >> vec4u(0, 8, 16, 24)) & vec4u(255);
}

fn position(i: u32) -> vec2u {
    return origin + vec2u(i % p.bw, i / p.bw);
}

fn source(i: u32) -> vec4u {
    let pos = min(position(i), vec2u(p.width, p.height) - 1u);
    return unpack(pixels[pos.y * p.width + pos.x]);
}

// The cheap pass stores unquantized RGBA byte pairs at bit 17.
fn anchor() -> Pair {
    let rg = unpack((initial.x >> 17u) | (initial.y << 15u));
    let ba = unpack((initial.y >> 17u) | (initial.z << 15u));
    return Pair(vec4f(vec4u(rg.xz, ba.xz)), vec4f(vec4u(rg.yw, ba.yw)));
}

fn classify() {
    let pair = anchor();
    let mid = (pair[0] + pair[1]) * 0.5;
    let axis = pair[1] - pair[0];
    let n = p.bw * p.bh;
    let count = min(n, 64u);
    var next = 0u;
    var bits = vec2u(0);
    var result = 0u;
    for (var i = 0u; i < n; i++) {
        let c = source(i);
        result |= 2u * u32(c.r != c.g || c.g != c.b) + u32(c.a != 255u);
        if (i == next * n / count) {
            let side = dot(vec4f(c) - mid, axis) > 0.0;
            bits[next >> 5u] |= u32(side) << (next & 31u);
            next++;
        }
    }
    samples = bits;
    kind = result;
}

// Score both orientations of every distinct two-way pattern. Each of
// four interleaved subsets contributes one seed for the full pixel fit.
fn rank_patterns(lane: u32) {
    let count = tables.tail[0];
    let stride = tables.tail[1];
    let n = min(p.bw * p.bh, 64u);
    var best = 0xffffffffu;
    for (var i = lane; i < count; i += 32u) {
        let start = 2u + i * stride;
        let mask = vec2u(tables.tail[start + 1u], tables.tail[start + 2u]);
        let diff = countOneBits(mask ^ samples);
        let error = diff.x + diff.y;
        best = min(best, (min(error, n - error) << 16u) | start);
    }
    switch lane & 3u {
        case 0u: { atomicMin(&seed0, best); }
        case 1u: { atomicMin(&seed1, best); }
        case 2u: { atomicMin(&seed2, best); }
        default: { atomicMin(&seed3, best); }
    }
}

fn candidate(m: Choice) -> Choice {
    if (m.labels == 0u) { return m; }
    let bins = vec4u(atomicLoad(&seed0), atomicLoad(&seed1), atomicLoad(&seed2), atomicLoad(&seed3));
    // Lower budgets try only two seeds. Keep the closest matches first.
    let a = min(bins.xy, bins.zw);
    let b = max(bins.xy, bins.zw);
    let mid = vec2u(max(a.x, a.y), min(b.x, b.y));
    let ranked = vec4u(min(a.x, a.y), min(mid.x, mid.y), max(mid.x, mid.y), max(b.x, b.y));
    let start = ranked[m.labels - 1u] & 65535u;
    return Choice(m.header | tables.tail[start], m.gx, m.gy, m.plane,
                  m.wq, m.cq, m.taps, start + 3u);
}

fn label(m: Choice, i: u32) -> u32 {
    if (m.labels == 0u) { return 0u; }
    return (tables.tail[m.labels + (i >> 5u)] >> (i & 31u)) & 1u;
}

fn format_id(m: Choice) -> u32 {
    return (m.header >> select(13u, 25u, m.labels != 0u)) & 15u;
}

fn scaled(m: Choice) -> bool {
    return (format_id(m) & 2u) != 0u;
}

fn line_at(m: Choice, lines: Lines, i: u32) -> Pair {
    let pair = pair_at(lines, label(m, i));
    if (scaled(m)) {
        let rgb = floor(pair[1].rgb * (pair[0].x / 256.0));
        return Pair(vec4f(rgb, pair[0].a), pair[1]);
    }
    return pair;
}

fn nearest(q: u32, x: f32) -> f32 {
    return f32(tables.tail[q + 1u + u32(x + 0.5)] & 255u);
}

fn quantize(q: u32, color: vec4f) -> vec4f {
    let c = clamp(color, vec4f(0), vec4f(255));
    let r = nearest(q, c.r);
    var result = vec4f(r, r, r, 255);
    if (kind >= 2u) {
        result.g = nearest(q, c.g);
        result.b = nearest(q, c.b);
    }
    if ((kind & 1u) != 0u) { result.a = nearest(q, c.a); }
    return result;
}

fn endpoints(m: Choice, a: vec4f, b: vec4f) -> Pair {
    let lo = quantize(m.cq, a);
    let hi = quantize(m.cq, b);
    // Direct RGB modes signal blue contraction by reversed endpoint sums.
    let swap = lo.r + lo.g + lo.b > hi.r + hi.g + hi.b;
    let first = select(lo, hi, swap);
    let last = select(hi, lo, swap);
    if (scaled(m)) {
        // RGB scale encodes the darker endpoint with a single multiplier.
        let v = select(a, b, swap).rgb;
        let scale = 256.0 * dot(v, last.rgb) / max(1.0, dot(last.rgb, last.rgb));
        return Pair(vec4f(nearest(m.cq, clamp(scale, 0.0, 255.0)), 0, 0, first.a), last);
    }
    return Pair(first, last);
}

fn separate(m: Choice) -> vec4<bool> {
    return vec4u(0, 1, 2, 3) == vec4u(m.plane & 255u);
}

// Start with a long chord through actual texels. The independent plane
// gets its own extrema, including when the other channels are constant.
fn fit(m: Choice, part: u32) -> Pair {
    let split = separate(m);
    var a = vec4f(0);
    var b = vec4f(0);
    var low = vec4f(255);
    var high = vec4f(0);
    var span = -1.0;
    for (var i = 0u; i < p.bw * p.bh; i++) {
        if (label(m, i) != part) { continue; }
        let c = vec4f(source(i));
        low = min(low, c);
        high = max(high, c);
        if (span < 0.0) { a = c; }
        let d = select(c - a, vec4f(0), split);
        if (dot(d, d) > span) {
            span = dot(d, d);
            b = c;
        }
    }
    for (var i = 0u; i < p.bw * p.bh; i++) {
        if (label(m, i) != part) { continue; }
        let c = vec4f(source(i));
        let d = select(c - b, vec4f(0), split);
        if (dot(d, d) > span) {
            span = dot(d, d);
            a = c;
        }
    }
    return endpoints(m, select(a, low, split), select(b, high, split));
}

fn project(m: Choice, pair: Pair, i: u32) -> vec2f {
    let split = separate(m);
    let axis = pair[1] - pair[0];
    let c = vec4f(source(i));
    let delta = c - pair[0];
    let weight = vec4f(vec3f(c.a + 64.0), 384.0);
    let a = select(axis, vec4f(0), split) * weight;
    let b = select(vec4f(0), axis, split) * weight;
    let t = vec2f(dot(delta, a), dot(delta, b)) / max(vec2f(1), vec2f(dot(axis, a), dot(axis, b)));
    return clamp(t, vec2f(0), vec2f(1)) * 64.0;
}

fn infill(m: Choice, i: u32) -> vec2f {
    if (m.taps == 0u) { return node(m, i); }
    let at = m.taps + i * 2u;
    let index = unpack(tables.tail[at]);
    let coeff = vec4f(unpack(tables.tail[at + 1u]));
    return (node(m, index.x) * coeff.x + node(m, index.y) * coeff.y
          + node(m, index.z) * coeff.z + node(m, index.w) * coeff.w) * (1.0 / 16.0);
}

fn weights(m: Choice, lines: Lines) {
    let n = p.bw * p.bh;
    let nodes = m.gx * m.gy;
    if (m.taps == 0u) {
        for (var i = 0u; i < n; i++) {
            store_node(m, i, project(m, line_at(m, lines, i), i));
        }
    } else {
        // Transpose the decoder's interpolation grid, then normalize each
        // node by the total contribution of all texels touching it.
        for (var j = 0u; j < nodes; j++) { store_node(m, j, vec2f(0)); }
        for (var i = 0u; i < n; i++) {
            let v = project(m, line_at(m, lines, i), i);
            let at = m.taps + i * 2u;
            let index = unpack(tables.tail[at]);
            let coeff = vec4f(unpack(tables.tail[at + 1u]));
            for (var k = 0u; k < 4u; k++) {
                let j = index[k];
                store_node(m, j, node(m, j) + v * coeff[k]);
            }
        }
        for (var j = 0u; j < nodes; j++) {
            store_node(m, j, node(m, j) * bitcast<f32>(tables.tail[m.taps + 2u * n + j]));
        }
    }
    for (var j = 0u; j < nodes; j++) {
        let v = node(m, j);
        store_node(m, j, vec2f(nearest(m.wq, v.x), nearest(m.wq, v.y)));
    }
}

fn decoded_weight(m: Choice, i: u32) -> vec4u {
    let w = vec2u(infill(m, i) + 0.5);
    return select(vec4u(w.x), vec4u(w.y), separate(m));
}

// Refit each channel to the quantized and infilled weights. A constant
// plane has no slope, so its best representable endpoint is the mean.
fn refit(m: Choice, part: u32) -> Pair {
    var n = vec4f(0);
    var x = vec4f(0);
    var y = vec4f(0);
    var xx = vec4f(0);
    var xy = vec4f(0);
    for (var i = 0u; i < p.bw * p.bh; i++) {
        if (label(m, i) != part) { continue; }
        let c = vec4f(source(i));
        let w = vec4f(decoded_weight(m, i));
        let weight = vec4f(vec3f(c.a + 64.0), 384.0);
        n += weight;
        x += w * weight;
        y += c * weight;
        xx += w * w * weight;
        xy += w * c * weight;
    }
    let det = n * xx - x * x;
    let slope = select(vec4f(0), (n * xy - x * y) / max(det, vec4f(1)), det > 0.000001 * n * xx);
    let lo = (y - slope * x) / n;
    return endpoints(m, lo, lo + slope * 64.0);
}

// Exact LDR interpolation and the Rust encoder's alpha-weighted error.
// 144 texels need up to 34 bits. Sum quotients and remainders separately
// so even the worst case fits, without losing a bit in the comparisons.
fn score(m: Choice, lines: Lines) -> vec2u {
    var total = vec2u(0);
    for (var i = 0u; i < p.bw * p.bh; i++) {
        if (any(position(i) >= vec2u(p.width, p.height))) { continue; }
        let c = source(i);
        let line = line_at(m, lines, i);
        let w = decoded_weight(m, i);
        let mix64 = vec4u(line[0]) * (vec4u(64) - w) + vec4u(line[1]) * w;
        let diff = vec4i(c) - vec4i((mix64 * 257u + 32u) >> vec4u(14));
        let error = (64u + c.a) * u32(dot(diff.rgb, diff.rgb)) + 384u * u32(diff.a * diff.a);
        total += vec2u(error >> 2u, error & 3u);
    }
    return vec2u(total.x + (total.y >> 2u), total.y & 3u);
}

fn baseline() -> vec2u {
    var selected = 0u;
    for (var i = 1u; i <= 2u; i++) {
        let mode = tables.baseline[i];
        if ((initial.x & 2047u) == (mode.header & 2047u)) { selected = i; }
    }
    let m = tables.baseline[selected];
    let n = tables.tail[m.wq] & 255u;
    let mask = (1u << n) - 1u;
    let stream = reverseBits(initial.wz);
    for (var j = 0u; j < m.gx * m.gy; j++) {
        let bit = j * n;
        let code = (stream[bit >> 5u] >> (bit & 31u)) & mask;
        write_node(j, f32((code * 64u + mask / 2u) / mask));
    }
    let pair = anchor();
    return score(m, Lines(pair[0], pair[1], pair[0], pair[1]));
}

fn put(word: vec4u, pos: u32, bits: u32) -> vec4u {
    var result = word;
    let i = pos >> 5u;
    let r = pos & 31u;
    result[i] |= bits << r;
    if (r != 0u && i < 3u) { result[i + 1u] |= bits >> (32u - r); }
    return result;
}

fn encoded(m: Choice, lines: Lines, colors: bool, i: u32) -> u32 {
    if (colors) {
        let stride = 2u * (format_id(m) / 4u + 1u);
        let pair = pair_at(lines, i / stride);
        if (scaled(m)) {
            let j = i % stride;
            let rgb_scale = vec4f(pair[1].rgb, pair[0].x);
            let v = select(rgb_scale[j & 3u], pair[j & 1u].a, j >= 4u);
            return tables.tail[m.cq + 1u + u32(v)] >> 8u;
        }
        let c = select(pair[0], pair[1], (i & 1u) != 0u);
        let channel = (i % stride) / 2u;
        let v = c[select(channel, 3u, kind == 1u && channel == 1u)];
        return tables.tail[m.cq + 1u + u32(v)] >> 8u;
    }
    let planes = 1u + u32(m.plane != 4u);
    let v = read_node(i / planes + (i % planes) * 32u);
    return tables.tail[m.wq + 1u + u32(v)] >> 8u;
}

// Bounded integer sequence encoding, including partial final groups.
// Interleave the high trits or quints with each value's plain low bits.
fn sequence(m: Choice, lines: Lines, colors: bool, start: u32, count: u32) -> vec4u {
    let q = tables.tail[select(m.wq, m.cq, colors)];
    let n = q & 255u;
    let mask = (1u << n) - 1u;
    let radix = q >> 8u;
    let step = select(select(1u, 3u, radix == 5u), 5u, radix == 3u);
    var word = vec4u(0);
    var pos = start;
    for (var i = 0u; i < count; i += step) {
        let len = min(step, count - i);
        var index = 0u;
        var low = 0u;
        for (var j = len; j > 0u; j--) {
            let code = encoded(m, lines, colors, i + j - 1u);
            index = index * radix + (code >> n);
            low = (low << n) | (code & mask);
        }
        var digits = 0u;
        if (radix == 3u) { digits = tables.trits[index]; }
        if (radix == 5u) { digits = tables.quints[index]; }
        for (var j = 0u; j < len; j++) {
            var width = 0u;
            if (radix == 3u) { width = select(2u, 1u, j == 2u || j == 4u); }
            if (radix == 5u) { width = select(2u, 3u, j == 0u); }
            let high = digits & ((1u << width) - 1u);
            word = put(word, pos, (low & mask) | (high << n));
            pos += n + width;
            low >>= n;
            digits >>= width;
        }
    }
    return word;
}

fn pack(m: Choice, lines: Lines) -> vec4u {
    let parts = 1u + u32(m.labels != 0u);
    var block = sequence(m, lines, true, select(17u, 29u, parts == 2u), 2u * (format_id(m) / 4u + 1u) * parts);
    block.x |= m.header;
    if (m.plane != 4u) { block = put(block, m.plane >> 8u, m.plane & 3u); }
    let count = m.gx * m.gy * (1u + u32(m.plane != 4u));
    return block | reverseBits(sequence(m, lines, false, 0u, count).wzyx);
}

@compute @workgroup_size(32)
fn main(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let index = group.y * p.cols + group.x;
    origin = group.xy * vec2u(p.bw, p.bh);
    if (lane == 0u) {
        initial = blocks[index];
        if ((initial.x & 511u) != 508u) { classify(); }
        atomicStore(&seed0, 0xffffffffu);
        atomicStore(&seed1, 0xffffffffu);
        atomicStore(&seed2, 0xffffffffu);
        atomicStore(&seed3, 0xffffffffu);
        atomicStore(&minimum, 0xffffffffu);
        atomicStore(&winner, 0xffffffffu);
    }
    workgroupBarrier();
    let solid = (initial.x & 511u) == 508u;
    if (!solid) { rank_patterns(lane); }
    workgroupBarrier();
    let enabled = lane < p.lanes && !solid;
    let m = candidate(tables.candidates[kind * 32u + select(0u, lane, enabled)]);
    var best = vec2u(0xffffffffu);
    var a: Pair;
    var b: Pair;
    var saved: Lines;
    if (enabled && lane == 0u) {
        best = baseline();
    } else if (enabled) {
        a = fit(m, 0u);
        if (m.labels != 0u) { b = fit(m, 1u); }
        for (var iteration = 0u; iteration <= p.refinements; iteration++) {
            let lines = Lines(a[0], a[1], b[0], b[1]);
            weights(m, lines);
            let error = score(m, lines);
            if (error.x < best.x || (error.x == best.x && error.y < best.y)) {
                best = error;
                saved = lines;
            }
            if (iteration == p.refinements || all(best == vec2u(0))) { break; }
            a = refit(m, 0u);
            if (m.labels != 0u) { b = refit(m, 1u); }
        }
    }
    atomicMin(&minimum, best.x);
    workgroupBarrier();
    // Prefer the original bytes on an exact tie, then the cheapest lane.
    let key = best.y * 32u + lane;
    if (enabled && best.x == atomicLoad(&minimum)) { atomicMin(&winner, key); }
    workgroupBarrier();
    if (enabled && lane != 0u && key == atomicLoad(&winner)) {
        weights(m, saved);
        blocks[index] = pack(m, saved);
    }
}
