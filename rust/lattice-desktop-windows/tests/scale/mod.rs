//! Changes how large the first monitor shows everything, as the settings of Windows do.

use std::thread;
use std::time::Duration;

use lattice_desktop_windows::display;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
    QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsW, EnumDisplaySettingsW, CDS_TYPE, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
};

const PERCENT: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];
// WHY: Microsoft documents neither number, but the settings of Windows use both.
const READ_SCALE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-3);
const SET_SCALE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-4);

/// Steps are counted from the scale that Windows recommends.
#[repr(C)]
#[derive(Default)]
struct Read {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    least: i32,
    now: i32,
    most: i32,
}

#[repr(C)]
#[derive(Default)]
struct Set {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    step: i32,
}

/// The monitor gets its resolution and scale back when this value goes away.
pub struct Scales {
    path: DISPLAYCONFIG_PATH_INFO,
    before: DEVMODEW,
    known: Read,
}

fn mode(number: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: `mode` is writable and names its size.
    unsafe { EnumDisplaySettingsW(None, number, &mut mode) }
        .as_bool()
        .then_some(mode)
}

fn change(mode: &DEVMODEW) {
    // SAFETY: The mode was read from this monitor.
    let done = unsafe { ChangeDisplaySettingsW(Some(mode), CDS_TYPE(0)) };
    assert_eq!(done, DISP_CHANGE_SUCCESSFUL);
    thread::sleep(Duration::from_secs(2));
}

fn first_path() -> DISPLAYCONFIG_PATH_INFO {
    let (mut paths, mut modes) = (0, 0);
    // SAFETY: Both numbers are writable, and the lists are made as long as they then say.
    unsafe {
        let asked = GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes);
        assert!(asked.is_ok(), "{asked:?}");
        let mut found = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut unused = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let read = QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            found.as_mut_ptr(),
            &mut modes,
            unused.as_mut_ptr(),
            None,
        );
        assert!(read.is_ok(), "{read:?}");
        found[0]
    }
}

impl Scales {
    /// Shows as many pixels as the monitor can, because Windows offers large scales only there.
    pub fn of_first_monitor() -> Self {
        let before = mode(ENUM_CURRENT_SETTINGS).expect("the mode in use");
        let largest = (0..)
            .map_while(|number| mode(ENUM_DISPLAY_SETTINGS_MODE(number)))
            .filter(|mode| mode.dmBitsPerPel == before.dmBitsPerPel)
            .max_by_key(|mode| (mode.dmPelsHeight, mode.dmPelsWidth))
            .expect("a mode");
        println!("{} x {}", largest.dmPelsWidth, largest.dmPelsHeight);
        change(&largest);
        let path = first_path();
        let mut known = Read {
            header: Self::header(&path, READ_SCALE, size_of::<Read>()),
            ..Default::default()
        };
        // SAFETY: The header stands at the start of a structure of the size that it names.
        let read = unsafe { DisplayConfigGetDeviceInfo((&raw mut known).cast()) };
        assert_eq!(read, 0, "the scale cannot be read");
        Self {
            path,
            before,
            known,
        }
    }

    fn header(
        path: &DISPLAYCONFIG_PATH_INFO,
        kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
        size: usize,
    ) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
        DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: kind,
            size: size as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        }
    }

    pub fn offered(&self) -> Vec<u32> {
        let count = usize::try_from(self.known.most - self.known.least).expect("a range") + 1;
        PERCENT.into_iter().take(count).collect()
    }

    pub fn set(&self, percent: u32) {
        let at = PERCENT.iter().position(|known| *known == percent);
        let step =
            i32::try_from(at.expect("a scale of Windows")).expect("small") + self.known.least;
        self.go(step);
        for _ in 0..50 {
            if display::monitors().expect("monitors")[0].dpi * 100 / 96 == percent {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        thread::sleep(Duration::from_millis(500));
    }

    fn go(&self, step: i32) {
        let set = Set {
            header: Self::header(&self.path, SET_SCALE, size_of::<Set>()),
            step,
        };
        // SAFETY: The header stands at the start of a structure of the size that it names.
        let done = unsafe { DisplayConfigSetDeviceInfo((&raw const set).cast()) };
        assert_eq!(done, 0, "the scale cannot be set");
    }
}

impl Drop for Scales {
    fn drop(&mut self) {
        self.go(self.known.now);
        change(&self.before);
    }
}
