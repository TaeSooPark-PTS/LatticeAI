use serde_json::{json, Value};
pub struct Point<'a> {
    pub label: &'a str,
    pub value: f64,
    pub evidence: &'a str,
}
pub fn chart(points: &[Point]) -> Option<(Value, String, Vec<u8>)> {
    let w = u32::try_from(points.len()).ok()?.checked_mul(24)?;
    if w == 0 || w > 32000 {
        return None;
    }
    let max = points.iter().map(|p| p.value.abs()).fold(1., f64::max);
    let mut rows = vec![];
    let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="200">"#);
    let mut pixels = vec![255; w as usize * 200 * 3];
    for (i, p) in points.iter().enumerate() {
        if p.evidence.trim().is_empty() || !p.value.is_finite() {
            return None;
        }
        rows.push(json!({"label":p.label,"value":p.value,"evidence":p.evidence}));
        let h = (p.value.abs() / max * 100.).round() as usize;
        let y = if p.value < 0. { 100 } else { 100 - h };
        let x = i * 24;
        svg.push_str(&format!(
            r#"<rect data-row="{i}" x="{x}" y="{y}" width="20" height="{h}" fill="teal"/>"#
        ));
        for row in y..y + h {
            for col in x..x + 20 {
                let offset = (row * w as usize + col) * 3;
                pixels[offset..offset + 3].copy_from_slice(&[0, 128, 128]);
            }
        }
    }
    svg.push_str("</svg>");
    let mut bytes = vec![];
    let mut encoder = png::Encoder::new(&mut bytes, w, 200);
    encoder.set_color(png::ColorType::Rgb);
    encoder
        .write_header()
        .ok()?
        .write_image_data(&pixels)
        .ok()?;
    Some((
        json!({"data":{"values":rows},"mark":"bar","encoding":{"x":{"field":"label","type":"nominal"},"y":{"field":"value","type":"quantitative"},"tooltip":{"field":"evidence","type":"nominal"}}}),
        svg,
        bytes,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let mut p = Point {
            label: "<script>",
            value: -2.,
            evidence: "",
        };
        assert!(chart(std::slice::from_ref(&p)).is_none());
        p.evidence = "cell";
        let (_, s, b) = chart(&[p]).unwrap();
        assert!(!s.contains("script"));
        assert_eq!(&b[1..4], b"PNG");
    }
}

pub fn vega(points: &[Point], mark: &str) -> Option<Value> {
    let (mut spec, _, _) = chart(points)?;
    match mark {
        "bar" | "line" | "area" | "point" => (),
        "arc" if points.iter().all(|p| p.value >= 0.) => {
            spec["encoding"] = json!({"theta":{"field":"value","type":"quantitative"},"color":{"field":"label","type":"nominal"},"tooltip":{"field":"evidence","type":"nominal"}});
        }
        _ => return None,
    }
    spec["mark"] = json!(mark);
    Some(spec)
}
#[test]
fn marks() {
    for m in ["line", "point", "area", "arc"] {
        let v = vega(
            &[Point {
                label: "A",
                value: 1.,
                evidence: "p1",
            }],
            m,
        )
        .unwrap();
        assert_eq!(v["data"]["values"][0]["evidence"], "p1");
        assert_eq!(v["mark"], m)
    }
}
