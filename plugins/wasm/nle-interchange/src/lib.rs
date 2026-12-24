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
fn tc(f: u32) -> String {
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        f / 86400,
        f / 1440 % 60,
        f / 24 % 60,
        f % 24
    )
}
pub fn encode(cuts: &[Cut], format: Format) -> Option<String> {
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
            r#"<gap name="{escaped}" offset="{pos}/24s" start="{}/24s" duration="{}/24s"/>"#,
            c.source, c.length
        ));
        let rt = |v| serde_json::json!({"OTIO_SCHEMA":"RationalTime.1","rate":24,"value":v});
        clips.push(serde_json::json!({"OTIO_SCHEMA":"Clip.2","name":"AX","metadata":{"lattice":c},"source_range":{"OTIO_SCHEMA":"TimeRange.1","start_time":rt(c.source),"duration":rt(c.length)}}));
        pos = end
    }
    Some(match format {
        Format::Edl => edl,
        Format::Fcpxml => format!(
            r#"<fcpxml version="1.10"><resources><format id="r1" frameDuration="1/24s"/></resources><library><event name="Sequence"><project name="Sequence"><sequence format="r1" duration="{pos}/24s"><spine>{xml}</spine></sequence></project></event></library></fcpxml>"#
        ),
        Format::Otio => {
            serde_json::json!({"OTIO_SCHEMA":"Track.1","kind":"Video","children":clips}).to_string()
        }
    })
}
pub fn decode(s: &str, format: Format) -> Option<Vec<Cut>> {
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
    (encode(&cuts, format)? == s).then_some(cuts)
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
    fn frames(t: &str) -> Option<u32> {
        let mut parts = t.split(':').map(|v| v.parse::<u32>().ok());
        let h = parts.next()??;
        let m = parts.next()??;
        let s = parts.next()??;
        let f = parts.next()??;
        (h < 24 && m < 60 && s < 60 && f < 24 && parts.next().is_none())
            .then(|| ((h * 60 + m) * 60 + s) * 24 + f)
    }
    let mut cuts = vec![];
    for line in text.lines().map(str::trim) {
        if line.starts_with("FCM: DROP") {
            return None;
        }
        if !line.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let p: Vec<_> = line.split_whitespace().collect();
        let [_, reel, "V", "C", a, b, c, d] = p.as_slice() else {
            return None;
        };
        let source = frames(a)?;
        let length = frames(b)?.checked_sub(source)?;
        if length == 0 || frames(d)?.checked_sub(frames(c)?)? != length {
            return None;
        }
        cuts.push(Cut {
            source,
            length,
            marker: reel.to_string(),
            caption: String::new(),
            graph: String::new(),
        });
    }
    (!cuts.is_empty()).then_some(cuts)
}
#[test]
fn external() {
    let cuts = edl24("001 AX V C 00:00:01:23 00:00:02:02 01:00:00:00 01:00:00:03").unwrap();
    assert_eq!((cuts[0].source, cuts[0].length), (47, 3));
}

pub fn import24(text: &str, format: Format) -> Option<Vec<Cut>> {
    let empty = |source, length, marker: String| Cut {
        source,
        length,
        marker,
        caption: String::new(),
        graph: String::new(),
    };
    let mut cuts = vec![];
    match format {
        Format::Edl => return edl24(text),
        Format::Fcpxml => {
            let frames = |t: &str| -> Option<u32> {
                let raw = t.strip_suffix('s')?;
                let (n, d) = raw.split_once('/').unwrap_or((raw, "1"));
                let count = n.parse::<u64>().ok()?.checked_mul(24)?;
                let denom = d.parse::<u64>().ok()?;
                if count.checked_rem(denom)? != 0 {
                    return None;
                }
                u32::try_from(count / denom).ok()
            };
            let doc = roxmltree::Document::parse(text).ok()?;
            for node in doc.descendants().filter(|n| {
                n.has_tag_name("asset-clip") || n.has_tag_name("clip") || n.has_tag_name("gap")
            }) {
                cuts.push(empty(
                    frames(node.attribute("start").unwrap_or("0s"))?,
                    frames(node.attribute("duration")?)?,
                    node.attribute("name").unwrap_or_default().to_owned(),
                ));
            }
        }
        Format::Otio => {
            let json: serde_json::Value = serde_json::from_str(text).ok()?;
            let frames = |n: &serde_json::Value| {
                let value = n["value"].as_f64()?;
                let rate = n["rate"].as_f64()?;
                let f = value * 24. / rate;
                (rate > 0. && f.fract() == 0. && (0.0..=u32::MAX as f64).contains(&f))
                    .then_some(f as u32)
            };
            for child in json["children"].as_array()? {
                let range = &child["source_range"];
                cuts.push(empty(
                    frames(&range["start_time"])?,
                    frames(&range["duration"])?,
                    child["name"].as_str().unwrap_or_default().into(),
                ));
            }
        }
    }
    (!cuts.is_empty() && cuts.iter().all(|c| c.length > 0)).then_some(cuts)
}
#[test]
fn external_ranges() {
    let xml = r#"<fcpxml><asset-clip name="A" start="3s" duration="1/2s"/></fcpxml>"#;
    let json = r#"{"children":[{"name":"A","source_range":{"start_time":{"value":72,"rate":24},"duration":{"value":12,"rate":24}}}]}"#;
    let a = import24(xml, Format::Fcpxml).unwrap();
    assert_eq!(a, import24(json, Format::Otio).unwrap());
    assert_eq!(a[0].length, 12);
}
