//! The question a person answers, in a dialog of Windows itself. No web view
//! and no page can reach it.

use std::time::{Duration, Instant};

use lattice_control_core::panel;
use lattice_control_core::physical::InputOrigin;
use lattice_control_core::port::{PanelAnswer, Question};
use lattice_harness_api::{HarnessError, HarnessResult};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::display::PerMonitor;
use crate::watch::LastInput;

const OPEN: Duration = Duration::from_secs(55);
/// A press this early was meant for something else.
const SETTLE: Duration = Duration::from_millis(500);
const REFUSE: u16 = 2;
const ALLOW: u16 = 100;
const BODY: u16 = 101;
const KOREAN: u16 = 0x12;
const BUTTON_CLASS: u16 = 0x80;
const EDIT_CLASS: u16 = 0x81;
const READ_ONLY_TEXT: u32 = 0x0004 | 0x0800;
const BY_KEYBOARD: [u16; 2] = [0x0D, 0x20];

fn korean() -> bool {
    // SAFETY: The call takes nothing and returns a language number.
    unsafe { GetUserDefaultUILanguage() & 0x3FF == KOREAN }
}

/// A dialog template as Windows reads it from memory.
#[repr(align(4))]
struct Aligned([u16; 8192]);

struct Template {
    memory: Box<Aligned>,
    used: usize,
}

impl Template {
    fn new(title: &str, parts: u16, (width, height): (u16, u16)) -> Self {
        let mut template = Self {
            memory: Box::new(Aligned([0; 8192])),
            used: 0,
        };
        let style = WS_POPUP.0
            | WS_CAPTION.0
            | (DS_CENTER | DS_SETFOREGROUND | DS_SETFONT | DS_FIXEDSYS | DS_NOFAILCREATE) as u32;
        template.long(style);
        template.long(WS_EX_TOPMOST.0);
        template.words(&[parts, 0, 0, width, height, 0, 0]);
        template.text(title);
        template.words(&[9]);
        template.text("MS Shell Dlg");
        template
    }

    fn words(&mut self, words: &[u16]) {
        for word in words {
            if let Some(slot) = self.memory.0.get_mut(self.used) {
                *slot = *word;
                self.used += 1;
            }
        }
    }

    fn long(&mut self, long: u32) {
        self.words(&[long as u16, (long >> 16) as u16]);
    }

    fn text(&mut self, text: &str) {
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        self.words(&units);
    }

    fn part(&mut self, class: u16, style: u32, place: [u16; 4], id: u16, text: &str) {
        self.used += self.used % 2;
        self.long(WS_CHILD.0 | WS_VISIBLE.0 | style);
        self.long(0);
        self.words(&place);
        self.words(&[id, 0xFFFF, class]);
        self.text(text);
        self.words(&[0]);
    }

    fn fits(&self) -> bool {
        self.used < self.memory.0.len()
    }
}

struct Asking<'a> {
    input: &'a LastInput,
    since: Instant,
    answer: PanelAnswer,
}

const NOBODY: PanelAnswer = PanelAnswer {
    approved: false,
    input: InputOrigin::Own,
};

impl Asking<'_> {
    /// Whether a real mouse or keyboard pressed `button` just now. A program
    /// can send the message of a button without pressing it.
    fn origin(&self, dialog: HWND, button: HWND) -> InputOrigin {
        let by_hand = self.input.get().is_some_and(|last| {
            // SAFETY: The calls take plain values and only read window state.
            last.hardware
                && unsafe {
                    if BY_KEYBOARD.contains(&last.key) {
                        GetForegroundWindow() == dialog && GetFocus() == button
                    } else {
                        let at = POINT {
                            x: last.at.x as i32,
                            y: last.at.y as i32,
                        };
                        WindowFromPoint(at) == button
                    }
                }
        });
        if by_hand {
            InputOrigin::Foreign
        } else {
            InputOrigin::Own
        }
    }
}

unsafe extern "system" fn answer(dialog: HWND, kind: u32, word: WPARAM, long: LPARAM) -> isize {
    // SAFETY: `ask` passes a pointer to its own value, keeps it alive until the dialog has ended, and nothing else runs on this thread.
    let asking = unsafe {
        if kind == WM_INITDIALOG {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, long.0);
            SetTimer(Some(dialog), 1, OPEN.as_millis() as u32, None);
        }
        (GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Asking).as_mut()
    };
    let Some(asking) = asking else {
        return 0;
    };
    let done = match (kind, word.0 as u16) {
        (WM_INITDIALOG, _) => {
            // SAFETY: The dialog and its button exist.
            unsafe {
                if let Ok(refuse) = GetDlgItem(Some(dialog), i32::from(REFUSE)) {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(refuse));
                }
            }
            return 0;
        }
        (WM_TIMER, _) => Some(NOBODY),
        (WM_COMMAND, ALLOW) if asking.since.elapsed() >= SETTLE => {
            // SAFETY: The dialog exists.
            let button = unsafe { GetDlgItem(Some(dialog), i32::from(ALLOW)) }.unwrap_or_default();
            Some(PanelAnswer {
                approved: true,
                input: asking.origin(dialog, button),
            })
        }
        (WM_COMMAND, REFUSE) => Some(PanelAnswer {
            approved: false,
            input: InputOrigin::Foreign,
        }),
        _ => None,
    };
    let Some(done) = done else {
        return 0;
    };
    asking.answer = done;
    // SAFETY: The dialog exists and is ended once.
    let _ = unsafe { EndDialog(dialog, 1) };
    1
}

/// Asks and waits. The button that Return presses is the refusal, and only an
/// answer given with a real mouse or keyboard counts as a person's.
pub(crate) fn ask(question: &Question) -> HarnessResult<PanelAnswer> {
    let input = LastInput::watch()?;
    let _aware = PerMonitor::enter()?;
    let text = panel::text(question, korean());
    let body = text.body.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut template = Template::new(&text.title, 3, (300, 170));
    let reading = READ_ONLY_TEXT | WS_VSCROLL.0;
    template.part(EDIT_CLASS, reading, [8, 8, 284, 130], BODY, &body);
    let button = WS_TABSTOP.0;
    template.part(
        BUTTON_CLASS,
        button | BS_DEFPUSHBUTTON as u32,
        [188, 146, 104, 16],
        REFUSE,
        text.refuse,
    );
    template.part(BUTTON_CLASS, button, [76, 146, 104, 16], ALLOW, text.allow);
    if !template.fits() {
        return Err(HarnessError::invalid("the question is too long to show"));
    }
    let mut asking = Asking {
        input: &input,
        since: Instant::now(),
        answer: NOBODY,
    };
    // SAFETY: The template is complete and aligned, and `asking` outlives the dialog, which this call runs to its end.
    let ended = unsafe {
        let module = GetModuleHandleW(None).map_err(crate::win::failed("open the question"))?;
        DialogBoxIndirectParamW(
            Some(module.into()),
            template.memory.0.as_ptr().cast(),
            None,
            Some(answer),
            LPARAM(&mut asking as *mut Asking as isize),
        )
    };
    if ended != 1 {
        return Err(HarnessError::unsupported("the native question panel"));
    }
    Ok(asking.answer)
}
