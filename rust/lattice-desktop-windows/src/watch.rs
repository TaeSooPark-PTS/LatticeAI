//! Listening to the input devices without being able to change them.
//!
//! One thread holds the hooks of the whole process. Windows takes a hook away
//! without a word when it once was too slow, and never calls it while an
//! administrator program is in front. Input that arrives without the hook
//! having seen it therefore counts as a person's.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError, RwLock};
use std::thread;

use lattice_control_core::chord::KeyChord;
use lattice_control_core::port::InputWatch;
use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::{HarnessError, HarnessResult};
use windows::core::w;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RID_HEADER,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::Pixel;
use crate::input;
use crate::win::failed;

const LIVENESS_MS: u32 = 100;
const GENERIC_DESKTOP: u16 = 1;
const MOUSE: u16 = 2;
const KEYBOARD: u16 = 6;

/// What happened to a key, a button or the wheel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Down,
    Up,
    Wheel,
}

/// One input event other than a movement of the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub act: Act,
    /// Key number of the key or the physical button.
    pub key: u16,
    pub at: Pixel,
    /// What the sender wrote on it. Real devices write nothing.
    pub marker: i64,
    pub hardware: bool,
}

impl Seen {
    /// Input that Windows received and the hooks did not see.
    const UNSEEN: Self = Self {
        act: Act::Down,
        key: 0,
        at: Pixel { x: 0, y: 0 },
        marker: 0,
        hardware: true,
    };
}

type Handler = Arc<dyn Fn(Seen) + Send + Sync>;

static HANDLERS: RwLock<Vec<(u64, Handler)>> = RwLock::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
static RUNNING: Mutex<bool> = Mutex::new(false);
static SEEN_AT: AtomicU32 = AtomicU32::new(0);
static PHYSICAL: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn tick() -> u32 {
    // SAFETY: The call takes nothing and returns a number.
    unsafe { GetTickCount() }
}

fn tell(seen: Seen) {
    if seen.hardware && seen.key != 0 {
        let bit = 1u64 << (seen.key % 64);
        let word = &PHYSICAL[usize::from(seen.key / 64) % 4];
        match seen.act {
            Act::Down => word.fetch_or(bit, Ordering::SeqCst),
            Act::Up => word.fetch_and(!bit, Ordering::SeqCst),
            Act::Wheel => 0,
        };
    }
    for (_, handler) in HANDLERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        handler(seen);
    }
}

/// Whether a real device holds this key or button down.
pub(crate) fn is_held_by_hand(key: u16) -> bool {
    PHYSICAL[usize::from(key / 64) % 4].load(Ordering::SeqCst) & (1u64 << (key % 64)) != 0
}

unsafe extern "system" fn on_key(code: i32, kind: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: For this code Windows passes a live KBDLLHOOKSTRUCT.
        let key = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        SEEN_AT.store(tick(), Ordering::SeqCst);
        let hardware = !key.flags.contains(LLKHF_INJECTED);
        tell(Seen {
            act: if matches!(kind.0 as u32, WM_KEYUP | WM_SYSKEYUP) {
                Act::Up
            } else {
                Act::Down
            },
            key: key.vkCode as u16,
            at: Pixel { x: 0, y: 0 },
            marker: if hardware { 0 } else { key.dwExtraInfo as i64 },
            hardware,
        });
    }
    // SAFETY: The arguments are passed on as they came.
    unsafe { CallNextHookEx(None, code, kind, data) }
}

unsafe extern "system" fn on_mouse(code: i32, kind: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: For this code Windows passes a live MSLLHOOKSTRUCT.
        let mouse = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
        SEEN_AT.store(tick(), Ordering::SeqCst);
        let hardware = mouse.flags & LLMHF_INJECTED == 0;
        let side = 5 + u16::from(mouse.mouseData >> 16 == 2);
        let act = match kind.0 as u32 {
            WM_LBUTTONDOWN => Some((Act::Down, input::physical_button(1))),
            WM_LBUTTONUP => Some((Act::Up, input::physical_button(1))),
            WM_RBUTTONDOWN => Some((Act::Down, input::physical_button(2))),
            WM_RBUTTONUP => Some((Act::Up, input::physical_button(2))),
            WM_MBUTTONDOWN => Some((Act::Down, 4)),
            WM_MBUTTONUP => Some((Act::Up, 4)),
            WM_XBUTTONDOWN => Some((Act::Down, side)),
            WM_XBUTTONUP => Some((Act::Up, side)),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Some((Act::Wheel, 0)),
            _ => None,
        };
        if let Some((act, key)) = act {
            tell(Seen {
                act,
                key,
                at: Pixel {
                    x: i64::from(mouse.pt.x),
                    y: i64::from(mouse.pt.y),
                },
                marker: if hardware {
                    0
                } else {
                    mouse.dwExtraInfo as i64
                },
                hardware,
            });
        }
    }
    // SAFETY: The arguments are passed on as they came.
    unsafe { CallNextHookEx(None, code, kind, data) }
}

struct Hooks([HHOOK; 2]);

impl Hooks {
    fn install() -> HarnessResult<Self> {
        let refused = failed("watch the input devices");
        // SAFETY: Both callbacks have the signature their hook asks for and live as long as the program.
        unsafe {
            let module = GetModuleHandleW(None).map_err(&refused)?;
            let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(module.into()), 0)
                .map_err(&refused)?;
            match SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), Some(module.into()), 0) {
                Ok(mouse) => {
                    SEEN_AT.store(tick(), Ordering::SeqCst);
                    Ok(Self([keys, mouse]))
                }
                Err(error) => {
                    let _ = UnhookWindowsHookEx(keys);
                    Err(refused(error))
                }
            }
        }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for hook in self.0 {
            // SAFETY: The hook was installed by this thread. One that Windows already removed is an error without effect.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
    }
}

/// Asks for a message for every use of a real mouse or keyboard.
fn hear_devices() -> HarnessResult<()> {
    let refused = failed("listen to the input devices");
    // SAFETY: The class belongs to Windows, the window receives messages only, and both structures state their size.
    unsafe {
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .map_err(&refused)?;
        let devices = [MOUSE, KEYBOARD].map(|usage| RAWINPUTDEVICE {
            usUsagePage: GENERIC_DESKTOP,
            usUsage: usage,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: window,
        });
        RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32).map_err(&refused)
    }
}

fn is_from_device(message: &MSG) -> bool {
    let mut header = RAWINPUTHEADER::default();
    let mut size = size_of::<RAWINPUTHEADER>() as u32;
    // SAFETY: The message carries a raw input handle, and `header` is writable for the size given.
    let read = unsafe {
        GetRawInputData(
            HRAWINPUT(message.lParam.0 as *mut _),
            RID_HEADER,
            Some((&mut header as *mut RAWINPUTHEADER).cast()),
            &mut size,
            size,
        )
    };
    read != u32::MAX && !header.hDevice.is_invalid()
}

/// When Windows last received any input.
fn last_input() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is writable and states its size.
    unsafe { GetLastInputInfo(&mut info) }
        .as_bool()
        .then_some(info.dwTime)
}

fn is_unseen(input_at: u32, seen_at: u32) -> bool {
    (input_at.wrapping_sub(seen_at) as i32) > LIVENESS_MS as i32
}

fn listen_forever(ready: &mpsc::Sender<HarnessResult<()>>) -> HarnessResult<()> {
    let hooks = Cell::new(Some(Hooks::install()?));
    hear_devices()?;
    // SAFETY: The thread raises its own priority and starts a timer that sends it messages.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        SetTimer(None, 0, LIVENESS_MS, None);
    }
    let _ = ready.send(Ok(()));
    let mut message = MSG::default();
    // SAFETY: `message` is writable, and the loop ends with the thread.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        let input_at = match message.message {
            WM_INPUT if is_from_device(&message) => Some(message.time),
            WM_TIMER => last_input(),
            _ => None,
        };
        if let Some(input_at) = input_at {
            if is_unseen(input_at, SEEN_AT.load(Ordering::SeqCst)) {
                SEEN_AT.store(input_at, Ordering::SeqCst);
                tell(Seen::UNSEEN);
                drop(hooks.take());
                hooks.set(Hooks::install().ok());
                SEEN_AT.store(input_at, Ordering::SeqCst);
            }
        }
        // SAFETY: The message came from this queue.
        unsafe { DispatchMessageW(&message) };
    }
    Ok(())
}

fn start() -> HarnessResult<()> {
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    if *running {
        return Ok(());
    }
    let (ready, started) = mpsc::channel();
    thread::Builder::new()
        .name("lattice-input-watch".into())
        .spawn(move || {
            let ended = listen_forever(&ready);
            let _ = ready.send(ended);
        })
        .map_err(|error| HarnessError::internal(format!("spawn the input watch: {error}")))?;
    started
        .recv()
        .map_err(|_| HarnessError::internal("the input watch ended while starting"))??;
    *running = true;
    Ok(())
}

/// Stops the handler when it goes away.
#[derive(Debug)]
pub struct WatchGuard(u64);

impl Drop for WatchGuard {
    fn drop(&mut self) {
        HANDLERS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, _)| *id != self.0);
    }
}

/// Calls `handler` for every key, button and wheel event until the guard is
/// dropped. The handler holds up all input, so it must return at once.
pub fn listen(handler: impl Fn(Seen) + Send + Sync + 'static) -> HarnessResult<WatchGuard> {
    start()?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    HANDLERS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .push((id, Arc::new(handler)));
    Ok(WatchGuard(id))
}

/// Engages `switch` when `chord` is pressed, whoever presses it.
pub fn register_hotkey(switch: AtomicKillSwitch, chord: KeyChord) -> HarnessResult<WatchGuard> {
    listen(move |seen| {
        if seen.act == Act::Down {
            if let Some(now) = input::chord_now(seen.key) {
                switch.on_key(&chord, now.key_code, now.flags);
            }
        }
    })
}

/// Reports the marker of every press and turn of the wheel. Moving the pointer
/// or letting go is no sign that a person took over.
pub fn watch_person(watch: InputWatch) -> HarnessResult<WatchGuard> {
    listen(move |seen| {
        if seen.act != Act::Up {
            watch(seen.marker);
        }
    })
}

/// The last press or release.
pub(crate) struct LastInput {
    last: Arc<Mutex<Option<Seen>>>,
    _watch: WatchGuard,
}

impl LastInput {
    pub(crate) fn watch() -> HarnessResult<Self> {
        let last = Arc::new(Mutex::new(None));
        let kept = last.clone();
        let watch = listen(move |seen| {
            if seen.act != Act::Wheel {
                *kept.lock().unwrap_or_else(PoisonError::into_inner) = Some(seen);
            }
        })?;
        Ok(Self {
            last,
            _watch: watch,
        })
    }

    pub(crate) fn get(&self) -> Option<Seen> {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_input_well_after_the_last_hook_call_is_unseen() {
        assert!(!is_unseen(1_000, 1_000));
        assert!(!is_unseen(1_100, 1_000));
        assert!(is_unseen(1_101, 1_000));
        assert!(!is_unseen(900, 1_000));
        assert!(is_unseen(200, u32::MAX));
    }
}
