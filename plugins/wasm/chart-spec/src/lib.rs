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

pub fn render(points: &[Point], mark: &str) -> Option<(Value, String, Vec<u8>)> {
    if !matches!(mark, "bar" | "line" | "point") || points.len() > 400 {
        return None;
    }
    let spec = vega(points, mark)?;
    let w = points.len() * 72 + 100;
    let mut pixels = vec![255; w * 260 * 3];
    let mut dot = |x: usize, y: usize, color: [u8; 3]| {
        let at = (y * w + x) * 3;
        pixels[at..at + 3].copy_from_slice(&color)
    };
    let black = [20, 30, 40];
    let teal = [0, 128, 128];
    let max = points.iter().map(|p| p.value.abs()).fold(1., f64::max);
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="260"><path d="M64 20V220 M64 120H{w}" stroke="black"/>"#
    );
    for x in 64..w {
        dot(x, 120, black)
    }
    for y in 20..=220 {
        dot(64, y, black)
    }
    for i in 0..=4 {
        let y = i * 50 + 20;
        for x in 58..64 {
            dot(x, y, black)
        }
        let tick = max * (1. - i as f64 / 2.);
        svg.push_str(&format!(r#"<path d="M58 {y}h6" stroke="black"/><text x="55" y="{y}" text-anchor="end">{tick:.2}</text>"#))
    }
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut last = None;
    for (i, p) in points.iter().enumerate() {
        let x = 100 + i * 72;
        let y = (120. - p.value / max * 100.).round() as usize;
        svg.push_str(&format!(r#"<g fill="teal"><title>{}</title><text x="{x}" y="245" text-anchor="middle">{}</text>"#,escape(p.evidence),escape(p.label)));
        if mark == "bar" {
            let left = x - 18;
            let top = y.min(120);
            let h = y.abs_diff(120);
            svg.push_str(&format!(
                r#"<rect x="{left}" y="{top}" width="36" height="{h}"/>"#
            ));
            for a in left..left + 36 {
                for b in top..top + h {
                    dot(a, b, teal)
                }
            }
        } else {
            if let Some(prev) = last.filter(|_| mark == "line") {
                let from = x - 72;
                svg.push_str(&format!(
                    r#"<path d="M{from} {prev}L{x} {y}" stroke="teal"/>"#
                ));
                for n in 0..=216 {
                    dot(from + n / 3, (prev * (216 - n) + y * n) / 216, teal)
                }
            }
            svg.push_str(&format!(r#"<circle cx="{x}" cy="{y}" r="4"/>"#));
            for a in x - 4..=x + 4 {
                for b in y - 4..=y + 4 {
                    if a.abs_diff(x).pow(2) + b.abs_diff(y).pow(2) <= 16 {
                        dot(a, b, teal)
                    }
                }
            }
            last = Some(y);
        }
        svg.push_str("</g>")
    }
    svg.push_str("</svg>");
    let atlas = include_bytes!(concat!(env!("OUT_DIR"), "/glyphs"))
        .as_chunks::<145>()
        .0;
    let mut label = |center: usize, baseline: usize, text: &str, color: [u8; 3]| {
        let glyphs = text
            .chars()
            .take(6)
            .map(|c| {
                &atlas[match c {
                    ' '..='~' => c as usize - 32,
                    '가'..='힣' => 95 + c as usize - '가' as usize,
                    _ => 31,
                }]
            })
            .collect::<Vec<_>>();
        let mut left = center as i32 - glyphs.iter().map(|g| i32::from(g[0])).sum::<i32>() / 2;
        for glyph in glyphs {
            for (i, &a) in glyph[1..].iter().enumerate() {
                let x = left + (i % 12) as i32;
                let y = baseline as i32 - 10 + (i / 12) as i32;
                if a > 0 && (0..w as i32).contains(&x) && (0..260).contains(&y) {
                    dot(
                        x as usize,
                        y as usize,
                        color.map(|v| 255 - ((255 - u16::from(v)) * u16::from(a) / 255) as u8),
                    )
                }
            }
            left += i32::from(glyph[0])
        }
    };
    for i in 0..=4 {
        let tick = max * (1. - i as f64 / 2.);
        let s = format!("{tick:.2}");
        label(
            29,
            24 + 50 * i,
            &if s.len() > 6 {
                format!("{tick:.0e}")
            } else {
                s
            },
            black,
        )
    }
    for (i, p) in points.iter().enumerate() {
        label(100 + i * 72, 245, p.label, teal)
    }
    label(100, 14, "값", teal);
    for x in 76..88 {
        for y in 6..14 {
            dot(x, y, teal)
        }
    }
    let mut png = vec![];
    let mut encoder = png::Encoder::new(&mut png, w as u32, 260);
    encoder.set_color(png::ColorType::Rgb);
    encoder
        .write_header()
        .ok()?
        .write_image_data(&pixels)
        .ok()?;
    Some((spec, svg, png))
}
