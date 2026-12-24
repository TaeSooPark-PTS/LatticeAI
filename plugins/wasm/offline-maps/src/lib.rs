use prost::Message;
use std::io::Read;
#[derive(Message, PartialEq)]
pub struct Tile {
    #[prost(message, repeated, tag = "3")]
    pub layers: Vec<Layer>,
}
#[derive(Message, PartialEq)]
pub struct Layer {
    #[prost(string, repeated, tag = "3")]
    pub keys: Vec<String>,
    #[prost(message, repeated, tag = "4")]
    pub values: Vec<Attr>,
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(message, repeated, tag = "2")]
    pub features: Vec<Feature>,
    #[prost(uint32, tag = "5", default = "4096")]
    pub extent: u32,
}
#[derive(Message, PartialEq)]
pub struct Attr {
    #[prost(string, tag = "1")]
    pub text: String,
    #[prost(float, optional, tag = "2")]
    pub float: Option<f32>,
    #[prost(double, optional, tag = "3")]
    pub double: Option<f64>,
    #[prost(int64, optional, tag = "4")]
    pub integer: Option<i64>,
    #[prost(uint64, optional, tag = "5")]
    pub unsigned: Option<u64>,
    #[prost(sint64, optional, tag = "6")]
    pub signed: Option<i64>,
    #[prost(bool, optional, tag = "7")]
    pub boolean: Option<bool>,
}
#[derive(Message, PartialEq)]
pub struct Feature {
    #[prost(uint32, repeated, tag = "2")]
    pub tags: Vec<u32>,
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
#[derive(Clone)]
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
            tags: vec![],
            kind: 2,
            geometry: vec![9, 4, 6, 10, 1, 2],
        };
        assert_eq!(paths(&f).unwrap()[0], [[2, 3], [1, 4]]);
        let t = Tile {
            layers: vec![Layer {
                name: "roads".into(),
                features: vec![f],
                extent: 4096,
                keys: vec![],
                values: vec![],
            }],
        };
        assert_eq!(decode_tile(&t.encode_to_vec()).unwrap(), t);
    }
}

mod sqlite;
pub fn tile(data: &[u8], z: u8, x: u32, y: u32) -> Option<Tile> {
    let coord = pmtiles::TileCoord::new(z, x, y).ok()?;
    if data.starts_with(b"PMTiles") {
        let reader =
            pmtiles::PmTilesReader::try_from_source(bytes::Bytes::copy_from_slice(data)).ok()?;
        decode_tile(&reader.get_tile(coord).ok()??)
    } else {
        decode_tile(&sqlite::read(
            data,
            [z.into(), x.into(), (1u64 << z) - 1 - u64::from(y)],
        )?)
    }
}
pub fn reverse(tile: &Tile, z: u8, x: u32, y: u32, lat: f64, lon: f64) -> Option<Pin> {
    let mut pins = vec![];
    let scale = 2f64.powi(z.into());
    for l in &tile.layers {
        if l.extent == 0 {
            continue;
        }
        for f in &l.features {
            if f.kind != 1 {
                continue;
            }
            let Some(address) = f.tags.as_chunks::<2>().0.iter().find_map(|p| {
                let key = l.keys.get(p[0] as usize)?;
                if !matches!(key.as_str(), "addr:full" | "name" | "address") {
                    return None;
                }
                Some(&l.values.get(p[1] as usize)?.text).filter(|s| !s.is_empty())
            }) else {
                continue;
            };
            for path in paths(f)? {
                let [a, b] = *path.first()?;
                let u = (x as f64 + a as f64 / l.extent as f64) / scale;
                let v = (y as f64 + b as f64 / l.extent as f64) / scale;
                pins.push(Pin {
                    lat: (std::f64::consts::PI * (1. - 2. * v))
                        .sinh()
                        .atan()
                        .to_degrees(),
                    lon: 360. * u - 180.,
                    address: address.clone(),
                    graph_note: String::new(),
                    photo: None,
                });
            }
        }
    }
    nearest(&pins, lat, lon).cloned()
}
#[test]
fn containers() {
    for data in [
        include_bytes!("center.mbtiles").as_slice(),
        include_bytes!("center.pmtiles").as_slice(),
    ] {
        let t = tile(data, 0, 0, 0).unwrap();
        let pin = reverse(&t, 0, 0, 0, 0.01, 0.).unwrap();
        assert_eq!((pin.address.as_str(), pin.lat, pin.lon), ("Center", 0., 0.));
        assert!(tile(data, 1, 1, 1).is_none());
    }
}
