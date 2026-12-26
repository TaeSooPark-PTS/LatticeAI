//! Windows asks nobody before a program reads or drives the desktop. What it
//! refuses, like a window of an administrator, it refuses window by window.

use lattice_control_core::permissions::{TccReport, TccState};

pub fn report() -> TccReport {
    TccReport {
        accessibility: TccState::Granted,
        screen_recording: TccState::Granted,
    }
}
