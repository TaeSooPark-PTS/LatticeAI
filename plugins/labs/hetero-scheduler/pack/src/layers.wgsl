struct Params {
    count: u32,
    wide_in: u32,
    wide_out: u32,
    start: u32,
    heads: u32,
    groups: u32,
    head: u32,
    biased: u32,
    theta: f32,
    eps: f32,
    room: u32,
    spare: u32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> a: array<f32>;
@group(0) @binding(1) var<storage, read> a4: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> b: array<f32>;
@group(0) @binding(2) var<storage, read> b4: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> c: array<f32>;
@group(0) @binding(4) var<storage, read_write> out: array<f32>;

const GROUP: u32 = 64;
var<workgroup> parts: array<f32, 64>;
var<workgroup> whole: f32;

@compute @workgroup_size(64)
fn norm(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) at: u32) {
    let row = group.x * p.wide_in;
    var sum = 0.0;
    for (var i = at; i < p.wide_in; i += GROUP) {
        sum += a[row + i] * a[row + i];
    }
    parts[at] = sum;
    workgroupBarrier();
    if at == 0u {
        var all = 0.0;
        for (var i = 0u; i < GROUP; i++) {
            all += parts[i];
        }
        whole = 1.0 / sqrt(all / f32(p.wide_in) + p.eps);
    }
    workgroupBarrier();
    for (var i = at; i < p.wide_in; i += GROUP) {
        out[row + i] = a[row + i] * whole * b[i];
    }
}

@compute @workgroup_size(64)
fn multiply(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.wide_out || id.y >= p.count {
        return;
    }
    let long = p.wide_in / 4u;
    let row = id.y * long;
    let weights = id.x * long;
    var sum = 0.0;
    for (var i = 0u; i < long; i++) {
        sum += dot(a4[row + i], b4[weights + i]);
    }
    if p.biased == 1u {
        sum += c[id.x];
    }
    out[(p.start + id.y) * p.wide_out + id.x] = sum;
}

@compute @workgroup_size(64)
fn turn(@builtin(global_invocation_id) id: vec3<u32>) {
    let half = p.head / 2u;
    let pairs = p.wide_out / 2u;
    if id.x >= pairs || id.y >= p.count {
        return;
    }
    let pair = id.x % half;
    let first = (p.room + id.y) * p.wide_out + id.x / half * p.head + pair;
    let angle = f32(p.start + id.y) * pow(p.theta, -2.0 * f32(pair) / f32(p.head));
    let one = out[first];
    let other = out[first + half];
    out[first] = one * cos(angle) - other * sin(angle);
    out[first + half] = other * cos(angle) + one * sin(angle);
}

@compute @workgroup_size(64)
fn score(@builtin(global_invocation_id) id: vec3<u32>) {
    let seen = p.start + p.count;
    if id.x >= seen || id.y >= p.count * p.heads {
        return;
    }
    let row = id.y / p.heads;
    let head = id.y % p.heads;
    let place = id.y * p.room + id.x;
    if id.x > p.start + row {
        out[place] = -1e30;
        return;
    }
    let query = row * p.heads * p.head + head * p.head;
    let key = id.x * p.groups * p.head + head * p.groups / p.heads * p.head;
    var sum = 0.0;
    for (var i = 0u; i < p.head; i++) {
        sum += a[query + i] * b[key + i];
    }
    out[place] = sum / sqrt(f32(p.head));
}

@compute @workgroup_size(64)
fn soften(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) at: u32) {
    let seen = p.start + p.count;
    let row = group.x * p.room;
    var most = -1e30;
    for (var i = at; i < seen; i += GROUP) {
        most = max(most, out[row + i]);
    }
    parts[at] = most;
    workgroupBarrier();
    if at == 0u {
        var all = parts[0];
        for (var i = 1u; i < GROUP; i++) {
            all = max(all, parts[i]);
        }
        whole = all;
    }
    workgroupBarrier();
    var sum = 0.0;
    let highest = whole;
    for (var i = at; i < seen; i += GROUP) {
        let value = exp(max(out[row + i] - highest, -80.0)) * f32(out[row + i] > -1e29);
        out[row + i] = value;
        sum += value;
    }
    workgroupBarrier();
    parts[at] = sum;
    workgroupBarrier();
    if at == 0u {
        var all = 0.0;
        for (var i = 0u; i < GROUP; i++) {
            all += parts[i];
        }
        whole = all;
    }
    workgroupBarrier();
    for (var i = at; i < seen; i += GROUP) {
        out[row + i] /= whole;
    }
}

@compute @workgroup_size(64)
fn blend(@builtin(global_invocation_id) id: vec3<u32>) {
    let wide = p.heads * p.head;
    if id.x >= wide || id.y >= p.count {
        return;
    }
    let head = id.x / p.head;
    let part = id.x % p.head;
    let scores = (id.y * p.heads + head) * p.room;
    let group = head * p.groups / p.heads * p.head + part;
    var sum = 0.0;
    for (var i = 0u; i <= p.start + id.y; i++) {
        sum += a[scores + i] * b[i * p.groups * p.head + group];
    }
    out[id.y * wide + id.x] = sum;
}

@compute @workgroup_size(64)
fn gate(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.wide_in || id.y >= p.count {
        return;
    }
    let at = id.y * p.wide_in + id.x;
    out[at] = out[at] / (1.0 + exp(-out[at])) * a[at];
}

@compute @workgroup_size(64)
fn add(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.wide_in || id.y >= p.count {
        return;
    }
    let at = id.y * p.wide_in + id.x;
    out[at] += a[at];
}
