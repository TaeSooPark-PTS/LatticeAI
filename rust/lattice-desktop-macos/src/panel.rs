//! The native question a person answers. The system draws it in a process of
//! its own, so no web view and no page can reach or imitate it.

use std::ptr;

use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use lattice_control_core::panel;
use lattice_control_core::physical::InputOrigin;
use lattice_control_core::port::{PanelAnswer, Question};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::ffi;
use crate::tap::LastInput;

const CAUTION: usize = 2;
const ALTERNATE: usize = 1;
const RESPONSE_MASK: usize = 3;
const OPEN_SECONDS: f64 = 55.0;

fn korean() -> bool {
    // SAFETY: the call takes no arguments and returns a +1 array of language codes or null, checked next.
    let raw = unsafe { ffi::CFLocaleCopyPreferredLanguages() };
    if raw.is_null() {
        return false;
    }
    // SAFETY: `raw` is non-null and owned at +1 from a Copy function, so the create rule takes that reference.
    let languages: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(raw) };
    let first = languages.iter().next().map(|code| code.to_string());
    first.is_some_and(|code| code.starts_with("ko"))
}

/// Asks and waits. The button that Return presses is the refusal, and only an
/// answer given with a real mouse or keyboard counts as a person's.
pub fn ask(question: &Question, input: &LastInput) -> HarnessResult<PanelAnswer> {
    let text = panel::text(question, korean());
    let [title, body, refuse, allow] =
        [&text.title, &text.body, text.refuse, text.allow].map(|part: &str| CFString::new(part));
    let mut response = 0usize;
    input.forget();
    // SAFETY: every string is a live CFString for the whole call, unused arguments may be null, and `response` is a writable out-pointer.
    let status = unsafe {
        ffi::CFUserNotificationDisplayAlert(
            OPEN_SECONDS,
            CAUTION,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            title.as_concrete_TypeRef(),
            body.as_concrete_TypeRef(),
            refuse.as_concrete_TypeRef(),
            allow.as_concrete_TypeRef(),
            ptr::null(),
            &mut response,
        )
    };
    if status != 0 {
        return Err(HarnessError::unsupported(format!(
            "the native question panel (status {status})"
        )));
    }
    Ok(PanelAnswer {
        approved: response & RESPONSE_MASK == ALTERNATE,
        input: if input.was_hardware() {
            InputOrigin::Foreign
        } else {
            InputOrigin::Own
        },
    })
}
