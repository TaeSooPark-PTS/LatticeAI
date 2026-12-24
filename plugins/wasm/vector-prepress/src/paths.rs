use super::Point;
pub struct Report {
    pub paths: Vec<Vec<Point>>,
    pub warnings: Vec<(usize, String)>,
}
use svgtypes::{SimplePathSegment::*, Transform as T};
fn map(m: T, [x, y]: Point) -> Point {
    [m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f]
}
fn compose(m: T, n: T) -> T {
    let [e, f] = map(m, [n.e, n.f]);
    T::new(
        m.a * n.a + m.c * n.b,
        m.b * n.a + m.d * n.b,
        m.a * n.c + m.c * n.d,
        m.b * n.c + m.d * n.d,
        e,
        f,
    )
}
fn curve(path: &mut Vec<Point>, a: Point, b: Point, c: Point) -> Option<()> {
    let p = *path.last()?;
    for i in 1..=16 {
        let t = f64::from(i) / 16.;
        let u = 1. - t;
        path.push(std::array::from_fn(|k| {
            u * u * u * p[k] + 3. * u * u * t * a[k] + 3. * u * t * t * b[k] + t * t * t * c[k]
        }))
    }
    Some(())
}
fn svg_path(node: roxmltree::Node<'_, '_>) -> Option<Vec<Vec<Point>>> {
    let m = node
        .ancestors()
        .filter_map(|n| n.attribute("transform"))
        .try_fold(T::default(), |m, s| Some(compose(s.parse().ok()?, m)))?;
    let mut paths = vec![];
    let mut p = vec![];
    for op in svgtypes::SimplifyingPathParser::from(node.attribute("d")?) {
        match op.ok()? {
            MoveTo { x, y } => {
                if p.len() > 1 {
                    paths.push(std::mem::take(&mut p))
                }
                p.clear();
                p.push(map(m, [x, y]))
            }
            LineTo { x, y } => p.push(map(m, [x, y])),
            CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => curve(&mut p, map(m, [x1, y1]), map(m, [x2, y2]), map(m, [x, y]))?,
            Quadratic { x1, y1, x, y } => {
                let q = map(m, [x1, y1]);
                let end = map(m, [x, y]);
                let ctrl = |a: Point| std::array::from_fn(|k| (a[k] + 2. * q[k]) / 3.);
                let first = ctrl(*p.last()?);
                curve(&mut p, first, ctrl(end), end)?
            }
            ClosePath => p.push(*p.first()?),
        }
    }
    if p.len() > 1 {
        paths.push(p)
    }
    (!paths.is_empty()).then_some(paths)
}
pub fn read(bytes: &[u8]) -> Option<Report> {
    let mut report = Report {
        paths: vec![],
        warnings: vec![],
    };
    if bytes.starts_with(b"%PDF") {
        let doc = lopdf::Document::load_mem(bytes).ok()?;
        for (_, id) in doc.get_pages() {
            let content = doc.get_and_decode_page_content(id).ok()?;
            let mut path = vec![];
            let mut m = T::default();
            let mut stack = vec![];
            for op in content.operations {
                let n = |i: usize| Some(f64::from(op.operands.get(i)?.as_float().ok()?));
                match op.operator.as_str() {
                    "m" => {
                        if path.len() >= 2 {
                            report.paths.push(std::mem::take(&mut path))
                        }
                        path.clear();
                        path.push(map(m, [n(0)?, n(1)?]))
                    }
                    "l" => path.push(map(m, [n(0)?, n(1)?])),
                    "h" => path.push(*path.first()?),
                    "re" => {
                        let (x, y, w, h) = (n(0)?, n(1)?, n(2)?, n(3)?);
                        report.paths.push(
                            [[x, y], [x + w, y], [x + w, y + h], [x, y + h], [x, y]]
                                .into_iter()
                                .map(|p| map(m, p))
                                .collect(),
                        )
                    }
                    "q" => stack.push(m),
                    "Q" => m = stack.pop()?,
                    "cm" => m = compose(m, T::new(n(0)?, n(1)?, n(2)?, n(3)?, n(4)?, n(5)?)),
                    "c" | "v" | "y" => {
                        let point = |i| Some(map(m, [n(i)?, n(i + 1)?]));
                        let (a, b, c) = match op.operator.as_str() {
                            "v" => (*path.last()?, point(0)?, point(2)?),
                            "y" => (point(0)?, point(2)?, point(2)?),
                            _ => (point(0)?, point(2)?, point(4)?),
                        };
                        curve(&mut path, a, b, c)?
                    }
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
            if let Some(points) = svg_path(node) {
                report.paths.extend(points)
            } else {
                report
                    .warnings
                    .push((i, "unsupported or invalid path".into()))
            }
        }
    }
    (!report.paths.is_empty()
        && report
            .paths
            .iter()
            .flatten()
            .flatten()
            .all(|x| x.is_finite()))
    .then_some(report)
}
