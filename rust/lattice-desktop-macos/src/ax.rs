use std::collections::HashMap;
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::array::CFArrayRef;
use core_foundation_sys::base::CFTypeRef;
use lattice_control_core::port::TextSinkFacts;
use lattice_harness_api::computer::{
    DisplayInfo, InspectRequest, LogicalPoint, LogicalRect, UiElement, UiInspector, UiSnapshot,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::desktop;
use crate::ffi;
use crate::permissions;

pub const SECURE_TEXT_FIELD: &str = "AXSecureTextField";
const VALUE_CHARS: usize = 512;
const MAX_ANCESTORS: usize = 64;
const MESSAGING_TIMEOUT_S: f32 = 1.0;

struct AxRef(CFType);

// SAFETY: AXUIElementRef is an immutable CF handle with thread-safe retain/release, and the AX API may be called from any thread; AxRef exposes no interior mutation.
unsafe impl Send for AxRef {}
// SAFETY: Shared references only reach the immutable CF handle, whose AX calls are thread-safe.
unsafe impl Sync for AxRef {}

impl AxRef {
    fn raw(&self) -> ffi::AxElementRef {
        self.0.as_CFTypeRef()
    }
}

#[derive(Default)]
pub struct ElementCache {
    elements: Mutex<HashMap<String, AxRef>>,
}

impl ElementCache {
    fn guard(&self) -> MutexGuard<'_, HashMap<String, AxRef>> {
        self.elements
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn replace(&self, elements: HashMap<String, AxRef>) {
        let mut current = self.guard();
        current.clear();
        current.extend(elements);
    }

    fn id_of(&self, element: &CFType) -> Option<String> {
        self.guard()
            .iter()
            .find(|(_, cached)| &cached.0 == element)
            .map(|(id, _)| id.clone())
    }

    pub fn len(&self) -> usize {
        self.guard().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The identifier that the application itself gave an element.
    pub fn identifier(&self, element_id: &str) -> HarnessResult<Option<String>> {
        let elements = self.guard();
        let element = elements.get(element_id).ok_or_else(|| {
            HarnessError::not_found(format!("element {element_id} in the latest UI snapshot"))
        })?;
        Ok(string_attr(element.raw(), "AXIdentifier"))
    }

    /// What the field says about taking text.
    pub fn text_facts(&self, element_id: &str) -> HarnessResult<TextSinkFacts> {
        let elements = self.guard();
        let element = elements.get(element_id).ok_or_else(|| {
            HarnessError::not_found(format!("element {element_id} in the latest UI snapshot"))
        })?;
        let raw = element.raw();
        let key = CFString::from_static_string("AXValue");
        let mut settable = 0u8;
        // SAFETY: `raw` is a live AX element, `key` a live CFString and `settable` a writable Boolean.
        let status = unsafe {
            ffi::AXUIElementIsAttributeSettable(raw, key.as_concrete_TypeRef(), &mut settable)
        };
        let role = string_attr(raw, "AXRole").unwrap_or_default();
        let searches = role == "AXComboBox"
            || string_attr(raw, "AXSubrole").as_deref() == Some("AXSearchField");
        Ok(TextSinkFacts {
            value_settable: status == ffi::AX_SUCCESS && settable != 0,
            readback_matches: copy_attr(raw, "AXValue")
                .is_some_and(|value| value.instance_of::<CFString>()),
            submits_while_typing: searches && inside_web_page(raw),
        })
    }

    pub fn perform(&self, element_id: &str, action: &str) -> HarnessResult<()> {
        if !action.starts_with("AX") || action.len() > 64 {
            return Err(HarnessError::invalid(format!(
                "unknown AX action {action:?}"
            )));
        }
        let elements = self.guard();
        let element = elements.get(element_id).ok_or_else(|| {
            HarnessError::not_found(format!("element {element_id} in the latest UI snapshot"))
        })?;
        let name = CFString::new(action);
        // SAFETY: `element` is a live retained AX element and `name` a live CFString; both outlive the call.
        let status =
            unsafe { ffi::AXUIElementPerformAction(element.raw(), name.as_concrete_TypeRef()) };
        if status != ffi::AX_SUCCESS {
            return Err(HarnessError::tool(
                "ax_action",
                format!("{action} on {element_id} failed with AXError {status}"),
                false,
            ));
        }
        Ok(())
    }
}

/// Whether an ancestor is a web page. A chain that never ends counts as one.
fn inside_web_page(element: ffi::AxElementRef) -> bool {
    let mut parent = copy_attr(element, "AXParent");
    for _ in 0..MAX_ANCESTORS {
        let Some(current) = parent else {
            return false;
        };
        if string_attr(current.as_CFTypeRef(), "AXRole").as_deref() == Some("AXWebArea") {
            return true;
        }
        parent = copy_attr(current.as_CFTypeRef(), "AXParent");
    }
    true
}

fn copy_attr(element: ffi::AxElementRef, name: &str) -> Option<CFType> {
    let key = CFString::new(name);
    let mut value: CFTypeRef = ptr::null();
    // SAFETY: `element` is a live AX element, `key` a live CFString, and `value` a writable out-pointer that receives a +1 reference.
    let status = unsafe {
        ffi::AXUIElementCopyAttributeValue(element, key.as_concrete_TypeRef(), &mut value)
    };
    (status == ffi::AX_SUCCESS && !value.is_null())
        // SAFETY: The copy succeeded with a non-null value, which the Copy rule hands over at +1, so wrapping under the create rule balances it.
        .then(|| unsafe { CFType::wrap_under_create_rule(value) })
}

fn string_attr(element: ffi::AxElementRef, name: &str) -> Option<String> {
    copy_attr(element, name)
        .and_then(|value| value.downcast::<CFString>())
        .map(|value| value.to_string())
        .filter(|value| !value.is_empty())
}

fn bool_attr(element: ffi::AxElementRef, name: &str) -> Option<bool> {
    copy_attr(element, name)
        .and_then(|value| value.downcast::<CFBoolean>())
        .map(bool::from)
}

fn ax_value<T: Default>(element: ffi::AxElementRef, name: &str, kind: u32) -> Option<T> {
    let value = copy_attr(element, name)?;
    // SAFETY: `AXValueGetTypeID` takes no arguments and returns a constant type id.
    if value.type_of() != unsafe { ffi::AXValueGetTypeID() } {
        return None;
    }
    let mut out = T::default();
    // SAFETY: `value` was checked to be an AXValue, and callers pair `T` with the matching `kind` (CgPoint/CgSize), so the write fits `out`'s layout.
    let ok =
        unsafe { ffi::AXValueGetValue(value.as_CFTypeRef(), kind, (&mut out as *mut T).cast()) };
    (ok != 0).then_some(out)
}

fn array_attr(value: Option<CFType>) -> Vec<CFType> {
    let Some(value) = value else {
        return Vec::new();
    };
    if value.type_of() != CFArray::<CFType>::type_id() {
        return Vec::new();
    }
    // SAFETY: `value` was checked to be a CFArray and stays retained by the caller, so wrapping under the get rule adds the reference it needs.
    let array: CFArray<CFType> =
        unsafe { CFArray::wrap_under_get_rule(value.as_CFTypeRef() as CFArrayRef) };
    array.iter().map(|item| item.clone()).collect()
}

fn actions(element: ffi::AxElementRef) -> Vec<String> {
    let mut names: CFArrayRef = ptr::null();
    // SAFETY: `element` is a live AX element and `names` a writable out-pointer that receives a +1 array.
    let status = unsafe { ffi::AXUIElementCopyActionNames(element, &mut names) };
    if status != ffi::AX_SUCCESS || names.is_null() {
        return Vec::new();
    }
    // SAFETY: The copy succeeded with a non-null array owned at +1, so wrapping under the create rule balances it.
    let array: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(names) };
    array
        .iter()
        .filter_map(|item| item.downcast::<CFString>().map(|name| name.to_string()))
        .collect()
}

fn value_text(element: ffi::AxElementRef) -> Option<String> {
    let value = copy_attr(element, "AXValue")?;
    let text = match value.downcast::<CFString>() {
        Some(text) => text.to_string(),
        None => value
            .downcast::<CFNumber>()?
            .to_f64()
            .map(|number| number.to_string())
            .unwrap_or_default(),
    };
    Some(text.chars().take(VALUE_CHARS).collect())
}

pub fn is_secure(role: &str, subrole: Option<&str>) -> bool {
    role == SECURE_TEXT_FIELD || subrole == Some(SECURE_TEXT_FIELD)
}

fn describe(element: ffi::AxElementRef, id: String, children: Vec<String>) -> UiElement {
    let role = string_attr(element, "AXRole").unwrap_or_else(|| "AXUnknown".to_string());
    let subrole = string_attr(element, "AXSubrole");
    let secure = is_secure(&role, subrole.as_deref());
    let label = ["AXTitle", "AXDescription", "AXPlaceholderValue", "AXHelp"]
        .iter()
        .find_map(|name| string_attr(element, name))
        .unwrap_or_default();
    let position: ffi::CgPoint =
        ax_value(element, "AXPosition", ffi::AX_VALUE_CGPOINT).unwrap_or_default();
    let size: ffi::CgSize = ax_value(element, "AXSize", ffi::AX_VALUE_CGSIZE).unwrap_or_default();
    UiElement {
        id,
        role,
        label,
        value: if secure { None } else { value_text(element) },
        frame: LogicalRect {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        },
        enabled: bool_attr(element, "AXEnabled").unwrap_or(true),
        focused: bool_attr(element, "AXFocused").unwrap_or(false),
        secure,
        actions: actions(element),
        children,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn system_wide() -> HarnessResult<CFType> {
    // SAFETY: `AXUIElementCreateSystemWide` takes no arguments and returns a +1 element or null, checked next.
    let raw = unsafe { ffi::AXUIElementCreateSystemWide() };
    if raw.is_null() {
        return Err(HarnessError::internal(
            "AXUIElementCreateSystemWide returned null",
        ));
    }
    // SAFETY: `raw` is non-null and owned at +1 from a Create function, so the create rule takes that reference.
    let element = unsafe { CFType::wrap_under_create_rule(raw) };
    // SAFETY: `element` is a live AX element for the duration of the call; the timeout is a plain float.
    unsafe { ffi::AXUIElementSetMessagingTimeout(element.as_CFTypeRef(), MESSAGING_TIMEOUT_S) };
    Ok(element)
}

fn target_pid(request: &InspectRequest) -> HarnessResult<i32> {
    if let Some(bundle) = &request.app_bundle_id {
        return desktop::pid_for_bundle(bundle);
    }
    let system = system_wide()?;
    let Some(app) = copy_attr(system.as_CFTypeRef(), "AXFocusedApplication") else {
        return desktop::frontmost_pid();
    };
    let mut pid = 0i32;
    // SAFETY: `app` is a live AX element and `pid` a writable local.
    let status = unsafe { ffi::AXUIElementGetPid(app.as_CFTypeRef(), &mut pid) };
    if status != ffi::AX_SUCCESS {
        return Err(HarnessError::backend(
            "accessibility",
            format!("AXUIElementGetPid failed with AXError {status}"),
            true,
        ));
    }
    Ok(pid)
}

fn display_for(frame: LogicalRect) -> HarnessResult<DisplayInfo> {
    let displays = desktop::displays()?;
    let center: LogicalPoint = frame.center();
    Ok(displays
        .iter()
        .find(|display| display.contains(center))
        .copied()
        .unwrap_or(displays[0]))
}

struct Walk {
    elements: Vec<UiElement>,
    cache: HashMap<String, AxRef>,
    truncated: bool,
}

fn walk(root: CFType, request: &InspectRequest) -> Walk {
    let limit = request.max_elements.max(1);
    let mut out = Walk {
        elements: Vec::new(),
        cache: HashMap::new(),
        truncated: false,
    };
    let mut stack = vec![(root, "0".to_string(), 0u32)];
    let mut visited = 0usize;
    while let Some((element, id, depth)) = stack.pop() {
        if visited >= limit {
            out.truncated = true;
            break;
        }
        visited += 1;
        let raw = element.as_CFTypeRef();
        let kids = array_attr(copy_attr(raw, "AXChildren"));
        let mut child_ids = Vec::new();
        if depth < request.max_depth {
            for (index, child) in kids.into_iter().enumerate().rev() {
                let child_id = format!("{id}.{index}");
                child_ids.push(child_id.clone());
                stack.push((child, child_id, depth + 1));
            }
            child_ids.reverse();
        } else if !kids.is_empty() {
            out.truncated = true;
        }
        let described = describe(raw, id.clone(), child_ids);
        if request.roles.is_empty() || request.roles.contains(&described.role) {
            out.elements.push(described);
        }
        out.cache.insert(id, AxRef(element));
    }
    let emitted: std::collections::HashSet<String> = out
        .elements
        .iter()
        .map(|element| element.id.clone())
        .collect();
    for element in &mut out.elements {
        element.children.retain(|child| emitted.contains(child));
    }
    out
}

fn inspect_blocking(cache: &ElementCache, request: &InspectRequest) -> HarnessResult<UiSnapshot> {
    permissions::require_accessibility()?;
    system_wide()?;
    let pid = target_pid(request)?;
    let identity = desktop::app_identity(pid);
    // SAFETY: `AXUIElementCreateApplication` takes a plain pid and returns a +1 element or null, checked next.
    let app_raw = unsafe { ffi::AXUIElementCreateApplication(pid) };
    if app_raw.is_null() {
        return Err(HarnessError::internal(
            "AXUIElementCreateApplication returned null",
        ));
    }
    // SAFETY: `app_raw` is non-null and owned at +1 from a Create function, so the create rule takes that reference.
    let app = unsafe { CFType::wrap_under_create_rule(app_raw) };
    let window = copy_attr(app.as_CFTypeRef(), "AXFocusedWindow")
        .or_else(|| copy_attr(app.as_CFTypeRef(), "AXMainWindow"));
    let window_title = window
        .as_ref()
        .and_then(|window| string_attr(window.as_CFTypeRef(), "AXTitle"))
        .unwrap_or_default();
    let root = window.unwrap_or(app);
    let walked = walk(root, request);
    let frame = walked
        .elements
        .first()
        .map(|element| element.frame)
        .unwrap_or(LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        });
    let display = display_for(frame)?;
    cache.replace(walked.cache);
    Ok(UiSnapshot {
        app_bundle_id: identity.bundle_id,
        app_name: identity.name,
        window_title,
        elements: walked.elements,
        display,
        captured_ms: now_ms(),
        truncated: walked.truncated,
    })
}

fn focused_blocking(cache: &ElementCache) -> HarnessResult<Option<UiElement>> {
    permissions::require_accessibility()?;
    let system = system_wide()?;
    let Some(focused) = copy_attr(system.as_CFTypeRef(), "AXFocusedUIElement") else {
        return Ok(None);
    };
    let id = cache
        .id_of(&focused)
        .unwrap_or_else(|| "focused".to_string());
    Ok(Some(describe(focused.as_CFTypeRef(), id, Vec::new())))
}

#[derive(Clone, Default)]
pub struct AxInspector {
    cache: Arc<ElementCache>,
}

impl AxInspector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cache(&self) -> Arc<ElementCache> {
        self.cache.clone()
    }
}

fn join_error(error: tokio::task::JoinError) -> HarnessError {
    HarnessError::internal(format!("accessibility task failed: {error}"))
}

impl UiInspector for AxInspector {
    fn inspect<'a>(&'a self, request: InspectRequest) -> BoxFuture<'a, HarnessResult<UiSnapshot>> {
        let cache = self.cache.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || inspect_blocking(&cache, &request))
                .await
                .map_err(join_error)?
        })
    }

    fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>> {
        let cache = self.cache.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || focused_blocking(&cache))
                .await
                .map_err(join_error)?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secure_text_fields_are_detected_by_role_or_subrole() {
        assert!(is_secure("AXTextField", Some("AXSecureTextField")));
        assert!(is_secure("AXSecureTextField", None));
        assert!(!is_secure("AXTextField", Some("AXSearchField")));
        assert!(!is_secure("AXTextField", None));
    }

    #[test]
    fn unknown_elements_and_actions_are_rejected_without_touching_ax() {
        let cache = ElementCache::default();
        assert!(cache.is_empty());
        assert!(matches!(
            cache.perform("0.1", "AXPress"),
            Err(HarnessError::NotFound { .. })
        ));
        assert!(matches!(
            cache.perform("0.1", "rm -rf"),
            Err(HarnessError::InvalidInput { .. })
        ));
    }

    #[tokio::test]
    #[ignore = "reads the live accessibility tree; needs the Accessibility TCC grant"]
    async fn live_inspect_walks_the_frontmost_application() {
        let inspector = AxInspector::new();
        let snapshot = inspector
            .inspect(InspectRequest {
                app_bundle_id: None,
                max_elements: 50,
                max_depth: 6,
                roles: Vec::new(),
            })
            .await
            .expect("inspect");
        assert!(snapshot.elements.len() <= 50);
        assert!(!snapshot.app_bundle_id.is_empty());
        inspector.focused_element().await.expect("focused");
    }
}
