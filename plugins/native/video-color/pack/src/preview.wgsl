struct Tile {
    count: u32,
    size: u32,
    unused: vec2<u32>,
}

@group(0) @binding(0) var<uniform> tile: Tile;
@group(0) @binding(1) var<storage, read> lut: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> source: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> result: array<u32>;

fn look_up(color: vec3<f32>) -> vec3<f32> {
    let scaled = clamp(color, vec3(0.0), vec3(1.0)) * f32(tile.size - 1u);
    let index = min(vec3<u32>(scaled), vec3(tile.size - 2u));
    let part = scaled - vec3<f32>(index);
    let stride = vec3(1u, tile.size, tile.size * tile.size);
    let base = dot(index, stride);
    var first = vec3(1u, 0u, 0u);
    var last = vec3(0u, 0u, 1u);
    if part.r >= part.g {
        if part.g < part.b {
            if part.r >= part.b {
                last = vec3(0u, 1u, 0u);
            } else {
                first = vec3(0u, 0u, 1u);
                last = vec3(0u, 1u, 0u);
            }
        }
    } else {
        first = vec3(0u, 1u, 0u);
        if part.b >= part.g {
            first = vec3(0u, 0u, 1u);
            last = vec3(1u, 0u, 0u);
        } else if part.b < part.r {
            last = vec3(0u, 0u, 1u);
        } else {
            last = vec3(1u, 0u, 0u);
        }
    }
    let high = max(part.r, max(part.g, part.b));
    let low = min(part.r, min(part.g, part.b));
    let middle = part.r + part.g + part.b - high - low;
    let all = vec3(1u, 1u, 1u);
    return lut[base].rgb * (1.0 - high)
        + lut[base + dot(first, stride)].rgb * (high - middle)
        + lut[base + dot(all - last, stride)].rgb * (middle - low)
        + lut[base + dot(all, stride)].rgb * low;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= tile.count {
        return;
    }
    let color = clamp(look_up(source[id.x].rgb), vec3(0.0), vec3(1.0));
    let value = vec3<u32>(floor(color * 255.0 + 0.5));
    result[id.x] = value.r | (value.g << 8u) | (value.b << 16u) | 0xff000000u;
}
