use super::Point;
pub struct Report {
    pub paths: Vec<Vec<Point>>,
    pub warnings: Vec<(usize, String)>,
}
fn svg_path(s: &str) -> Option<Vec<Point>> {
    let mut words = String::new();
    for c in s.chars() {
        if c.is_ascii_alphabetic() && !matches!(c, 'e' | 'E') {
            words.push(' ');
            words.push(c);
            words.push(' ')
        } else {
            words.push(if c == ',' { ' ' } else { c })
        }
    }
    let mut tokens = words.split_whitespace().peekable();
    let mut out = vec![];
    let mut p = [0., 0.];
    let mut cmd = "";
    while let Some(&token) = tokens.peek() {
        if token.len() == 1 && token.starts_with(|c: char| c.is_ascii_alphabetic()) {
            cmd = tokens.next()?
        }
        let mut number = || tokens.next()?.parse::<f64>().ok().filter(|n| n.is_finite());
        let relative = cmd.starts_with(|c: char| c.is_ascii_lowercase());
        let origin = if relative { p } else { [0., 0.] };
        match cmd {
            "M" | "m" | "L" | "l" => {
                p = [number()? + origin[0], number()? + origin[1]];
                cmd = if relative { "l" } else { "L" }
            }
            "H" | "h" => p[0] = origin[0] + number()?,
            "V" | "v" => p[1] = origin[1] + number()?,
            "Z" | "z" => {
                p = *out.first()?;
                cmd = ""
            }
            _ => return None,
        }
        out.push(p)
    }
    (out.len() >= 2).then_some(out)
}
pub fn read(bytes: &[u8]) -> Option<Report> {
    let mut report = Report {
        paths: vec![],
        warnings: vec![],
    };
    if bytes.starts_with(b"%PDF") {
        let doc = lopdf::Document::load_mem(bytes).ok()?;
        for (page, id) in doc.get_pages() {
            let content = doc.get_and_decode_page_content(id).ok()?;
            let mut path = vec![];
            for op in content.operations {
                let n = |i: usize| Some(f64::from(op.operands.get(i)?.as_float().ok()?));
                match op.operator.as_str() {
                    "m" => {
                        if path.len() >= 2 {
                            report.paths.push(std::mem::take(&mut path))
                        }
                        path.clear();
                        path.push([n(0)?, n(1)?])
                    }
                    "l" => path.push([n(0)?, n(1)?]),
                    "h" => path.push(*path.first()?),
                    "re" => {
                        let (x, y, w, h) = (n(0)?, n(1)?, n(2)?, n(3)?);
                        report.paths.push(vec![
                            [x, y],
                            [x + w, y],
                            [x + w, y + h],
                            [x, y + h],
                            [x, y],
                        ])
                    }
                    "c" | "v" | "y" | "cm" => report
                        .warnings
                        .push((page as usize, format!("unsupported {}", op.operator))),
                    _ => (),
                }
            }
            if path.len() >= 2 {
                report.paths.push(path)
            }
        }
    } else {
        let doc = roxmltree::Document::parse(std::str::from_utf8(bytes).ok()?).ok()?;
        for (i, node) in doc
            .descendants()
            .filter(|n| n.has_tag_name("path"))
            .enumerate()
        {
            if let Some(points) = node
                .attribute("d")
                .and_then(svg_path)
                .filter(|_| !node.ancestors().any(|n| n.has_attribute("transform")))
            {
                report.paths.push(points)
            } else {
                report
                    .warnings
                    .push((i, "unsupported or invalid path".into()))
            }
        }
    }
    (!report.paths.is_empty()).then_some(report)
}
