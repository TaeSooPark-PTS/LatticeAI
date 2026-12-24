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
