use serde_json::{json, Value};

#[derive(Default)]
pub struct GlbSceneInput {
    pub nodes: Vec<GlbNode>,
    pub edges: Vec<[usize; 2]>,
}
pub struct GlbNode {
    pub id: String,
    pub kind: String,
    pub community_id: Option<String>,
    pub translation: [f32; 3],
    pub scale: f32,
}

fn midpoint(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| (a[i] + b[i]) * std::f32::consts::FRAC_1_SQRT_2)
}
fn sphere() -> Vec<[f32; 3]> {
    let mut points = Vec::new();
    for x in [-1., 1.] {
        for y in [-1., 1.] {
            for z in [-1., 1.] {
                let a = [x, 0., 0.];
                let mut b = [0., y, 0.];
                let mut c = [0., 0., z];
                if x * y * z < 0. {
                    std::mem::swap(&mut b, &mut c);
                }
                let (d, e, f) = (midpoint(a, b), midpoint(b, c), midpoint(c, a));
                points.extend([a, d, f, d, b, e, f, e, c, d, e, f]);
            }
        }
    }
    points
}

#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}
impl Buffer {
    fn positions(&mut self, vertices: &[[f32; 3]]) -> usize {
        let index = self.views.len();
        let offset = self.bytes.len();
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for point in vertices {
            for (i, x) in point.iter().enumerate() {
                min[i] = min[i].min(*x);
                max[i] = max[i].max(*x);
                self.bytes.extend(x.to_le_bytes());
            }
        }
        self.views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":self.bytes.len()-offset,"target":34962}));
        self.accessors.push(json!({"bufferView":index,"componentType":5126,"count":vertices.len(),"type":"VEC3","min":min,"max":max}));
        index
    }
}

pub fn encode_spatial_glb(scene: &GlbSceneInput) -> Result<Vec<u8>, String> {
    if scene.nodes.len() > 500 || scene.edges.len() > 1500 {
        return Err("scene exceeds spatial limits".into());
    }
    let mut buffer = Buffer::default();
    let sphere = buffer.positions(&sphere());
    let mut meshes = vec![
        json!({"primitives":[{"attributes":{"POSITION":sphere,"NORMAL":sphere},"material":0}]}),
    ];
    let mut nodes = Vec::new();
    for node in &scene.nodes {
        if !node.translation.iter().all(|x| x.is_finite())
            || !node.scale.is_finite()
            || node.scale <= 0.
        {
            return Err("invalid node transform".into());
        }
        nodes.push(json!({"mesh":0,"translation":node.translation,"scale":[node.scale,node.scale,node.scale],"extras":{"lattice_id":node.id,"type":node.kind,"community_id":node.community_id}}));
    }
    if !scene.edges.is_empty() {
        let mut lines = Vec::new();
        for &i in scene.edges.iter().flatten() {
            lines.push(scene.nodes.get(i).ok_or("invalid edge")?.translation);
        }
        let positions = buffer.positions(&lines);
        meshes.push(
            json!({"primitives":[{"attributes":{"POSITION":positions},"mode":1,"material":1}]}),
        );
        nodes.push(json!({"mesh":1}));
    }
    let material = |color: [f32; 4]| json!({"pbrMetallicRoughness":{"baseColorFactor":color,"metallicFactor":0.12,"roughnessFactor":0.57}});
    let root = if nodes.is_empty() {
        json!({})
    } else {
        json!({"nodes":(0..nodes.len()).collect::<Vec<_>>()})
    };
    let mut doc = json!({"asset":{"version":"2.0"},"scene":0,"scenes":[root],"meshes":meshes,"materials":[material([0.16,0.52,0.95,1.]),material([0.35,0.44,0.6,1.])],"buffers":[{"byteLength":buffer.bytes.len()}],"bufferViews":buffer.views,"accessors":buffer.accessors});
    if !nodes.is_empty() {
        doc["nodes"] = Value::Array(nodes);
    }
    let mut json = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    json.resize(json.len().next_multiple_of(4), b' ');
    let total = 28 + json.len() + buffer.bytes.len();
    let mut out = Vec::with_capacity(total);
    for n in [0x46546C67, 2, total as u32, json.len() as u32, 0x4E4F534A] {
        out.extend(n.to_le_bytes());
    }
    out.extend(json);
    out.extend((buffer.bytes.len() as u32).to_le_bytes());
    out.extend(*b"BIN\0");
    out.extend(buffer.bytes);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn deterministic_self_contained_scene() {
        let mut input = GlbSceneInput {
            nodes: (0..500)
                .map(|i| GlbNode {
                    id: i.to_string(),
                    kind: "Document".into(),
                    community_id: None,
                    translation: [i as f32, 1., 2.],
                    scale: 1.,
                })
                .collect(),
            edges: vec![[1, 2]; 1500],
        };
        let bytes = encode_spatial_glb(&input).unwrap();
        assert_eq!(
            Sha256::digest(&bytes),
            Sha256::digest(encode_spatial_glb(&input).unwrap())
        );
        let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!(&bytes[..4], b"glTF");
        assert_eq!(word(4), 2);
        assert_eq!(word(8), bytes.len());
        let end = 20 + word(12);
        assert_eq!(end % 4, 0);
        assert_eq!(word(16), 0x4E4F534A);
        let doc: Value = serde_json::from_slice(&bytes[20..end]).unwrap();
        assert_eq!(doc["asset"]["version"], "2.0");
        assert_eq!(doc["nodes"][499]["mesh"], 0);
        assert_eq!(doc["meshes"][1]["primitives"][0]["mode"], 1);
        assert_eq!(word(end) + end + 8, bytes.len());
        assert_eq!(word(end + 4), 0x004E4942);
        for key in ["images", "textures", "uri", "draco"] {
            assert!(!doc.to_string().contains(key));
        }
        input.edges.push([0, 1]);
        assert!(encode_spatial_glb(&input).is_err());
    }
}
