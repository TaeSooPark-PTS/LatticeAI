//! The screens of this computer, in the logical pixels that iced uses for windows.

use lattice_ui_core::window::Area;

#[cfg(not(target_os = "linux"))]
pub fn all() -> Vec<Area> {
    let scale = |factor: f32| {
        if cfg!(windows) && factor > 0.0 {
            factor
        } else {
            1.0
        }
    };
    display_info::DisplayInfo::all()
        .unwrap_or_default()
        .iter()
        .map(|screen| {
            let scale = scale(screen.scale_factor);
            Area {
                x: screen.x as f32 / scale,
                y: screen.y as f32 / scale,
                width: screen.width as f32 / scale,
                height: screen.height as f32 / scale,
            }
        })
        .collect()
}

/// Window managers of Linux keep a window on a screen themselves, and Wayland never tells where
/// one is.
#[cfg(target_os = "linux")]
pub fn all() -> Vec<Area> {
    const FAR: f32 = 100_000.0;
    vec![Area {
        x: -FAR,
        y: -FAR,
        width: 2.0 * FAR,
        height: 2.0 * FAR,
    }]
}
