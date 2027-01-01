//! Reads the widgets of a window into the tree of AccessKit.

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};

use accesskit::{Action, Affine, Live, Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate};
use iced::advanced::widget::operation::{Focusable, Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation};
use iced::{Rectangle, Vector};

use crate::spoken::{Kind, Meaning};

const ROOT: NodeId = NodeId(0);

/// Everything in the window that can be said, focused or pressed.
#[derive(Clone)]
pub struct Page<Message> {
    nodes: Vec<(NodeId, Node)>,
    top: Vec<NodeId>,
    focus: NodeId,
    presses: HashMap<NodeId, Message>,
    places: HashMap<NodeId, usize>,
}

impl<Message> fmt::Debug for Page<Message> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Page")
            .field("nodes", &self.nodes.len())
            .field("focus", &self.focus)
            .finish_non_exhaustive()
    }
}

impl<Message: Clone> Page<Message> {
    /// The message behind a control.
    pub fn press(&self, node: NodeId) -> Option<Message> {
        self.presses.get(&node).cloned()
    }

    /// The place of a node in the order of the keyboard, for [`crate::focus_at`].
    pub fn place(&self, node: NodeId) -> Option<usize> {
        self.places.get(&node).copied()
    }

    /// The whole tree, in the pixels of a screen with `scale`.
    pub fn update(&self, title: &str, scale: f32) -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_label(title);
        root.set_children(self.top.clone());
        root.set_transform(Affine::scale(f64::from(scale)));
        let mut nodes = vec![(ROOT, root)];
        nodes.extend(self.nodes.iter().cloned());
        TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(ROOT)),
            tree_id: TreeId::ROOT,
            focus: self.focus,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Level {
    /// The entry that the widgets here belong to.
    parent: Option<usize>,
    /// Whether the entry already says everything.
    silent: bool,
    shift: Vector,
}

struct Entry {
    id: NodeId,
    node: Node,
    children: Vec<NodeId>,
}

struct Reader<Message> {
    entries: Vec<Entry>,
    top: Vec<NodeId>,
    dialog: Option<NodeId>,
    focus: NodeId,
    presses: HashMap<NodeId, Message>,
    places: HashMap<NodeId, usize>,
    seen: HashMap<u64, u64>,
    focusables: usize,
    level: Level,
    next: Option<Level>,
}

/// Reads the window. Runs like every other operation on widgets.
pub fn read<Message: Clone + Send + 'static>() -> impl Operation<Page<Message>> {
    Reader::<Message> {
        entries: Vec::new(),
        top: Vec::new(),
        dialog: None,
        focus: ROOT,
        presses: HashMap::new(),
        places: HashMap::new(),
        seen: HashMap::new(),
        focusables: 0,
        level: Level::default(),
        next: None,
    }
}

impl<Message> Reader<Message> {
    /// An identity that stays as long as the words do.
    fn name(&mut self, role: Role, words: &str) -> NodeId {
        let mut hasher = DefaultHasher::new();
        (role as u8, words).hash(&mut hasher);
        let same = hasher.finish();
        let turn = self.seen.entry(same).or_default();
        *turn += 1;
        let mut hasher = DefaultHasher::new();
        (same, *turn).hash(&mut hasher);
        NodeId(hasher.finish().max(1))
    }

    fn add(&mut self, id: NodeId, mut node: Node, bounds: Rectangle) -> usize {
        let at = bounds - self.level.shift;
        node.set_bounds(Rect::new(
            at.x.into(),
            at.y.into(),
            (at.x + at.width).into(),
            (at.y + at.height).into(),
        ));
        match self.level.parent {
            Some(parent) => self.entries[parent].children.push(id),
            None => self.top.push(id),
        }
        self.entries.push(Entry {
            id,
            node,
            children: Vec::new(),
        });
        self.entries.len() - 1
    }

    fn mean(&mut self, meaning: &Meaning<Message>, bounds: Rectangle)
    where
        Message: Clone,
    {
        let id = self.name(meaning.role, &meaning.label);
        let mut node = Node::new(meaning.role);
        node.set_label(meaning.label.as_str());
        if let Some(value) = &meaning.value {
            node.set_value(value.as_str());
        }
        if let Some(chosen) = meaning.chosen {
            node.set_selected(chosen);
        }
        if let Some(press) = &meaning.press {
            node.add_action(Action::Click);
            self.presses.insert(id, press.clone());
        }
        if meaning.kind != Kind::Region {
            node.add_action(Action::Focus);
        }
        match meaning.role {
            Role::AlertDialog => {
                node.set_modal();
                self.dialog = Some(id);
            }
            Role::Log | Role::Status => node.set_live(Live::Polite),
            _ => {}
        }
        let entry = self.add(id, node, bounds);
        self.next = Some(Level {
            parent: Some(entry),
            silent: meaning.kind != Kind::Region,
            shift: self.level.shift,
        });
    }

    /// The entries below `id`, itself included.
    fn below(&self, id: NodeId) -> Vec<NodeId> {
        let children: HashMap<NodeId, &[NodeId]> = self
            .entries
            .iter()
            .map(|entry| (entry.id, entry.children.as_slice()))
            .collect();
        let mut kept = vec![id];
        let mut at = 0;
        while at < kept.len() {
            kept.extend_from_slice(children.get(&kept[at]).copied().unwrap_or_default());
            at += 1;
        }
        kept
    }
}

impl<Message: Clone + Send + 'static> Operation<Page<Message>> for Reader<Message> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Page<Message>>)) {
        let level = self.next.take().unwrap_or(self.level);
        let before = std::mem::replace(&mut self.level, level);
        operate(self);
        self.level = before;
        self.next = None;
    }

    fn container(&mut self, _: Option<&Id>, _: Rectangle) {
        self.next = None;
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.next = Some(Level {
            shift: self.level.shift + translation,
            ..self.level
        });
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        let place = self.focusables;
        self.focusables += 1;
        let owner = match self.next {
            Some(next) if next.silent => next.parent,
            _ if self.level.silent => self.level.parent,
            _ => None,
        };
        let Some(id) = owner.map(|entry| self.entries[entry].id) else {
            return;
        };
        self.places.insert(id, place);
        if state.is_focused() {
            self.focus = id;
        }
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
        if self.level.silent || text.trim().is_empty() {
            return;
        }
        let id = self.name(Role::Label, text);
        let mut node = Node::new(Role::Label);
        node.set_value(text);
        self.add(id, node, bounds);
    }

    fn custom(&mut self, _: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
        if self.level.silent {
            return;
        }
        if let Some(meaning) = state.downcast_ref::<Meaning<Message>>() {
            self.mean(meaning, bounds);
        }
    }

    fn finish(&self) -> Outcome<Page<Message>> {
        let kept = self.dialog.map(|dialog| self.below(dialog));
        let shows = |id: &NodeId| kept.as_ref().is_none_or(|kept| kept.contains(id));
        let nodes = self
            .entries
            .iter()
            .filter(|entry| shows(&entry.id))
            .map(|entry| {
                let mut node = entry.node.clone();
                node.set_children(entry.children.clone());
                (entry.id, node)
            })
            .collect();
        Outcome::Some(Page {
            nodes,
            top: self.dialog.map_or_else(|| self.top.clone(), |id| vec![id]),
            focus: match self.dialog {
                Some(dialog) if !shows(&self.focus) => dialog,
                _ => self.focus,
            },
            presses: self.presses.clone(),
            places: self.places.clone(),
        })
    }
}
