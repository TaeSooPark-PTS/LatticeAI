use super::Position;

pub(super) fn layout(count: usize, edges: &[(usize, usize)], digest: &[u8; 32]) -> Vec<Position> {
    let mut seed = u64::from_le_bytes(digest[..8].try_into().expect("eight-byte seed"));
    let mut random = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as f64 / u32::MAX as f64 - 0.5
    };
    let radius = 65.0 * (count as f64).sqrt();
    let mut positions: Vec<_> = (0..count)
        .map(|_| Position {
            x: radius * random(),
            y: radius * random(),
        })
        .collect();
    let mut forces = vec![Position::default(); count];
    for iteration in 0..40 {
        let tree = (count > 300).then(|| Quad::build(&positions, (0..count).collect(), 0));
        for (index, point) in positions.iter().enumerate() {
            let force = &mut forces[index];
            *force = Position::default();
            if let Some(tree) = &tree {
                tree.repel(index, &positions, force);
            } else {
                for (other, position) in positions.iter().enumerate() {
                    if other != index {
                        repel(*point, *position, 1.0, force);
                    }
                }
            }
            force.add_scaled(*point, -0.15);
        }
        for &(source, target) in edges {
            let delta = positions[target].offset(positions[source]);
            let strength = delta.norm() / 65.0;
            forces[source].add_scaled(delta, strength);
            forces[target].add_scaled(delta, -strength);
        }
        let temperature = radius * (40 - iteration) as f64 / 240.0;
        for (point, force) in positions.iter_mut().zip(&forces) {
            point.add_scaled(*force, (temperature / force.norm().max(1.0)).min(1.0));
        }
    }
    positions
}

fn repel(point: Position, center: Position, mass: f64, force: &mut Position) {
    let delta = point.offset(center);
    let distance_squared = delta.x * delta.x + delta.y * delta.y;
    force.add_scaled(delta, 65.0 * 65.0 * mass / distance_squared.max(1.0));
}

struct Quad {
    min: Position,
    max: Position,
    center: Position,
    mass: usize,
    members: Vec<usize>,
    children: Vec<Quad>,
}

impl Quad {
    fn build(points: &[Position], members: Vec<usize>, depth: usize) -> Self {
        let mut min = points[members[0]];
        let mut max = min;
        let mut center = Position::default();
        let mass = members.len();
        for &index in &members {
            let point = points[index];
            min.x = min.x.min(point.x);
            min.y = min.y.min(point.y);
            max.x = max.x.max(point.x);
            max.y = max.y.max(point.y);
            center.add_scaled(point, 1.0 / mass as f64);
        }
        let mut quad = Self {
            min,
            max,
            center,
            mass,
            members,
            children: Vec::new(),
        };
        if mass > 4 && depth < 16 {
            let split_x = (min.x + max.x) / 2.0;
            let split_y = (min.y + max.y) / 2.0;
            let mut quadrants: [Vec<usize>; 4] = Default::default();
            for index in quad.members.drain(..) {
                let point = points[index];
                let bucket = usize::from(point.x > split_x) + 2 * usize::from(point.y > split_y);
                quadrants[bucket].push(index);
            }
            quad.children = quadrants
                .into_iter()
                .filter(|bucket| !bucket.is_empty())
                .map(|bucket| Self::build(points, bucket, depth + 1))
                .collect();
        }
        quad
    }

    fn repel(&self, index: usize, points: &[Position], force: &mut Position) {
        let point = points[index];
        let outside = point.x < self.min.x
            || point.x > self.max.x
            || point.y < self.min.y
            || point.y > self.max.y;
        let width = (self.max.x - self.min.x).max(self.max.y - self.min.y);
        if outside && width < 0.7 * point.offset(self.center).norm() {
            repel(point, self.center, self.mass as f64, force);
        } else {
            for &member in &self.members {
                if member != index {
                    repel(point, points[member], 1.0, force);
                }
            }
            for child in &self.children {
                child.repel(index, points, force);
            }
        }
    }
}
