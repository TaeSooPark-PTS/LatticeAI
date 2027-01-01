struct Look {
    matrix: mat4x4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    back: vec4<f32>,
    size: vec4<f32>,
}

@group(0) @binding(0) var<uniform> look: Look;

struct Ball {
    @builtin(position) at: vec4<f32>,
    @location(0) spot: vec2<f32>,
    @location(1) colour: vec3<f32>,
}

fn light(normal: vec3<f32>) -> f32 {
    let lamp = normalize(vec3<f32>(-0.4, 0.7, 0.6));
    return 0.28 + 0.72 * max(dot(normal, lamp), 0.0);
}

fn linear(colour: vec3<f32>) -> vec3<f32> {
    let low = colour / 12.92;
    let high = pow((colour + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, colour <= vec3<f32>(0.04045));
}

fn shown(colour: vec3<f32>) -> vec4<f32> {
    if look.size.w > 0.5 {
        return vec4<f32>(colour, 1.0);
    }
    let low = colour * 12.92;
    let high = 1.055 * pow(colour, vec3<f32>(1.0 / 2.4)) - 0.055;
    return vec4<f32>(select(high, low, colour <= vec3<f32>(0.0031308)), 1.0);
}

@vertex
fn ball(
    @builtin(vertex_index) index: u32,
    @location(0) node: vec4<f32>,
    @location(1) colour: vec4<f32>,
) -> Ball {
    let spot = vec2<f32>(
        select(-1.0, 1.0, index == 1u || index == 2u || index == 4u),
        select(-1.0, 1.0, index == 2u || index == 4u || index == 5u),
    );
    let middle = look.matrix * vec4<f32>(node.xyz, 1.0);
    let least = look.size.z * middle.w;
    let radius = max(node.w, least);
    let corner = node.xyz + (look.right.xyz * spot.x + look.up.xyz * spot.y) * radius;
    var out: Ball;
    out.at = look.matrix * vec4<f32>(corner, 1.0);
    out.spot = spot;
    out.colour = linear(colour.rgb);
    return out;
}

@fragment
fn ball_colour(in: Ball) -> @location(0) vec4<f32> {
    let reach = dot(in.spot, in.spot);
    if reach > 1.0 {
        discard;
    }
    let normal = vec3<f32>(in.spot, sqrt(1.0 - reach));
    return shown(in.colour * light(normal));
}

struct Solid {
    @builtin(position) at: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) colour: vec3<f32>,
}

@vertex
fn solid(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) colour: vec3<f32>,
) -> Solid {
    var out: Solid;
    out.at = look.matrix * vec4<f32>(position, 1.0);
    out.normal = vec3<f32>(
        dot(look.right.xyz, normal),
        dot(look.up.xyz, normal),
        dot(look.back.xyz, normal),
    );
    out.colour = colour;
    return out;
}

@fragment
fn solid_colour(in: Solid) -> @location(0) vec4<f32> {
    return shown(in.colour * light(normalize(in.normal)));
}
