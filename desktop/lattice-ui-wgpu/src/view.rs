//! The widget. Dragging turns the scene and the wheel comes closer.

use std::sync::Arc;

use iced::advanced::widget::{tree, Tree};
use iced::advanced::{layout, mouse, renderer, Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Fill, Length, Point, Rectangle, Size};
use iced_wgpu::primitive::Renderer as _;

use crate::camera::Camera;
use crate::flat;
use crate::gpu::Picture;
use crate::scene::Scene;

const TURN: f32 = 0.006;
const LINE: f32 = 40.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Painter {
    Gpu,
    Processor,
}

struct Graph {
    scene: Arc<Scene>,
    painter: Painter,
    yaw: f32,
}

#[derive(Debug, Default)]
struct Hand {
    camera: Camera,
    held: Option<Point>,
}

/// Shows a scene, turned by `yaw` beyond what the person did.
pub fn graph<'a, Message: 'a>(
    scene: Arc<Scene>,
    painter: Painter,
    yaw: f32,
) -> Element<'a, Message> {
    Element::new(Graph {
        scene,
        painter,
        yaw,
    })
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Graph {
    fn size(&self) -> Size<Length> {
        Size::new(Fill, Fill)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Hand>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Hand::default())
    }

    fn layout(
        &mut self,
        _: &mut Tree,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Fill, Fill)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let camera = tree
            .state
            .downcast_ref::<Hand>()
            .camera
            .turned(self.yaw, 0.0);
        match self.painter {
            Painter::Gpu => renderer.draw_primitive(
                bounds,
                Picture {
                    scene: Arc::clone(&self.scene),
                    camera,
                },
            ),
            Painter::Processor => flat::draw(renderer, &self.scene, camera, bounds),
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let hand = tree.state.downcast_mut::<Hand>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                hand.held = cursor.position_over(layout.bounds());
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => hand.held = None,
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let Some(from) = hand.held.replace(*position) else {
                    hand.held = None;
                    return;
                };
                let moved = *position - from;
                hand.camera = hand.camera.turned(-moved.x * TURN, moved.y * TURN);
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.is_over(layout.bounds()) =>
            {
                let steps = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / LINE,
                };
                hand.camera = hand.camera.nearer(steps);
                shell.capture_event();
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &iced::Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<Hand>().held.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }
}
