use prost::Message;
use std::io::Read;
#[derive(Message, PartialEq)]
pub struct Tile {
    #[prost(message, repeated, tag = "3")]
    pub layers: Vec<Layer>,
}
#[derive(Message, PartialEq)]
pub struct Layer {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(message, repeated, tag = "2")]
    pub features: Vec<Feature>,
    #[prost(uint32, tag = "5", default = "4096")]
    pub extent: u32,
}
#[derive(Message, PartialEq)]
pub struct Feature {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(uint32, tag = "3")]
    pub kind: u32,
    #[prost(uint32, repeated, tag = "4")]
    pub geometry: Vec<u32>,
}
pub fn decode_tile(bytes: &[u8]) -> Option<Tile> {
    let mut buf = vec![];
    let data = if bytes.starts_with(&[31, 139]) {
        flate2::read::GzDecoder::new(bytes)
            .take(16777217)
            .read_to_end(&mut buf)
            .ok()?;
        &buf[..]
    } else {
        bytes
    };
    if data.len() > 16777216 {
        return None;
    }
    Tile::decode(data).ok()
}
pub fn paths(feature: &Feature) -> Option<Vec<Vec<[i32; 2]>>> {
    let mut paths: Vec<Vec<[i32; 2]>> = vec![];
    let mut pos = [0i32; 2];
    let mut it = feature.geometry.iter().copied();
    while let Some(cmd) = it.next() {
        let count = cmd >> 3;
        if count == 0 || count > 1_000_000 {
            return None;
        }
        match cmd & 7 {
            1 | 2 => {
                for _ in 0..count {
                    for p in &mut pos {
                        let v = it.next()?;
                        *p = p.checked_add(((v >> 1) as i32) ^ -((v & 1) as i32))?
                    }
                    if cmd & 7 == 1 {
                        paths.push(vec![])
                    }
                    paths.last_mut()?.push(pos)
                }
            }
            7 if count == 1 => {
                let path = paths.last_mut()?;
                path.push(*path.first()?)
            }
            _ => return None,
        }
    }
    Some(paths)
}
pub struct Pin {
    pub lat: f64,
    pub lon: f64,
    pub address: String,
    pub graph_note: String,
    pub photo: Option<String>,
}
pub fn locate<'a>(pins: &'a [Pin], address: &str) -> Option<&'a Pin> {
    pins.iter()
        .find(|p| p.address.eq_ignore_ascii_case(address))
}
pub fn nearest(pins: &[Pin], lat: f64, lon: f64) -> Option<&Pin> {
    let score = |p: &Pin| {
        ((p.lat - lat).to_radians() / 2.).sin().powi(2)
            + lat.to_radians().cos()
                * p.lat.to_radians().cos()
                * ((p.lon - lon).to_radians() / 2.).sin().powi(2)
    };
    pins.iter().min_by(|a, b| score(a).total_cmp(&score(b)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let f = Feature {
            id: 1,
            kind: 2,
            geometry: vec![9, 4, 6, 10, 1, 2],
        };
        assert_eq!(paths(&f).unwrap()[0], [[2, 3], [1, 4]]);
        let t = Tile {
            layers: vec![Layer {
                name: "roads".into(),
                features: vec![f],
                extent: 4096,
            }],
        };
        assert_eq!(decode_tile(&t.encode_to_vec()).unwrap(), t);
    }
}
