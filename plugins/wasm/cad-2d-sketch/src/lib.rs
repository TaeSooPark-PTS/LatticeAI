use nalgebra::{DMatrix, DVector};
pub type Point = [f64; 2];
#[derive(Clone, Copy, serde::Deserialize)]
pub enum Constraint {
    Horizontal(usize, usize),
    Vertical(usize, usize),
    Concentric(usize, usize),
    Distance(usize, usize, f64),
    Tangent(usize, usize, f64, f64),
    Fixed(usize, Point),
}
pub struct Solution {
    pub points: Vec<Point>,
    pub freedom: usize,
    pub redundant: usize,
}
fn residual(p: &[Point], rules: &[Constraint]) -> Option<DVector<f64>> {
    use Constraint::*;
    let mut r = vec![];
    for &rule in rules {
        match rule {
            Fixed(i, [x, y]) => {
                let a = p.get(i)?;
                r.extend([a[0] - x, a[1] - y])
            }
            Horizontal(i, j)
            | Vertical(i, j)
            | Concentric(i, j)
            | Distance(i, j, _)
            | Tangent(i, j, _, _) => {
                let a = p.get(i)?;
                let b = p.get(j)?;
                let x = a[0] - b[0];
                let y = a[1] - b[1];
                match rule {
                    Horizontal(..) => r.push(y),
                    Vertical(..) => r.push(x),
                    Concentric(..) => r.extend([x, y]),
                    Distance(_, _, d) if d > 0. => r.push(x.hypot(y) - d),
                    Tangent(_, _, u, v) if u > 0. && v > 0. => r.push(x.hypot(y) - u - v),
                    _ => return None,
                }
            }
        }
    }
    r.iter()
        .all(|v| v.is_finite())
        .then(|| DVector::from_vec(r))
}
pub fn solve(mut p: Vec<Point>, rules: &[Constraint]) -> Option<Solution> {
    let n = p.len() * 2;
    if n == 0 || p.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    if rules.is_empty() {
        return Some(Solution {
            points: p,
            freedom: n,
            redundant: 0,
        });
    }
    for _ in 0..64 {
        let r = residual(&p, rules)?;
        let m = r.len();
        let mut j = DMatrix::zeros(m, n);
        for i in 0..n {
            let x = p[i / 2][i % 2];
            let h = 1e-6 * x.abs().max(1.);
            p[i / 2][i % 2] = x + h;
            let plus = residual(&p, rules)?;
            p[i / 2][i % 2] = x - h;
            let minus = residual(&p, rules)?;
            p[i / 2][i % 2] = x;
            j.set_column(i, &((plus - minus) / (2. * h)))
        }
        let svd = j.svd(true, true);
        let rank = svd.rank(1e-8);
        if r.amax() < 1e-8 {
            return Some(Solution {
                points: p,
                freedom: n - rank,
                redundant: m - rank,
            });
        }
        let dx = svd.solve(&r, 1e-9).ok()?;
        for (a, d) in p.iter_mut().flatten().zip(dx.iter()) {
            *a -= d
        }
    }
    None
}
pub fn export(points: &[Point]) -> (String, String) {
    render_lines(points.windows(2).map(|s| (s[0], s[1])))
}
fn render_lines(lines: impl Iterator<Item = (Point, Point)>) -> (String, String) {
    let mut dxf = String::from("0\nSECTION\n2\nENTITIES\n");
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg">"#);
    for ([x, y], [u, v]) in lines {
        dxf.push_str(&format!(
            "0\nLINE\n8\n0\n10\n{x}\n20\n{y}\n11\n{u}\n21\n{v}\n"
        ));
        svg.push_str(&format!(
            r#"<line x1="{x}" y1="{y}" x2="{u}" y2="{v}" stroke="black"/>"#
        ))
    }
    dxf.push_str("0\nENDSEC\n0\nEOF\n");
    svg.push_str("</svg>");
    (dxf, svg)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        use Constraint::*;
        let p = vec![[0., 0.], [3., 1.]];
        let s = solve(
            p.clone(),
            &[Horizontal(0, 1), Distance(0, 1, 5.), Horizontal(0, 1)],
        )
        .unwrap();
        assert_eq!((s.freedom, s.redundant), (2, 1));
        assert!((s.points[1][0] - s.points[0][0] - 5.).abs() < 1e-6);
        assert!(solve(p, &[Distance(0, 1, 2.), Distance(0, 1, 3.)]).is_none());
    }
}

pub fn lines(dxf: &str) -> Option<Vec<Point>> {
    let mut points = vec![];
    let rows: Vec<_> = dxf.lines().map(str::trim).collect();
    let (pairs, tail) = rows.as_chunks::<2>();
    if !tail.is_empty() {
        return None;
    }
    for (i, item) in pairs.iter().enumerate() {
        if item != &["0", "LINE"] {
            continue;
        }
        let coord = |tag: &str| {
            pairs[i + 1..]
                .iter()
                .take_while(|p| p[0] != "0")
                .find(|p| p[0] == tag)?
                .get(1)?
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
        };
        let start = [coord("10")?, coord("20")?];
        if points.last() != Some(&start) {
            points.push(start)
        }
        points.push([coord("11")?, coord("21")?]);
    }
    (!points.is_empty()).then_some(points)
}
#[test]
fn precision() {
    let p = [[0., 1.], [3.123456789, 4.], [2., 5.]];
    let (a, b) = export(&p);
    assert_eq!(lines(&a).or_else(|| lines(&b)).unwrap(), p);
}

#[test]
fn dimension_accuracy() {
    for scale in [1., 10., 25.4] {
        let s = solve(
            vec![[0., 0.], [1.2, 0.]],
            &[
                Constraint::Fixed(0, [0., 0.]),
                Constraint::Horizontal(0, 1),
                Constraint::Distance(0, 1, 1.),
            ],
        )
        .unwrap();
        assert!((s.points[1][0] * scale - scale).abs() < 1e-6);
        assert_eq!(s.freedom, 0);
    }
}
pub fn geometry(
    points: &[Point],
    circles: &[(usize, f64)],
    arcs: &[(usize, f64, f64, f64)],
) -> Option<(String, String)> {
    geometry_with_segments(points, circles, arcs, None)
}
pub fn geometry_with_segments(
    points: &[Point],
    circles: &[(usize, f64)],
    arcs: &[(usize, f64, f64, f64)],
    segments: Option<&[[usize; 2]]>,
) -> Option<(String, String)> {
    let (mut dxf, mut svg) = if let Some(segments) = segments {
        let lines = segments
            .iter()
            .map(|&[i, j]| Some((*points.get(i)?, *points.get(j)?)))
            .collect::<Option<Vec<_>>>()?;
        render_lines(lines.into_iter())
    } else {
        let centers = circles
            .iter()
            .map(|c| c.0)
            .chain(arcs.iter().map(|a| a.0))
            .collect::<std::collections::BTreeSet<_>>();
        let path = points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (!centers.contains(&i)).then_some(*p))
            .collect::<Vec<_>>();
        export(&path)
    };
    dxf.truncate(dxf.len() - "0\nENDSEC\n0\nEOF\n".len());
    svg.truncate(svg.len() - 6);
    for &(i, r) in circles {
        let [x, y] = *points.get(i)?;
        if r <= 0. || !r.is_finite() {
            return None;
        }
        dxf.push_str(&format!("0\nCIRCLE\n8\n0\n10\n{x}\n20\n{y}\n40\n{r}\n"));
        svg.push_str(&format!(
            r#"<circle cx="{x}" cy="{y}" r="{r}" stroke="black" fill="none"/>"#
        ))
    }
    for &(i, r, a, b) in arcs {
        let [x, y] = *points.get(i)?;
        let sweep = (b - a).rem_euclid(360.);
        if r <= 0. || !r.is_finite() || !sweep.is_finite() || sweep == 0. {
            return None;
        }
        dxf.push_str(&format!(
            "0\nARC\n8\n0\n10\n{x}\n20\n{y}\n40\n{r}\n50\n{a}\n51\n{b}\n"
        ));
        let at = |t: f64| (x + r * t.to_radians().cos(), y + r * t.to_radians().sin());
        let (sx, sy) = at(a);
        let (ex, ey) = at(b);
        let large = u8::from(sweep > 180.);
        svg.push_str(&format!(
            r#"<path d="M{sx} {sy} A{r} {r} 0 {large} 1 {ex} {ey}" stroke="black" fill="none"/>"#
        ))
    }
    dxf.push_str("0\nENDSEC\n0\nEOF\n");
    svg.push_str("</svg>");
    Some((dxf, svg))
}
