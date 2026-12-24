use serde::{Deserialize, Serialize};
#[derive(Serialize, Deserialize, PartialEq, Debug)]
pub struct Cut {
    pub source: u32,
    pub length: u32,
    pub marker: String,
    pub caption: String,
    pub graph: String,
}
#[derive(Clone, Copy)]
pub enum Format {
    Edl,
    Fcpxml,
    Otio,
}
fn tc(f: u32, rate: u32) -> String {
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        f / rate / 3600,
        f / rate / 60 % 60,
        f / rate % 60,
        f % rate
    )
}
pub fn encode(cuts: &[Cut], format: Format) -> Option<String> {
    encode_at(cuts, format, 24.)
}
fn timing(fps: f64) -> Option<(u32, u32)> {
    if ![23.976, 24., 25., 29.97, 30., 48., 50., 59.94, 60.].contains(&fps) {
        return None;
    }
    let rate = fps.round() as u32;
    Some(if fps.fract() == 0. {
        (rate, 1)
    } else {
        (rate * 1000, 1001)
    })
}
pub fn encode_at(cuts: &[Cut], format: Format, fps: f64) -> Option<String> {
    let (n, d) = timing(fps)?;
    let tc = |f| tc(f, fps.round() as u32);
    let seconds = |f: u32| format!("{}/{}s", u64::from(f) * u64::from(d), n);
    let mut pos = 0u32;
    let mut edl = String::from("TITLE: Sequence\nFCM: NON-DROP FRAME\n");
    let mut xml = String::new();
    let mut clips = vec![];
    for (i, c) in cuts.iter().enumerate() {
        if c.length == 0 {
            return None;
        }
        let end = pos.checked_add(c.length)?;
        let stop = c.source.checked_add(c.length)?;
        let meta = serde_json::to_string(c).ok()?;
        edl.push_str(&format!(
            "{:03}  AX       V     C        {} {} {} {}\n* LATTICE {}\n",
            i + 1,
            tc(c.source),
            tc(stop),
            tc(pos),
            tc(end),
            meta
        ));
        let escaped = meta
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('"', "&quot;");
        xml.push_str(&format!(
            r#"<gap name="{escaped}" offset="{}" start="{}" duration="{}"/>"#,
            seconds(pos),
            seconds(c.source),
            seconds(c.length)
        ));
        let rate = if d == 1 {
            serde_json::json!(n)
        } else {
            serde_json::json!(f64::from(n) / f64::from(d))
        };
        let rt = |v| serde_json::json!({"OTIO_SCHEMA":"RationalTime.1","rate":rate,"value":v});
        clips.push(serde_json::json!({"OTIO_SCHEMA":"Clip.2","name":"AX","metadata":{"lattice":c},"source_range":{"OTIO_SCHEMA":"TimeRange.1","start_time":rt(c.source),"duration":rt(c.length)}}));
        pos = end
    }
    Some(match format {
        Format::Edl => edl,
        Format::Fcpxml => format!(
            r#"<fcpxml version="1.10"><resources><format id="r1" frameDuration="{d}/{n}s"/></resources><library><event name="Sequence"><project name="Sequence"><sequence format="r1" duration="{}"><spine>{xml}</spine></sequence></project></event></library></fcpxml>"#,
            seconds(pos)
        ),
        Format::Otio => {
            serde_json::json!({"OTIO_SCHEMA":"Track.1","kind":"Video","children":clips}).to_string()
        }
    })
}
pub fn decode(s: &str, format: Format) -> Option<Vec<Cut>> {
    decode_at(s, format, 24.)
}
pub fn decode_at(s: &str, format: Format, fps: f64) -> Option<Vec<Cut>> {
    let cuts: Vec<Cut> = match format {
        Format::Edl => s
            .lines()
            .filter_map(|l| l.strip_prefix("* LATTICE "))
            .map(|m| serde_json::from_str(m).ok())
            .collect::<Option<_>>()?,
        Format::Fcpxml => roxmltree::Document::parse(s)
            .ok()?
            .descendants()
            .filter(|n| n.has_tag_name("gap"))
            .map(|n| serde_json::from_str(n.attribute("name")?).ok())
            .collect::<Option<_>>()?,
        Format::Otio => serde_json::from_str::<serde_json::Value>(s).ok()?["children"]
            .as_array()?
            .iter()
            .map(|c| serde_json::from_value(c["metadata"]["lattice"].clone()).ok())
            .collect::<Option<_>>()?,
    };
    (encode_at(&cuts, format, fps)? == s).then_some(cuts)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let cuts = vec![Cut {
            source: 93,
            length: 48,
            marker: "A&B".into(),
            caption: "안녕".into(),
            graph: "g".into(),
        }];
        for f in [Format::Edl, Format::Fcpxml, Format::Otio] {
            let text = encode(&cuts, f).unwrap();
            assert_eq!(decode(&text, f).unwrap(), cuts);
        }
    }
}

pub fn edl24(text: &str) -> Option<Vec<Cut>> {
    import24(text, Format::Edl)
}
#[test]
fn external() {
    let cuts = edl24("001 AX V C 00:00:01:23 00:00:02:02 01:00:00:00 01:00:00:03").unwrap();
    assert_eq!((cuts[0].source, cuts[0].length), (47, 3));
}

pub fn import24(text: &str, format: Format) -> Option<Vec<Cut>> {
    let cuts: Vec<_> = timeline(text, format, 24.)?
        .items
        .into_iter()
        .filter(|i| i.kind != "Transition")
        .map(|i| Cut {
            source: i.source,
            length: i.length,
            marker: i.name,
            caption: String::new(),
            graph: String::new(),
        })
        .collect();
    (!cuts.is_empty()).then_some(cuts)
}
#[test]
fn external_ranges() {
    let xml = r#"<fcpxml><asset-clip name="A" start="3s" duration="1/2s"/></fcpxml>"#;
    let json = r#"{"children":[{"name":"A","source_range":{"start_time":{"value":72,"rate":24},"duration":{"value":12,"rate":24}}}]}"#;
    let a = import24(xml, Format::Fcpxml).unwrap();
    assert_eq!(a, import24(json, Format::Otio).unwrap());
    assert_eq!(a[0].length, 12);
}
#[test]
fn tracks() {
    let t = timeline(
        "FCM: DROP FRAME\n001 AX A C 00:00:00;00 00:01:00;02 00:00:00;00 00:01:00;02",
        Format::Edl,
        29.97,
    )
    .unwrap();
    assert_eq!(t.items[0].length, 1800);
    let t=timeline(r#"{"OTIO_SCHEMA":"Timeline.1","tracks":{"OTIO_SCHEMA":"Stack.1","children":[{"OTIO_SCHEMA":"Track.1","children":[{"OTIO_SCHEMA":"Gap.1","source_range":{"duration":{"value":25,"rate":25}}},{"OTIO_SCHEMA":"Other"}]}]}}"#,Format::Otio,25.).unwrap();
    assert_eq!(t.items[0].length, 25);
    assert_eq!(t.losses.len(), 1);
}
#[derive(Serialize)]
pub struct Timeline {
    pub fps: f64,
    pub drop_frame: bool,
    pub items: Vec<Item>,
    pub losses: Vec<String>,
}
#[derive(Serialize, Default)]
pub struct Item {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    pub track: String,
    pub kind: String,
    pub name: String,
    pub position: u32,
    pub source: u32,
    pub length: u32,
}
fn frames(t: &str, fps: f64, df: bool) -> Option<u32> {
    let parts = t
        .split([':', ';'])
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let &[h, m, s, f] = parts.as_slice() else {
        return None;
    };
    let rate = fps.round() as u32;
    if h >= 24 || m >= 60 || s >= 60 || f >= rate {
        return None;
    }
    let mins = h * 60 + m;
    let mut n = (mins * 60 + s) * rate + f;
    if df {
        if !matches!(rate, 30 | 60) || (s == 0 && f < rate / 15 && !mins.is_multiple_of(10)) {
            return None;
        }
        n -= rate / 15 * (mins - mins / 10)
    }
    Some(n)
}
fn count(v: f64) -> Option<u32> {
    ((0.0..=u32::MAX as f64).contains(&v) && (v - v.round()).abs() < 0.001)
        .then(|| v.round() as u32)
}
pub fn timeline(text: &str, format: Format, fps: f64) -> Option<Timeline> {
    let (n, d) = timing(fps)?;
    let rate = f64::from(n) / f64::from(d);
    let mut t = Timeline {
        fps,
        drop_frame: false,
        items: vec![],
        losses: vec![],
    };
    match format {
        Format::Edl => {
            t.drop_frame = text.lines().any(|l| {
                l.trim().starts_with("FCM: DROP")
                    || l.trim().starts_with(|c: char| c.is_ascii_digit())
                        && l.split_whitespace().last().is_some_and(|s| s.contains(';'))
            });
            if t.drop_frame && fps != 29.97 && fps != 59.94 {
                return None;
            }
            let mut ends = std::collections::BTreeMap::new();
            for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                if l.starts_with("TITLE:") || l.starts_with("FCM:") {
                    continue;
                }
                let p: Vec<_> = l.split_whitespace().collect();
                if let ["M2", reel, speed, _] = p.as_slice() {
                    if let Some(item) = t.items.last_mut().filter(|i| i.name == *reel) {
                        item.speed = speed
                            .parse::<f64>()
                            .ok()
                            .filter(|n| n.is_finite())
                            .map(|v| v / fps);
                        if item.speed.is_some() {
                            continue;
                        }
                    }
                }
                let parse = || {
                    let [_, reel, track, op, extra @ .., a, b, c, d] = p.as_slice() else {
                        return None;
                    };
                    let tc = |s| frames(s, fps, t.drop_frame);
                    let source = tc(a)?;
                    let position = tc(c)?;
                    let length = tc(b)?.checked_sub(source)?;
                    if length == 0 || tc(d)?.checked_sub(position)? != length {
                        return None;
                    }
                    let transition = match (*op, extra) {
                        ("C", []) => 0,
                        ("D", [n]) => n.parse().ok()?,
                        _ => return None,
                    };
                    Some((
                        Item {
                            source,
                            position,
                            length,
                            track: track.to_string(),
                            speed: None,
                            name: reel.to_string(),
                            kind: if *reel == "BL" { "Gap" } else { "Clip" }.into(),
                        },
                        transition,
                    ))
                };
                if let Some((item, n)) = parse() {
                    if let Some(end) =
                        ends.insert(item.track.clone(), item.position.checked_add(item.length)?)
                    {
                        if end < item.position {
                            t.items.push(Item {
                                track: item.track.clone(),
                                kind: "Gap".into(),
                                position: end,
                                length: item.position - end,
                                ..Default::default()
                            })
                        }
                    }
                    if n > 0 {
                        t.items.push(Item {
                            track: item.track.clone(),
                            kind: "Transition".into(),
                            position: item.position,
                            length: n,
                            ..Default::default()
                        })
                    }
                    t.items.push(item);
                } else {
                    t.losses.push(l.into())
                }
            }
        }
        Format::Otio => {
            let root: serde_json::Value = serde_json::from_str(text).ok()?;
            let stack = root.get("tracks").unwrap_or(&root);
            let tracks = if stack["OTIO_SCHEMA"]
                .as_str()
                .unwrap_or_default()
                .starts_with("Stack")
            {
                stack["children"].as_array()?.as_slice()
            } else {
                std::slice::from_ref(stack)
            };
            for (index, track) in tracks.iter().enumerate() {
                let mut pos = 0u32;
                let Some(children) = track["children"].as_array() else {
                    t.losses.push(format!("track {index}"));
                    continue;
                };
                for child in children {
                    let kind = child["OTIO_SCHEMA"]
                        .as_str()
                        .unwrap_or("Clip")
                        .split('.')
                        .next()?;
                    let time = |v: &serde_json::Value| {
                        let r = v["rate"].as_f64()?;
                        count(
                            v["value"].as_f64()?
                                * if (r - fps).abs() < 0.001 {
                                    1.
                                } else {
                                    rate / r
                                },
                        )
                    };
                    let range = &child["source_range"];
                    let parse = || match kind {
                        "Clip" | "Gap" => Some((
                            if range["start_time"].is_null() {
                                0
                            } else {
                                time(&range["start_time"])?
                            },
                            time(&range["duration"])?,
                        )),
                        "Transition" => {
                            let a = time(&child["in_offset"])?;
                            Some((a, a.checked_add(time(&child["out_offset"])?)?))
                        }
                        _ => None,
                    };
                    let Some((source, length)) = parse().filter(|(_, n)| *n > 0) else {
                        t.losses.push(format!("{index}/{kind}"));
                        continue;
                    };
                    let speed = child["effects"]
                        .as_array()
                        .and_then(|effects| {
                            effects.first().filter(|e| {
                                effects.len() == 1 && e["OTIO_SCHEMA"] == "LinearTimeWarp.1"
                            })
                        })
                        .and_then(|e| e["time_scalar"].as_f64());
                    for k in [
                        "effects",
                        "markers",
                        "media_references",
                        "media_reference",
                        "metadata",
                    ] {
                        if k == "effects" && speed.is_some() {
                            continue;
                        }
                        if child.get(k).is_some_and(|v| {
                            !v.is_null()
                                && v != &serde_json::json!([])
                                && v != &serde_json::json!({})
                        }) {
                            t.losses.push(format!("{index}/{pos}/{k}"))
                        }
                    }
                    t.items.push(Item {
                        source,
                        length,
                        speed,
                        position: if kind == "Transition" {
                            pos.saturating_sub(source)
                        } else {
                            pos
                        },
                        kind: kind.into(),
                        name: child["name"].as_str().unwrap_or_default().into(),
                        track: format!(
                            "{}{}",
                            track["kind"].as_str().unwrap_or("Video"),
                            index + 1
                        ),
                    });
                    if kind != "Transition" {
                        pos = pos.checked_add(length)?
                    }
                }
            }
        }
        Format::Fcpxml => {
            let xml = roxmltree::Document::parse(text).ok()?;
            let time = |s: &str| {
                let v = s.strip_suffix('s')?;
                let (n, d) = v.split_once('/').unwrap_or((v, "1"));
                count(n.parse::<f64>().ok()? * rate / d.parse::<f64>().ok()?)
            };
            let mut ends = std::collections::BTreeMap::new();
            for node in xml.descendants().filter(|n| n.is_element()) {
                let kind = match node.tag_name().name() {
                    "clip" | "asset-clip" => "Clip",
                    "transition" => "Transition",
                    "gap" => "Gap",
                    k => {
                        if node.attribute("duration").is_some() && k != "sequence" {
                            t.losses.push(k.into())
                        }
                        continue;
                    }
                };
                let Some(length) = node.attribute("duration").and_then(time) else {
                    t.losses.push(kind.into());
                    continue;
                };
                let lane = node.attribute("lane").unwrap_or("0");
                let parse_time = |name, default| match node.attribute(name) {
                    Some(raw) => time(raw),
                    None => Some(default),
                };
                let (Some(position), Some(source)) = (
                    parse_time("offset", ends.get(lane).copied().unwrap_or(0)),
                    parse_time("start", 0),
                ) else {
                    t.losses.push(format!("{lane}/{kind}"));
                    continue;
                };
                t.items.push(Item {
                    position,
                    length,
                    source,
                    name: node.attribute("name").unwrap_or_default().into(),
                    track: lane.into(),
                    speed: if let Some(map) = node.children().find(|n| n.has_tag_name("timeMap")) {
                        let pts = map
                            .children()
                            .filter(|n| n.has_tag_name("timept"))
                            .collect::<Vec<_>>();
                        if let [a, b] = pts.as_slice() {
                            let diff = |key| {
                                Some(
                                    f64::from(time(b.attribute(key)?)?)
                                        - f64::from(time(a.attribute(key)?)?),
                                )
                            };
                            let dt = diff("time")?;
                            if dt <= 0. {
                                return None;
                            }
                            Some(diff("value")? / dt)
                        } else {
                            t.losses.push("timeMap".into());
                            None
                        }
                    } else {
                        None
                    },
                    kind: kind.into(),
                });
                if kind != "Transition" {
                    ends.insert(lane, position.checked_add(length)?);
                }
            }
        }
    }
    Some(t)
}

#[test]
fn rates_and_dissolves() {
    for fps in [23.976, 24., 25., 29.97, 30., 60.] {
        let t=timeline("FCM: NON-DROP FRAME\n001 AX V C 00:00:00:00 00:00:01:00 00:00:00:00 00:00:01:00\n002 BX V D 010 00:00:00:00 00:00:01:00 00:00:02:00 00:00:03:00",Format::Edl,fps).unwrap();
        assert_eq!(t.items[0].length, fps.round() as u32);
        assert_eq!(t.items[1].kind, "Gap");
        assert_eq!(t.items[2].kind, "Transition");
    }
    assert_eq!(frames("00:01:00;00", 29.97, true), None);
    assert_eq!(frames("00:10:00;00", 29.97, true), Some(17982));
}

#[test]
fn fractional_roundtrip() {
    let cuts = [Cut {
        source: 3700,
        length: 60,
        caption: "서울".into(),
        marker: "A&B".into(),
        graph: "g".into(),
    }];
    for format in [Format::Edl, Format::Otio, Format::Fcpxml] {
        for rate in [23.976, 24., 25., 29.97, 30., 48., 50., 59.94, 60.] {
            let text = encode_at(&cuts, format, rate).unwrap();
            assert_eq!(decode_at(&text, format, rate).unwrap(), cuts);
            let t = timeline(&text, format, rate).unwrap();
            assert_eq!((t.items[0].source, t.items[0].length), (3700, 60))
        }
    }
    assert_eq!(frames("00:01:00;04", 59.94, true), Some(3600));
    assert_eq!(frames("00:01:00;03", 59.94, true), None);
}
