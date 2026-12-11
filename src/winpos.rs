//! Where the main window was on the desktop: its top-left corner in screen
//! pixels, saved on exit and used again at start only while it is still on a
//! connected monitor (a laptop taken off its dock opens on its own screen).

/// A monitor's rectangle in screen pixels: left, top, right, bottom.
pub type MonitorRect = [i32; 4];

/// How far into the window (right, down) from its top-left corner a point
/// of the title bar must be on a monitor for the window to be grabbed.
const GRAB: [i32; 2] = [120, 12];

/// The connected monitors (empty when Windows does not say).
pub fn monitors() -> Vec<MonitorRect> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    unsafe extern "system" fn cb(_: HMONITOR, _: HDC, r: *mut RECT, lp: LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(lp.0 as *mut Vec<MonitorRect>) };
        if let Some(r) = unsafe { r.as_ref() } {
            out.push([r.left, r.top, r.right, r.bottom]);
        }
        true.into()
    }
    let mut out: Vec<MonitorRect> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut out as *mut Vec<MonitorRect> as isize));
    }
    out
}

/// The monitor (index into `monitors`) that holds point `pt`.
pub fn monitor_of(pt: [i32; 2], monitors: &[MonitorRect]) -> Option<usize> {
    monitors.iter().position(|m| pt[0] >= m[0] && pt[0] < m[2] && pt[1] >= m[1] && pt[1] < m[3])
}

/// The monitor a window with its top-left corner at `pos` can be grabbed on
/// (a point of its title bar is on it).
pub fn grab_monitor(pos: [i32; 2], monitors: &[MonitorRect]) -> Option<usize> {
    monitor_of([pos[0].saturating_add(GRAB[0]), pos[1].saturating_add(GRAB[1])], monitors)
}

/// The saved position to open at, if it is still on a connected monitor.
pub fn restorable(pos: Option<[i32; 2]>, monitors: &[MonitorRect]) -> Option<[i32; 2]> {
    pos.filter(|p| grab_monitor(*p, monitors).is_some())
}

/// The position to save for a maximized window whose centre is `centre`:
/// the last un-maximized position `normal` when it is on the same monitor
/// (un-maximizing next time puts it back there), else near that monitor's
/// top-left corner.
pub fn for_maximized(normal: Option<[i32; 2]>, centre: [i32; 2], monitors: &[MonitorRect]) -> Option<[i32; 2]> {
    let Some(m) = monitor_of(centre, monitors) else { return normal };
    match normal {
        Some(p) if grab_monitor(p, monitors) == Some(m) => Some(p),
        _ => Some([monitors[m][0] + 40, monitors[m][1] + 40]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESK: [MonitorRect; 2] = [[0, 0, 1920, 1080], [-2560, -200, 0, 1240]];

    #[test]
    fn position_is_used_only_on_a_connected_monitor() {
        assert_eq!(restorable(Some([100, 100]), &DESK), Some([100, 100]));
        assert_eq!(restorable(Some([-2000, 0]), &DESK), Some([-2000, 0]));
        // The left monitor was unplugged.
        assert_eq!(restorable(Some([-2000, 0]), &DESK[..1]), None);
        // The title bar would be above the screen or past its right edge.
        assert_eq!(restorable(Some([100, -40]), &DESK[..1]), None);
        assert_eq!(restorable(Some([1850, 100]), &DESK[..1]), None);
        assert_eq!(restorable(None, &DESK), None);
        assert_eq!(restorable(Some([100, 100]), &[]), None);
    }

    #[test]
    fn maximized_window_keeps_its_monitor() {
        // Un-maximized on the left monitor, maximized there: keep the place.
        assert_eq!(for_maximized(Some([-2000, 100]), [-1280, 520], &DESK), Some([-2000, 100]));
        // Moved to the main monitor and maximized there.
        assert_eq!(for_maximized(Some([-2000, 100]), [960, 540], &DESK), Some([40, 40]));
        assert_eq!(for_maximized(None, [-1280, 520], &DESK), Some([-2520, -160]));
        assert_eq!(for_maximized(Some([5, 5]), [99999, 0], &DESK), Some([5, 5]));
    }
}
