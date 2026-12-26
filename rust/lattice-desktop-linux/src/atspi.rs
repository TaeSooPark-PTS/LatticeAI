//! Controls as the accessibility bus of Linux describes them.
//!
//! All of it happens on one thread, so a program that stops answering never
//! blocks anything else.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lattice_control_core::coords::PixelRect;
use lattice_control_core::port::TextSinkFacts;
use lattice_harness_api::computer::{
    DisplayInfo, InspectRequest, LogicalRect, UiElement, UiInspector, UiSnapshot,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use tokio::runtime::Runtime;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type};
use zbus::{connection, Connection};

use crate::bus::{self, all, failed};
use crate::fit::Fit;
use crate::process;
use crate::roles::{self, Traits};
use crate::worker::Worker;

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ACTION: &str = "org.a11y.atspi.Action";
const COMPONENT: &str = "org.a11y.atspi.Component";
const EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
const TEXT: &str = "org.a11y.atspi.Text";
const VALUE: &str = "org.a11y.atspi.Value";
const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const NOTHING: &str = "/org/a11y/atspi/null";

/// Places counted from the corner of the screen, or from that of the window.
const SCREEN: u32 = 0;
const WINDOW: u32 = 1;
const VALUE_CHARS: i32 = 512;
const AT_ONCE: usize = 64;
const SEARCHED: usize = 4_000;
const MAX_POPUPS: usize = 8;
const WALK: Duration = Duration::from_secs(2);
const LIMIT: Duration = Duration::from_secs(5);

/// An object of a program on the accessibility bus.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Node {
    owner: String,
    path: OwnedObjectPath,
}

/// The window to read, as the display server knows it.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub(crate) pid: u32,
    pub(crate) title: String,
    /// Where the window can lie, with and without its decoration.
    pub(crate) bounds: Vec<PixelRect>,
    pub(crate) displays: Vec<DisplayInfo>,
}

/// Finds the window of an application, or the one in front.
pub(crate) type Finder = Arc<dyn Fn(Option<&str>) -> HarnessResult<Place> + Send + Sync>;

/// A window as its program describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Framed {
    /// Stays the same as long as the window lives.
    pub(crate) key: (String, String),
    pub(crate) pid: u32,
    pub(crate) title: String,
    pub(crate) size: (u32, u32),
    pub(crate) active: bool,
}

/// Lists windows where no display server tells about them.
pub(crate) struct Windows(Worker<(Runtime, Tree)>);

impl Windows {
    pub(crate) fn open() -> HarnessResult<Self> {
        Worker::start("lattice-windows", || {
            let runtime = bus::runtime()?;
            let tree = runtime.block_on(Tree::open())?;
            Ok((runtime, tree))
        })
        .map(Self)
    }

    pub(crate) fn shown(&self) -> HarnessResult<Vec<Framed>> {
        self.0
            .run(LIMIT, |(runtime, tree)| Ok(runtime.block_on(tree.frames())))
    }
}

struct Automation {
    runtime: Runtime,
    tree: Tree,
    find: Finder,
    elements: HashMap<String, Known>,
}

#[derive(Clone)]
struct Known {
    node: Node,
    traits: Traits,
}

/// The accessibility bus, which is another one than the bus of the session.
#[derive(Clone)]
struct Tree {
    bus: Connection,
}

/// One element with everything that a snapshot tells about it.
struct Described {
    known: Known,
    children: Vec<Node>,
    element: UiElement,
    place: Option<PixelRect>,
}

impl Tree {
    async fn open() -> HarnessResult<Self> {
        let session = bus::session().await?;
        let unavailable = failed("find the accessibility bus");
        let address: String = session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            )
            .await
            .and_then(|reply| reply.body().deserialize())
            .map_err(&unavailable)?;
        let bus = connection::Builder::address(address.as_str())
            .map_err(&unavailable)?
            .method_timeout(bus::ANSWER)
            .build()
            .await
            .map_err(&unavailable)?;
        Ok(Self { bus })
    }

    async fn ask<B, T>(&self, node: &Node, interface: &str, method: &str, body: &B) -> Option<T>
    where
        B: serde::Serialize + DynamicType,
        T: serde::de::DeserializeOwned + Type,
    {
        self.bus
            .call_method(
                Some(node.owner.as_str()),
                &node.path,
                Some(interface),
                method,
                body,
            )
            .await
            .ok()?
            .body()
            .deserialize()
            .ok()
    }

    async fn property<T: TryFrom<OwnedValue>>(
        &self,
        node: &Node,
        interface: &str,
        name: &str,
    ) -> Option<T> {
        let value: OwnedValue = self
            .ask(
                node,
                "org.freedesktop.DBus.Properties",
                "Get",
                &(interface, name),
            )
            .await?;
        T::try_from(value).ok()
    }

    async fn children(&self, node: &Node) -> Vec<Node> {
        let children: Vec<(String, OwnedObjectPath)> = self
            .ask(node, ACCESSIBLE, "GetChildren", &())
            .await
            .unwrap_or_default();
        children
            .into_iter()
            .filter(|(owner, path)| !owner.is_empty() && path.as_str() != NOTHING)
            .map(|(owner, path)| Node { owner, path })
            .collect()
    }

    async fn states(&self, node: &Node) -> u64 {
        let words: Vec<u32> = self
            .ask(node, ACCESSIBLE, "GetState", &())
            .await
            .unwrap_or_default();
        words
            .iter()
            .take(2)
            .rev()
            .fold(0, |all, word| all << 32 | u64::from(*word))
    }

    /// The states of many elements, asked for a few at a time.
    async fn all_states(&self, nodes: &[Node]) -> Vec<u64> {
        let mut found = Vec::with_capacity(nodes.len());
        for part in nodes.chunks(AT_ONCE) {
            found.extend(all(part.iter().map(|node| self.states(node))).await);
        }
        found
    }

    async fn name(&self, node: &Node) -> String {
        self.property(node, ACCESSIBLE, "Name")
            .await
            .unwrap_or_default()
    }

    async fn pid_of(&self, owner: &str) -> Option<u32> {
        self.bus
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetConnectionUnixProcessID",
                &owner,
            )
            .await
            .ok()?
            .body()
            .deserialize()
            .ok()
    }

    /// The programs on the bus with the process behind each.
    async fn programs(&self) -> Vec<(Node, u32)> {
        let Ok(path) = OwnedObjectPath::try_from(ROOT) else {
            return Vec::new();
        };
        let desktop = Node {
            owner: REGISTRY.into(),
            path,
        };
        let programs = self.children(&desktop).await;
        let pids = all(programs.iter().map(|program| self.pid_of(&program.owner))).await;
        programs
            .into_iter()
            .zip(pids)
            .filter_map(|(program, pid)| Some((program, pid?)))
            .collect()
    }

    /// The windows that any program shows, as the programs describe them.
    async fn frames(&self) -> Vec<Framed> {
        let programs = self.programs().await;
        let children = all(programs.iter().map(|(program, _)| self.children(program))).await;
        let windows: Vec<(Node, u32)> = children
            .into_iter()
            .zip(&programs)
            .flat_map(|(nodes, (_, pid))| nodes.into_iter().map(|node| (node, *pid)))
            .collect();
        let nodes: Vec<Node> = windows.iter().map(|(node, _)| node.clone()).collect();
        let states = self.all_states(&nodes).await;
        let shown = windows
            .into_iter()
            .zip(states)
            .filter(|(_, states)| is(*states, roles::SHOWING));
        all(shown.map(|((node, pid), states)| async move {
            let (title, place) = tokio::join!(self.name(&node), self.place(&node, WINDOW));
            place.map(|place| Framed {
                key: (node.owner, node.path.to_string()),
                pid,
                title,
                size: (place.width, place.height),
                active: is(states, roles::ACTIVE),
            })
        }))
        .await
        .into_iter()
        .flatten()
        .collect()
    }

    /// The windows that the program of `pid` shows, with their states.
    async fn windows(&self, pid: u32) -> HarnessResult<Vec<(Node, u64)>> {
        let mut found = Vec::new();
        for (program, owner) in self.programs().await {
            if process::is_same_program(pid, owner) {
                found.extend(self.children(&program).await);
            }
        }
        if found.is_empty() {
            return Err(HarnessError::unsupported(format!(
                "{} without accessibility; it has to be started while assistive technologies are on",
                process::app_id(pid)
            )));
        }
        let states = self.all_states(&found).await;
        Ok(found
            .into_iter()
            .zip(states)
            .filter(|(_, states)| is(*states, roles::SHOWING))
            .collect())
    }

    /// The window that `title` names, and what else the program shows.
    async fn main_window(&self, pid: u32, title: &str) -> HarnessResult<(Node, Vec<Node>)> {
        let windows = self.windows(pid).await?;
        let names = all(windows.iter().map(|(node, _)| self.name(node))).await;
        let named = |index: &usize| !title.is_empty() && names[*index] == title;
        let active = |index: &usize| is(windows[*index].1, roles::ACTIVE);
        let indexes = || 0..windows.len();
        let main = indexes()
            .find(|index| active(index) && named(index))
            .or_else(|| indexes().find(named))
            .or_else(|| indexes().find(active))
            .or_else(|| indexes().next())
            .ok_or_else(|| {
                HarnessError::not_found(format!("a visible window of {}", process::app_id(pid)))
            })?;
        let others = indexes()
            .filter(|index| *index != main && !active(index))
            .map(|index| windows[index].0.clone())
            .take(MAX_POPUPS)
            .collect();
        Ok((windows[main].0.clone(), others))
    }

    async fn traits(&self, node: &Node, states: u64) -> Traits {
        let role = self.ask(node, ACCESSIBLE, "GetRole", &());
        let interfaces = self.ask(node, ACCESSIBLE, "GetInterfaces", &());
        let (role, interfaces): (Option<u32>, Option<Vec<String>>) = tokio::join!(role, interfaces);
        let interfaces = interfaces.unwrap_or_default();
        let has = |name: &str| interfaces.iter().any(|own| own == name);
        let mut traits = Traits {
            role,
            states,
            actions: Vec::new(),
            web_role: String::new(),
            has_text: has(TEXT),
            takes_text: has(EDITABLE_TEXT) && is(states, roles::EDITABLE),
            has_number: has(VALUE),
        };
        if has(ACTION) {
            let actions: Vec<(String, String, String)> = self
                .ask(node, ACTION, "GetActions", &())
                .await
                .unwrap_or_default();
            traits.actions = actions.into_iter().map(|(name, _, _)| name).collect();
        }
        if traits.may_have_web_role() {
            let words: HashMap<String, String> = self
                .ask(node, ACCESSIBLE, "GetAttributes", &())
                .await
                .unwrap_or_default();
            traits.web_role = words.get("xml-roles").cloned().unwrap_or_default();
        }
        traits
    }

    async fn text(&self, node: &Node, from: i32, to: i32) -> Option<String> {
        self.ask(node, TEXT, "GetText", &(from, to)).await
    }

    async fn value_of(&self, node: &Node, traits: &Traits) -> Option<String> {
        if traits.is_secure() {
            return None;
        }
        if let Some(on) = traits.switched() {
            return Some(i32::from(on).to_string());
        }
        if traits.has_text {
            let text = self.text(node, 0, VALUE_CHARS).await?;
            let shown = !text.is_empty() || traits.takes_text;
            return shown.then(|| text.chars().take(VALUE_CHARS as usize).collect());
        }
        if traits.has_number {
            let number: f64 = self.property(node, VALUE, "CurrentValue").await?;
            return Some(number.to_string());
        }
        None
    }

    async fn place(&self, node: &Node, counted: u32) -> Option<PixelRect> {
        let ((x, y, width, height),): ((i32, i32, i32, i32),) =
            self.ask(node, COMPONENT, "GetExtents", &counted).await?;
        Some(PixelRect {
            x: i64::from(x),
            y: i64::from(y),
            width: u32::try_from(width).ok().filter(|size| *size > 0)?,
            height: u32::try_from(height).ok().filter(|size| *size > 0)?,
        })
    }

    /// How the program of a window counts places. One that cannot know where
    /// its window stands puts everything into the corner of the screen.
    async fn counted(&self, window: &Node) -> u32 {
        match self.place(window, SCREEN).await {
            Some(place) if (place.x, place.y) != (0, 0) => SCREEN,
            _ => WINDOW,
        }
    }

    async fn describe(&self, node: Node, states: u64, counted: u32) -> Described {
        let description = self.property::<String>(&node, ACCESSIBLE, "Description");
        let (traits, name, description, place, children) = tokio::join!(
            self.traits(&node, states),
            self.name(&node),
            description,
            self.place(&node, counted),
            self.children(&node)
        );
        let value = self.value_of(&node, &traits).await;
        let element = UiElement {
            id: String::new(),
            role: traits.role().to_string(),
            label: if name.is_empty() {
                description.unwrap_or_default()
            } else {
                name
            },
            value,
            frame: NOWHERE,
            enabled: is(states, roles::ENABLED) || is(states, roles::SENSITIVE),
            focused: is(states, roles::FOCUSED),
            secure: traits.is_secure(),
            actions: traits.offered(),
            children: Vec::new(),
        };
        Described {
            place,
            children: if traits.is(roles::MANAGES_DESCENDANTS) {
                Vec::new()
            } else {
                children
            },
            known: Known { node, traits },
            element,
        }
    }

    /// Reads a window level by level, so that programs get many questions at
    /// once and the answers take a few round trips only.
    async fn walk(&self, root: Node, popups: Vec<Node>, request: &InspectRequest) -> Walk {
        let limit = request.max_elements.max(1);
        let deadline = Instant::now() + WALK;
        let mut out = Walk::default();
        let counted = self.counted(&root).await;
        let mut level = vec![("0".to_string(), root)];
        let mut popups = Some(popups);
        let mut depth = 0;
        while !level.is_empty() {
            let nodes: Vec<Node> = level.iter().map(|(_, node)| node.clone()).collect();
            let states = self.all_states(&nodes).await;
            let mut shown: Vec<(String, Node, u64)> = level
                .into_iter()
                .zip(states)
                .filter(|((id, _), states)| id == "0" || is(*states, roles::SHOWING))
                .map(|((id, node), states)| (id, node, states))
                .collect();
            let room = limit - out.found.len();
            if shown.len() > room {
                shown.truncate(room);
                out.truncated = true;
            }
            level = Vec::new();
            for part in shown.chunks(AT_ONCE) {
                if Instant::now() >= deadline {
                    out.truncated = true;
                    return out;
                }
                let part = all(part
                    .iter()
                    .map(|(_, node, states)| self.describe(node.clone(), *states, counted)))
                .await
                .into_iter()
                .zip(part);
                for (mut described, (id, _, _)) in part {
                    described
                        .children
                        .extend(popups.take().into_iter().flatten());
                    described.element.id.clone_from(id);
                    let kids = std::mem::take(&mut described.children);
                    if depth < request.max_depth {
                        level.extend(
                            kids.into_iter()
                                .enumerate()
                                .map(|(index, kid)| (format!("{id}.{index}"), kid)),
                        );
                    } else if !kids.is_empty() {
                        out.truncated = true;
                    }
                    out.found.push(described);
                }
            }
            depth += 1;
        }
        out
    }

    /// The element that has the focus in the window in front.
    async fn focused(&self, pid: u32, title: &str) -> Option<Known> {
        let (root, popups) = self.main_window(pid, title).await.ok()?;
        let deadline = Instant::now() + WALK;
        let mut level: Vec<Node> = [root].into_iter().chain(popups).collect();
        let mut searched = 0;
        let mut seen = HashSet::new();
        let mut found = None;
        while !level.is_empty() && searched < SEARCHED && Instant::now() < deadline {
            searched += level.len();
            let states = self.all_states(&level).await;
            let shown: Vec<(Node, u64)> = level
                .into_iter()
                .zip(states)
                .filter(|(node, states)| is(*states, roles::SHOWING) && seen.insert(node.clone()))
                .collect();
            if let Some((node, states)) =
                shown.iter().find(|(_, states)| is(*states, roles::FOCUSED))
            {
                found = Some((node.clone(), *states));
            }
            level = Vec::new();
            for part in shown.chunks(AT_ONCE) {
                let open = part
                    .iter()
                    .filter(|(_, states)| !is(*states, roles::MANAGES_DESCENDANTS));
                level.extend(
                    all(open.map(|(node, _)| self.children(node)))
                        .await
                        .into_iter()
                        .flatten(),
                );
            }
        }
        let (node, states) = found?;
        let traits = self.traits(&node, states).await;
        Some(Known { node, traits })
    }

    async fn length(&self, node: &Node) -> Option<i32> {
        self.property(node, TEXT, "CharacterCount").await
    }

    /// Fills the focused field in one step. `false` means that it has to be
    /// typed instead.
    async fn fill(&self, place: &Place, text: &str) -> HarnessResult<bool> {
        let refused = |reason| HarnessError::denied("input", reason);
        let field = self.focused(place.pid, &place.title).await.ok_or_else(|| {
            refused("the application does not tell which field of its window has the focus")
        })?;
        if field.traits.is_secure() {
            return Err(refused("the focused field takes a password"));
        }
        let needs_keys = text.contains(['\t', '\n', '\r']) && !field.traits.is(roles::MULTI_LINE);
        if needs_keys || !field.traits.takes_text || self.length(&field.node).await != Some(0) {
            return Ok(false);
        }
        let done: Option<bool> = self
            .ask(&field.node, EDITABLE_TEXT, "SetTextContents", &text)
            .await;
        let after = match self.length(&field.node).await {
            Some(length) => self.text(&field.node, 0, length).await,
            None => None,
        };
        match after {
            Some(after) if same_lines(&after) == same_lines(text) => Ok(true),
            Some(after) if after.is_empty() => Ok(false),
            None if done == Some(false) => Ok(false),
            _ => Err(HarnessError::tool(
                "input_inject",
                "the field shows another text than the one it was given",
                false,
            )),
        }
    }

    /// Makes sure that no input method turned the typed letters into others.
    async fn check_typed(&self, place: &Place, text: &str) -> HarnessResult<()> {
        let Some(field) = self.focused(place.pid, &place.title).await else {
            return Ok(());
        };
        if field.traits.is_secure() || !field.traits.has_text {
            return Ok(());
        }
        let caret: Option<i32> = self.property(&field.node, TEXT, "CaretOffset").await;
        let length = i32::try_from(text.chars().count()).unwrap_or(i32::MAX);
        let shown = match caret {
            Some(caret) => {
                self.text(&field.node, caret.saturating_sub(length).max(0), caret)
                    .await
            }
            None => None,
        };
        if shown.is_some_and(|shown| roles::was_turned(text, &shown)) {
            return Err(HarnessError::tool(
                "input_inject",
                "an input method turned the text into other letters; switch it to Latin first",
                false,
            ));
        }
        Ok(())
    }

    async fn perform(&self, known: &Known, id: &str, action: &str) -> HarnessResult<()> {
        let pid = self
            .pid_of(&known.node.owner)
            .await
            .ok_or_else(|| HarnessError::not_found(format!("the program of element {id}")))?;
        process::check_rights(pid)?;
        let states = self.states(&known.node).await;
        let index = self
            .traits(&known.node, states)
            .await
            .index_of(action)
            .and_then(|index| i32::try_from(index).ok())
            .ok_or_else(|| HarnessError::unsupported(format!("{action} on element {id}")))?;
        let done: Option<bool> = self.ask(&known.node, ACTION, "DoAction", &index).await;
        if done == Some(true) {
            return Ok(());
        }
        Err(HarnessError::tool(
            "ax_action",
            format!("{action} on {id} failed"),
            false,
        ))
    }
}

const NOWHERE: LogicalRect = LogicalRect {
    x: 0.0,
    y: 0.0,
    width: 0.0,
    height: 0.0,
};

fn is(states: u64, state: u32) -> bool {
    states & (1 << state) != 0
}

fn same_lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

#[derive(Default)]
struct Walk {
    found: Vec<Described>,
    truncated: bool,
}

/// Compares ids such as `0.2.10` by their numbers, which is the order in which
/// a person reads the tree.
fn order(id: &str) -> Vec<usize> {
    id.split('.').filter_map(|part| part.parse().ok()).collect()
}

fn parent(id: &str) -> Option<&str> {
    id.rsplit_once('.').map(|(parent, _)| parent)
}

impl Automation {
    fn start(find: Finder) -> HarnessResult<Self> {
        let runtime = bus::runtime()?;
        let tree = runtime.block_on(Tree::open())?;
        Ok(Self {
            runtime,
            tree,
            find,
            elements: HashMap::new(),
        })
    }

    fn inspect(&mut self, request: &InspectRequest) -> HarnessResult<UiSnapshot> {
        let place = (self.find)(request.app_bundle_id.as_deref())?;
        let tree = self.tree.clone();
        let mut walk = self.runtime.block_on(async {
            let (root, popups) = tree.main_window(place.pid, &place.title).await?;
            HarnessResult::Ok(tree.walk(root, popups, request).await)
        })?;
        walk.found
            .sort_by_cached_key(|described| order(&described.element.id));
        let window = walk.found.first().and_then(|root| root.place);
        let fit = Fit::between(window, &place.bounds);
        self.elements.clear();
        let mut elements: Vec<UiElement> = Vec::new();
        for described in walk.found {
            let mut element = described.element;
            if let Some(place) = described.place.and_then(|place| fit.apply(place)) {
                element.frame = place;
            }
            self.elements.insert(element.id.clone(), described.known);
            if request.roles.is_empty() || request.roles.contains(&element.role) {
                elements.push(element);
            }
        }
        link(&mut elements);
        let display = display_of(&elements, &place.displays)?;
        let app = process::app_id(place.pid);
        Ok(UiSnapshot {
            app_name: process::program_name(place.pid).unwrap_or_else(|| app.clone()),
            app_bundle_id: app,
            window_title: place.title,
            elements,
            display,
            captured_ms: now_ms(),
            truncated: walk.truncated,
        })
    }

    fn describe_focused(&self) -> HarnessResult<Option<UiElement>> {
        let place = (self.find)(None)?;
        let tree = &self.tree;
        self.runtime.block_on(async {
            let Some(focused) = tree.focused(place.pid, &place.title).await else {
                return Ok(None);
            };
            let (root, _) = tree.main_window(place.pid, &place.title).await?;
            let states = focused.traits.states;
            let counted = tree.counted(&root).await;
            let window = tree.place(&root, counted).await;
            let described = tree.describe(focused.node.clone(), states, counted).await;
            let id = self
                .elements
                .iter()
                .find(|(_, known)| known.node == focused.node)
                .map_or_else(|| "focused".to_string(), |(id, _)| id.clone());
            let fit = Fit::between(window, &place.bounds);
            Ok(Some(UiElement {
                id,
                frame: described
                    .place
                    .and_then(|place| fit.apply(place))
                    .unwrap_or(NOWHERE),
                ..described.element
            }))
        })
    }

    fn known(&self, id: &str) -> HarnessResult<&Known> {
        self.elements.get(id).ok_or_else(|| {
            HarnessError::not_found(format!("element {id} in the latest UI snapshot"))
        })
    }

    fn is_inside_page(&self, id: &str) -> bool {
        let mut current = id;
        while let Some(above) = parent(current) {
            if self
                .elements
                .get(above)
                .is_none_or(|known| known.traits.is_page())
            {
                return true;
            }
            current = above;
        }
        false
    }

    fn text_facts(&self, id: &str) -> HarnessResult<TextSinkFacts> {
        let known = self.known(id)?;
        let traits = &known.traits;
        let readable = !traits.is_secure()
            && traits.has_text
            && self
                .runtime
                .block_on(self.tree.text(&known.node, 0, 1))
                .is_some();
        Ok(TextSinkFacts {
            value_settable: traits.takes_text,
            readback_matches: readable,
            submits_while_typing: traits.is_search() && self.is_inside_page(id),
        })
    }

    /// The window in front, if it still belongs to `pid`.
    fn place_of(&self, pid: u32) -> HarnessResult<Place> {
        (self.find)(None).and_then(|place| {
            if place.pid == pid {
                Ok(place)
            } else {
                Err(HarnessError::denied(
                    "input",
                    "another window came to the front",
                ))
            }
        })
    }
}

/// Fills in the children that are part of the list.
fn link(elements: &mut [UiElement]) {
    let mut below: HashMap<String, Vec<String>> = HashMap::new();
    for element in elements.iter() {
        if let Some(parent) = parent(&element.id) {
            below
                .entry(parent.to_string())
                .or_default()
                .push(element.id.clone());
        }
    }
    for element in elements {
        element.children = below.remove(&element.id).unwrap_or_default();
    }
}

fn display_of(elements: &[UiElement], displays: &[DisplayInfo]) -> HarnessResult<DisplayInfo> {
    elements
        .first()
        .and_then(|window| {
            displays
                .iter()
                .find(|display| display.contains(window.frame.center()))
        })
        .or(displays.first())
        .copied()
        .ok_or_else(|| HarnessError::backend("a11y", "no monitor found", true))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// The controls of the latest snapshot, by their ids.
pub struct ElementCache {
    worker: Worker<Automation>,
}

impl ElementCache {
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Automation) -> HarnessResult<T> + Send + 'static,
    ) -> HarnessResult<T> {
        self.worker.run(LIMIT, job)
    }

    /// What the field says about taking text.
    pub fn text_facts(&self, element_id: &str) -> HarnessResult<TextSinkFacts> {
        let id = element_id.to_string();
        self.run(move |automation| automation.text_facts(&id))
    }

    pub fn perform(&self, element_id: &str, action: &str) -> HarnessResult<()> {
        let (id, action) = (element_id.to_string(), action.to_string());
        self.run(move |automation| {
            let known = automation.known(&id)?.clone();
            let tree = automation.tree.clone();
            automation
                .runtime
                .block_on(tree.perform(&known, &id, &action))
        })
    }

    pub(crate) fn fill_focused(&self, pid: u32, text: &str) -> HarnessResult<bool> {
        let text = text.to_string();
        self.run(move |automation| {
            let place = automation.place_of(pid)?;
            automation
                .runtime
                .block_on(automation.tree.fill(&place, &text))
        })
    }

    pub(crate) fn check_typed(&self, pid: u32, text: &str) -> HarnessResult<()> {
        if text.contains(['\t', '\n', '\r']) {
            return Ok(());
        }
        let text = text.to_string();
        self.run(move |automation| {
            let place = automation.place_of(pid)?;
            automation
                .runtime
                .block_on(automation.tree.check_typed(&place, &text))
        })
    }
}

/// Reads the controls of the application in front.
#[derive(Clone)]
pub struct AtspiInspector {
    cache: Arc<ElementCache>,
}

impl AtspiInspector {
    pub(crate) fn with(find: Finder) -> HarnessResult<Self> {
        Ok(Self {
            cache: Arc::new(ElementCache {
                worker: Worker::start("lattice-atspi", move || Automation::start(find))?,
            }),
        })
    }

    pub fn cache(&self) -> Arc<ElementCache> {
        self.cache.clone()
    }
}

fn join_error(error: tokio::task::JoinError) -> HarnessError {
    HarnessError::internal(format!("accessibility task failed: {error}"))
}

impl UiInspector for AtspiInspector {
    fn inspect<'a>(&'a self, request: InspectRequest) -> BoxFuture<'a, HarnessResult<UiSnapshot>> {
        let cache = self.cache.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                cache.run(move |automation| automation.inspect(&request))
            })
            .await
            .map_err(join_error)?
        })
    }

    fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>> {
        let cache = self.cache.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                cache.run(|automation| automation.describe_focused())
            })
            .await
            .map_err(join_error)?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_read_as_numbers_and_know_their_parent() {
        let mut ids = ["0.10", "0", "0.2.1", "0.2"];
        ids.sort_by_key(|id| order(id));
        assert_eq!(ids, ["0", "0.2", "0.2.1", "0.10"]);
        assert_eq!(parent("0.2.1"), Some("0.2"));
        assert_eq!(parent("0"), None);
    }
}
