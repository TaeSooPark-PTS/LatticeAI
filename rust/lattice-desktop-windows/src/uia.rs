//! Controls as UI Automation describes them.
//!
//! All of it happens on one thread of the multithreaded apartment, so a
//! program that stops answering never blocks anything else.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lattice_control_core::port::TextSinkFacts;
use lattice_harness_api::computer::{
    DisplayInfo, InspectRequest, LogicalRect, UiElement, UiInspector, UiSnapshot,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use windows::core::BSTR;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;

use crate::display::{self, PerMonitor};
use crate::geometry::{self, Monitor};
use crate::process;
use crate::roles::{self, Traits};
use crate::win::{failed, handle, pixels};
use crate::window::{self, Placed};
use crate::worker::Worker;

const VALUE_CHARS: usize = 512;
const MAX_ANCESTORS: usize = 64;
const MAX_POPUPS: usize = 8;
const ANSWER_MS: u32 = 1_000;
const WALK: Duration = Duration::from_secs(2);
const LIMIT: Duration = Duration::from_secs(5);

const PROPERTIES: [UIA_PROPERTY_ID; 18] = [
    UIA_ControlTypePropertyId,
    UIA_NamePropertyId,
    UIA_HelpTextPropertyId,
    UIA_AriaRolePropertyId,
    UIA_BoundingRectanglePropertyId,
    UIA_IsEnabledPropertyId,
    UIA_HasKeyboardFocusPropertyId,
    UIA_IsPasswordPropertyId,
    UIA_ProcessIdPropertyId,
    UIA_IsInvokePatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId,
    UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_IsScrollItemPatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId,
    UIA_ToggleToggleStatePropertyId,
    UIA_SelectionItemIsSelectedPropertyId,
    UIA_RangeValueValuePropertyId,
];

struct Automation {
    client: IUIAutomation2,
    request: IUIAutomationCacheRequest,
    controls: IUIAutomationCondition,
    elements: HashMap<String, IUIAutomationElement>,
    _aware: PerMonitor,
}

impl Automation {
    fn start() -> HarnessResult<Self> {
        let unavailable = failed("start UI Automation");
        let aware = PerMonitor::enter()?;
        // SAFETY: The thread belongs to this worker alone and joins the multithreaded apartment for its whole life; every later call uses objects made here.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(&unavailable)?;
            let client: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .map_err(&unavailable)?;
            let _ = client.SetConnectionTimeout(ANSWER_MS);
            let _ = client.SetTransactionTimeout(ANSWER_MS);
            let request = client.CreateCacheRequest().map_err(&unavailable)?;
            for property in PROPERTIES {
                request.AddProperty(property).map_err(&unavailable)?;
            }
            let controls = client.ControlViewCondition().map_err(&unavailable)?;
            Ok(Self {
                client,
                request,
                controls,
                elements: HashMap::new(),
                _aware: aware,
            })
        }
    }

    fn window(&self, window: u64) -> HarnessResult<IUIAutomationElement> {
        // SAFETY: Both arguments are alive, and a window that is gone is an error.
        unsafe {
            self.client
                .ElementFromHandleBuildCache(handle(window), &self.request)
        }
        .map_err(failed("read a window"))
    }

    fn children(&self, of: &IUIAutomationElement) -> Vec<IUIAutomationElement> {
        // SAFETY: Every argument is alive, and the array is only read up to its length.
        unsafe {
            of.FindAllBuildCache(TreeScope_Children, &self.controls, &self.request)
                .and_then(|all| {
                    let count = all.Length()?;
                    Ok((0..count)
                        .filter_map(|index| all.GetElement(index).ok())
                        .collect())
                })
        }
        .unwrap_or_default()
    }

    fn inspect(&mut self, request: &InspectRequest) -> HarnessResult<UiSnapshot> {
        let all = window::placed()?;
        let front = match &request.app_bundle_id {
            Some(app) => window::of_app(app)?.seen,
            None => window::front()?,
        };
        let monitors = display::monitors()?;
        let root = self.window(front.window)?;
        let popups = popups(&all, front)
            .filter_map(|popup| self.window(popup.seen.window).ok())
            .collect();
        let walk = self.walk(root, popups, request, &monitors);
        let display = display_of(&walk.elements, &monitors)?;
        self.elements = walk.cache;
        let app = process::app_id(front.pid);
        Ok(UiSnapshot {
            app_name: process::program_name(front.pid)
                .map(|name| name.trim_end_matches(".exe").to_string())
                .unwrap_or_else(|| app.clone()),
            app_bundle_id: app,
            window_title: window::title(front.window),
            elements: walk.elements,
            display,
            captured_ms: now_ms(),
            truncated: walk.truncated,
        })
    }

    fn walk(
        &self,
        root: IUIAutomationElement,
        mut popups: Vec<IUIAutomationElement>,
        request: &InspectRequest,
        monitors: &[Monitor],
    ) -> Walk {
        let limit = request.max_elements.max(1);
        let deadline = Instant::now() + WALK;
        let mut out = Walk::default();
        let mut stack = vec![(root, "0".to_string(), 0u32)];
        while let Some((element, id, depth)) = stack.pop() {
            if out.cache.len() >= limit || Instant::now() >= deadline {
                out.truncated = true;
                break;
            }
            let mut kids = self.children(&element);
            kids.append(&mut popups);
            let mut child_ids = Vec::new();
            if depth < request.max_depth {
                child_ids = (0..kids.len())
                    .map(|index| format!("{id}.{index}"))
                    .collect();
                stack.extend(
                    kids.into_iter()
                        .zip(child_ids.iter().cloned())
                        .rev()
                        .map(|(kid, kid_id)| (kid, kid_id, depth + 1)),
                );
            } else if !kids.is_empty() {
                out.truncated = true;
            }
            let described = describe(&element, id.clone(), child_ids, monitors);
            if request.roles.is_empty() || request.roles.contains(&described.role) {
                out.elements.push(described);
            }
            out.cache.insert(id, element);
        }
        let shown: HashSet<String> = out
            .elements
            .iter()
            .map(|element| element.id.clone())
            .collect();
        for element in &mut out.elements {
            element.children.retain(|child| shown.contains(child));
        }
        out
    }

    fn focused(&self) -> Option<IUIAutomationElement> {
        // SAFETY: The request is alive. No focused element is an error, which becomes `None`.
        unsafe { self.client.GetFocusedElementBuildCache(&self.request) }.ok()
    }

    fn describe_focused(&self) -> HarnessResult<Option<UiElement>> {
        let Some(focused) = self.focused() else {
            return Ok(None);
        };
        let id = self
            .elements
            .iter()
            .find(|(_, known)| {
                // SAFETY: Both elements are alive.
                unsafe { self.client.CompareElements(*known, &focused) }
                    .is_ok_and(|same| same.as_bool())
            })
            .map_or_else(|| "focused".to_string(), |(id, _)| id.clone());
        let monitors = display::monitors()?;
        Ok(Some(describe(&focused, id, Vec::new(), &monitors)))
    }

    fn known(&self, id: &str) -> HarnessResult<&IUIAutomationElement> {
        self.elements.get(id).ok_or_else(|| {
            HarnessError::not_found(format!("element {id} in the latest UI snapshot"))
        })
    }

    fn text_facts(&self, id: &str) -> HarnessResult<TextSinkFacts> {
        let element = self.known(id)?;
        let traits = traits(element);
        let field = value_pattern(element);
        let settable = field.as_ref().is_some_and(is_writable);
        let searches = traits.control == roles::COMBO_BOX || traits.is_search();
        Ok(TextSinkFacts {
            value_settable: settable,
            readback_matches: !traits.is_secure()
                && field.is_some_and(|field| read_value(&field).is_some()),
            submits_while_typing: searches && self.is_inside_page(element),
        })
    }

    /// Whether an ancestor is a web page. A chain that never ends counts as one.
    fn is_inside_page(&self, element: &IUIAutomationElement) -> bool {
        // SAFETY: The walker belongs to the live client.
        let Ok(walker) = (unsafe { self.client.ControlViewWalker() }) else {
            return true;
        };
        let mut current = element.clone();
        for _ in 0..MAX_ANCESTORS {
            // SAFETY: Both the walker and the element are alive.
            let Ok(parent) =
                (unsafe { walker.GetParentElementBuildCache(&current, &self.request) })
            else {
                return false;
            };
            if traits(&parent).control == roles::DOCUMENT {
                return true;
            }
            current = parent;
        }
        true
    }

    fn perform(&self, id: &str, action: &str) -> HarnessResult<()> {
        let element = self.known(id)?;
        // SAFETY: The element is alive.
        let pid = unsafe { element.CurrentProcessId() }.map_err(failed("read a control"))?;
        process::check_rights(pid as u32)?;
        // SAFETY: Each pattern belongs to the live element, and a missing one is an error.
        let done = unsafe {
            match action {
                roles::PRESS => press(element),
                roles::SHOW_MENU => element
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                        UIA_ExpandCollapsePatternId,
                    )
                    .and_then(|menu| {
                        if menu.CurrentExpandCollapseState()? == ExpandCollapseState_Expanded {
                            menu.Collapse()
                        } else {
                            menu.Expand()
                        }
                    }),
                roles::SCROLL_TO_VISIBLE => element
                    .GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
                    .and_then(|item| item.ScrollIntoView()),
                _ => {
                    return Err(HarnessError::unsupported(format!(
                        "{action} on a Windows control"
                    )))
                }
            }
        };
        done.map_err(|error| {
            HarnessError::tool(
                "ax_action",
                format!("{action} on {id} failed: {error}"),
                false,
            )
        })
    }

    /// Fills the focused field in one step. `false` means that it has to be
    /// typed instead.
    fn fill_focused(&self, pid: u32, text: &str) -> HarnessResult<bool> {
        let element = self
            .focused()
            .filter(|element| {
                property(element, UIA_ProcessIdPropertyId)
                    .and_then(|owner| i32::try_from(&owner).ok())
                    == i32::try_from(pid).ok()
            })
            .ok_or_else(|| {
                HarnessError::denied(
                    "input",
                    "Windows does not tell which field of the window in front has the focus",
                )
            })?;
        let traits = traits(&element);
        if traits.is_secure() {
            return Err(HarnessError::denied(
                "input",
                "the focused field takes a password",
            ));
        }
        let Some(field) = value_pattern(&element) else {
            return Ok(false);
        };
        if !is_writable(&field) || read_value(&field).is_none_or(|before| !before.is_empty()) {
            return Ok(false);
        }
        // SAFETY: As above; the string lives for the call.
        if unsafe { field.SetValue(&BSTR::from(text)) }.is_err() {
            return match read_value(&field) {
                Some(after) if after.is_empty() => Ok(false),
                _ => Err(HarnessError::tool(
                    "input_inject",
                    "the field took only a part of the text",
                    false,
                )),
            };
        }
        let after = read_value(&field).unwrap_or_default();
        let same_line = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
        if same_line(&after) == same_line(text) {
            return Ok(true);
        }
        if after.is_empty() {
            return Ok(false);
        }
        Err(HarnessError::tool(
            "input_inject",
            "the field shows another text than the one it was given",
            false,
        ))
    }
}

/// # Safety
/// Must run on the thread that `element` belongs to.
unsafe fn press(element: &IUIAutomationElement) -> windows::core::Result<()> {
    // SAFETY: The caller keeps to the thread of the element, and each pattern is checked before use.
    unsafe {
        if let Ok(button) =
            element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
        {
            return button.Invoke();
        }
        if let Ok(switch) =
            element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
        {
            return switch.Toggle();
        }
        element
            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)?
            .Select()
    }
}

/// Menus and lists that the application opened over its window.
fn popups(all: &[Placed], front: window::Seen) -> impl Iterator<Item = &Placed> {
    let known = all.iter().any(|window| window.seen == front);
    all.iter()
        .take_while(move |window| known && window.seen != front)
        .filter(move |window| window.seen.pid == front.pid)
        .take(MAX_POPUPS)
}

#[derive(Default)]
struct Walk {
    elements: Vec<UiElement>,
    cache: HashMap<String, IUIAutomationElement>,
    truncated: bool,
}

fn property(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> Option<VARIANT> {
    // SAFETY: The property was requested when the element was read.
    unsafe { element.GetCachedPropertyValueEx(id, true) }.ok()
}

fn flag(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> Option<bool> {
    bool::try_from(&property(element, id)?).ok()
}

fn words(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> Option<String> {
    BSTR::try_from(&property(element, id)?)
        .ok()
        .map(|text| text.to_string())
        .filter(|text| !text.is_empty())
}

fn traits(element: &IUIAutomationElement) -> Traits {
    let has = |id| flag(element, id).unwrap_or(false);
    Traits {
        control: property(element, UIA_ControlTypePropertyId)
            .and_then(|kind| i32::try_from(&kind).ok())
            .unwrap_or_default(),
        aria_role: words(element, UIA_AriaRolePropertyId).unwrap_or_default(),
        password: flag(element, UIA_IsPasswordPropertyId),
        invokes: has(UIA_IsInvokePatternAvailablePropertyId),
        toggles: has(UIA_IsTogglePatternAvailablePropertyId),
        selects: has(UIA_IsSelectionItemPatternAvailablePropertyId),
        expands: has(UIA_IsExpandCollapsePatternAvailablePropertyId),
        scrolls_into_view: has(UIA_IsScrollItemPatternAvailablePropertyId),
        holds_value: has(UIA_IsValuePatternAvailablePropertyId),
    }
}

fn value_pattern(element: &IUIAutomationElement) -> Option<IUIAutomationValuePattern> {
    // SAFETY: The element is alive, and a missing pattern is an error.
    unsafe { element.GetCurrentPatternAs(UIA_ValuePatternId) }.ok()
}

fn is_writable(field: &IUIAutomationValuePattern) -> bool {
    // SAFETY: The pattern belongs to a live element.
    unsafe { field.CurrentIsReadOnly() }.is_ok_and(|fixed| !fixed.as_bool())
}

fn read_value(field: &IUIAutomationValuePattern) -> Option<String> {
    // SAFETY: The pattern belongs to a live element.
    unsafe { field.CurrentValue() }
        .ok()
        .map(|text| text.to_string())
}

fn value_of(element: &IUIAutomationElement, traits: &Traits) -> Option<String> {
    if traits.is_secure() {
        return None;
    }
    let number = |id| property(element, id);
    let value = if traits.toggles {
        i32::try_from(&number(UIA_ToggleToggleStatePropertyId)?)
            .ok()?
            .to_string()
    } else if traits.selects {
        i32::from(flag(element, UIA_SelectionItemIsSelectedPropertyId)?).to_string()
    } else if traits.holds_value {
        read_value(&value_pattern(element)?)?
    } else {
        f64::try_from(&number(UIA_RangeValueValuePropertyId)?)
            .ok()?
            .to_string()
    };
    Some(value.chars().take(VALUE_CHARS).collect())
}

fn describe(
    element: &IUIAutomationElement,
    id: String,
    children: Vec<String>,
    monitors: &[Monitor],
) -> UiElement {
    let traits = traits(element);
    // SAFETY: The rectangle was requested when the element was read.
    let frame = unsafe { element.CachedBoundingRectangle() }
        .ok()
        .and_then(|rect| geometry::logical_rect(monitors, pixels(rect)))
        .unwrap_or(LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        });
    UiElement {
        id,
        role: traits.role().to_string(),
        label: words(element, UIA_NamePropertyId)
            .or_else(|| words(element, UIA_HelpTextPropertyId))
            .unwrap_or_default(),
        value: value_of(element, &traits),
        frame,
        enabled: flag(element, UIA_IsEnabledPropertyId).unwrap_or(true),
        focused: flag(element, UIA_HasKeyboardFocusPropertyId).unwrap_or(false),
        secure: traits.is_secure(),
        actions: traits.actions(),
        children,
    }
}

fn display_of(elements: &[UiElement], monitors: &[Monitor]) -> HarnessResult<DisplayInfo> {
    let displays: Vec<DisplayInfo> = monitors.iter().map(Monitor::display).collect();
    elements
        .first()
        .and_then(|window| {
            displays
                .iter()
                .find(|display| display.contains(window.frame.center()))
        })
        .or(displays.first())
        .copied()
        .ok_or_else(|| HarnessError::backend("windows", "no monitor found", true))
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
        self.run(move |automation| automation.perform(&id, &action))
    }

    pub(crate) fn fill_focused(&self, pid: u32, text: &str) -> HarnessResult<bool> {
        let text = text.to_string();
        self.run(move |automation| automation.fill_focused(pid, &text))
    }
}

/// Reads the controls of the application in front.
#[derive(Clone)]
pub struct UiaInspector {
    cache: Arc<ElementCache>,
}

impl UiaInspector {
    pub fn new() -> HarnessResult<Self> {
        Ok(Self {
            cache: Arc::new(ElementCache {
                worker: Worker::start("lattice-uia", Automation::start)?,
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

impl UiInspector for UiaInspector {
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
