use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct OfflineMaps;

export_pack!(OfflineMaps);

use offline_maps as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    pins: Vec<(String, f64, f64)>,
    lat: f64,
    lon: f64,
}
impl Pack for OfflineMaps {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let bad = || PackError::invalid("invalid map data");
        if request.action == "locate" {
            #[derive(Deserialize)]
            struct InputPins {
                address: String,
                pins: Vec<(String, f64, f64, String, Option<String>)>,
            }
            let data: InputPins = input(request)?;
            let pins = data
                .pins
                .into_iter()
                .map(|(address, lat, lon, graph_note, photo)| lib::Pin {
                    address,
                    lat,
                    lon,
                    graph_note,
                    photo,
                })
                .collect::<Vec<_>>();
            let pin = lib::locate(&pins, &data.address).ok_or_else(bad)?;
            let node = host.graph_node(&pin.graph_note)?;
            if let Some(id) = &pin.photo {
                if let Ok(blob) = host.document_open(id, "original") {
                    if !blob.media_type.starts_with("image/") {
                        return Err(bad());
                    }
                    let bytes = lattice_pack_sdk::read_all(host, &blob, 16000000)?;
                    return Ok(Outcome::of(&json!({"result":{"lat":pin.lat,"lon":pin.lon,"note":node.title,"photo":id}}))?.with_file("photo",&blob.media_type,bytes));
                }
            }
            return Outcome::of(
                &json!({"result":{"lat":pin.lat,"lon":pin.lon,"note":node.title,"photo":pin.photo}}),
            );
        }
        if matches!(request.action.as_str(), "tile" | "reverse") {
            #[derive(Deserialize)]
            struct Coord {
                z: u8,
                x: u32,
                y: u32,
            }
            let Coord { z, x, y } = input(request)?;
            let bytes = lattice_pack_sdk::read_all(
                host,
                request.blob("document").ok_or_else(bad)?,
                16000000,
            )?;
            let tile = if request.input["raw"] == true {
                lib::decode_tile(&bytes)
            } else {
                lib::tile(&bytes, z, x, y)
            }
            .ok_or_else(bad)?;
            if request.action == "reverse" {
                let pin = lib::reverse(
                    &tile,
                    z,
                    x,
                    y,
                    request.input["lat"].as_f64().ok_or_else(bad)?,
                    request.input["lon"].as_f64().ok_or_else(bad)?,
                )
                .ok_or_else(bad)?;
                return Outcome::of(&json!({"result":pin.address}));
            }
            let mut features = vec![];
            let mut warnings = vec![];
            for layer in tile.layers {
                for (index, f) in layer.features.iter().enumerate() {
                    let attrs = f
                        .tags
                        .chunks(2)
                        .map(|pair| {
                            let k = layer.keys.get(*pair.first()? as usize)?;
                            let v = layer.values.get(*pair.get(1)? as usize)?;
                            let value = [
                                json!(v.boolean),
                                json!(v.integer),
                                json!(v.unsigned),
                                json!(v.signed),
                                json!(v.double),
                                json!(v.float),
                                json!(v.text),
                            ]
                            .into_iter()
                            .find(|x| !x.is_null())?;
                            Some((k.clone(), value))
                        })
                        .collect::<Option<serde_json::Map<_, _>>>();
                    if let Some((paths, attrs)) = lib::paths(f).zip(attrs) {
                        features.push(
                            json!({"layer":layer.name,"id":f.id,"paths":paths,"attributes":attrs}),
                        )
                    } else {
                        warnings.push(
                            json!({"layer":layer.name,"index":index,"reason":"invalid feature"}),
                        )
                    }
                }
            }
            return Outcome::of(&json!({"result":features,"warnings":warnings}));
        }

        if request.action != "nearest" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { pins, lat, lon } = input(request)?;
        let invalid = || PackError::invalid("invalid offline-maps input");
        let pins = pins
            .into_iter()
            .map(|(address, lat, lon)| lib::Pin {
                address,
                lat,
                lon,
                graph_note: String::new(),
                photo: None,
            })
            .collect::<Vec<_>>();
        Outcome::of(&json!({"result":lib::nearest(&pins,lat,lon).ok_or_else(invalid)?.address}))
    }
}
#[test]
fn original_photo() -> PackResult<()> {
    let sample: serde_json::Value = serde_json::from_str(include_str!("../cases/photo.json"))
        .map_err(|_| PackError::invalid("photo case"))?;
    let bytes = include_bytes!("../cases/pin.png");
    let nodes =
        serde_json::from_value(sample["nodes"].clone()).map_err(|_| PackError::invalid("nodes"))?;
    let host = lattice_pack_sdk::testing::MemoryHost::for_pack::<OfflineMaps>()?
        .graph(nodes, vec![])
        .document("p", "original", "image/png", bytes);
    let out = host.run::<OfflineMaps>("locate", sample["input"].clone())?;
    assert_eq!(out.output["result"]["photo"], "p");
    assert_eq!(
        out.files[0].content,
        lattice_pack_sdk::Content::Inline(lattice_pack_sdk::Bytes(bytes.to_vec()))
    );
    Ok(())
}
