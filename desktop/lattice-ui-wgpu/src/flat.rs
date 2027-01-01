//! The same nodes as plain circles, for a computer without a usable GPU.

use iced::advanced::renderer::{Quad, Renderer};
use iced::{border, Color, Point, Rectangle, Size};

use crate::camera::{focal, Camera};
use crate::scene::Scene;

/// How many nodes a processor draws without making the window slow.
pub(crate) const MOST: usize = 2_000;
const LEAST: f32 = 1.0;

struct Spot {
    far: f32,
    circle: Rectangle,
    colour: Color,
}

/// An even choice of the nodes that are in the picture, the farthest first.
fn spots(scene: &Scene, camera: Camera, bounds: Rectangle) -> Vec<Spot> {
    let half = Size::new(bounds.width / 2.0, bounds.height / 2.0);
    let every = scene.nodes.len().div_ceil(MOST).max(1);
    let mut spots: Vec<Spot> = (scene.nodes.iter().step_by(every))
        .filter_map(|node| {
            let seen = camera.see(node.position, bounds.width / bounds.height)?;
            let radius = (node.radius * focal() * half.height / seen.far).max(LEAST);
            let middle = Point::new(
                bounds.x + half.width * (1.0 + seen.x),
                bounds.y + half.height * (1.0 - seen.y),
            );
            let circle = Rectangle::new(
                Point::new(middle.x - radius, middle.y - radius),
                Size::new(2.0 * radius, 2.0 * radius),
            );
            let [red, green, blue] = node.colour;
            circle.is_within(&bounds).then(|| Spot {
                far: seen.far,
                circle,
                colour: Color::from_rgb8(red, green, blue),
            })
        })
        .collect();
    spots.sort_by(|a, b| b.far.total_cmp(&a.far));
    spots
}

pub(crate) fn draw(renderer: &mut impl Renderer, scene: &Scene, camera: Camera, bounds: Rectangle) {
    if bounds.width < 1.0 || bounds.height < 1.0 {
        return;
    }
    for spot in spots(scene, camera, bounds) {
        renderer.fill_quad(
            Quad {
                bounds: spot.circle,
                border: border::rounded(spot.circle.width / 2.0),
                ..Quad::default()
            },
            spot.colour,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Model;

    #[test]
    fn a_processor_gets_a_share_that_it_can_draw() {
        let bounds = Rectangle::new(Point::new(200.0, 52.0), Size::new(900.0, 700.0));
        let scene = Scene::sample(50_000, Model::default());
        let spots = spots(&scene, Camera::default(), bounds);
        assert!(spots.len() > MOST / 2 && spots.len() <= MOST);
        assert!(spots.iter().all(|spot| spot.circle.is_within(&bounds)));
        assert!(spots.windows(2).all(|pair| pair[0].far >= pair[1].far));
    }
}
