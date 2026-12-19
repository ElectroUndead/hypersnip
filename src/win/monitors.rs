//! The monitors: their rectangles in physical pixels of the virtual screen (negative left of or above the primary one), their work
//! areas and their scale. Read for one call at a time, in per-monitor DPI awareness, whatever the thread's own awareness is.

use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::core::BOOL;

use crate::rect::Rect;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub rect: Rect,
    /// The part the taskbar and other app bars leave.
    pub work: Rect,
    pub primary: bool,
    pub dpi: u32,
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: HMONITOR, kind: i32, x: *mut u32, y: *mut u32) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
}

/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
const PER_MONITOR_AWARE_V2: isize = -4;
/// `MDT_EFFECTIVE_DPI`.
const EFFECTIVE_DPI: i32 = 0;

fn rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the address of the Vec `list` passed
    let out = unsafe { &mut *(data.0 as *mut Vec<MonitorInfo>) };
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if unsafe { GetMonitorInfoW(h, &mut mi) }.as_bool() {
        let (mut dx, mut dy) = (96u32, 96u32);
        // (a failure leaves 96: the monitor is then taken at 100 %)
        let _ = unsafe { GetDpiForMonitor(h, EFFECTIVE_DPI, &mut dx, &mut dy) };
        out.push(MonitorInfo { rect: rect(mi.rcMonitor), work: rect(mi.rcWork), primary: mi.dwFlags & 1 != 0, dpi: dx.max(96) });
    }
    BOOL(1)
}

/// Primary first, then left to right.
pub fn list() -> Vec<MonitorInfo> {
    // SAFETY: plain calls; the previous context is put back
    let before = unsafe { SetThreadDpiAwarenessContext(PER_MONITOR_AWARE_V2) };
    let mut v: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut v as *mut Vec<MonitorInfo> as isize));
        SetThreadDpiAwarenessContext(before);
    }
    v.sort_by_key(|m| (!m.primary, m.rect.left, m.rect.top));
    v
}

/// Whether a display the toolkit reports (its bounds in logical pixels of its own scale) is the monitor `m`.
pub fn is_same_display(logical: (f32, f32, f32, f32), m: &MonitorInfo) -> bool {
    let s = m.dpi as f32 / 96.0;
    let (x, y, w, h) = logical_bounds(m.rect, s);
    (logical.0 - x).abs() < 1.5 && (logical.1 - y).abs() < 1.5 && (logical.2 - w).abs() < 1.5 && (logical.3 - h).abs() < 1.5
}

/// A window's bounds in the toolkit's terms: logical pixels of the monitor it is on (physical / scale).
pub fn logical_bounds(rect: Rect, scale: f32) -> (f32, f32, f32, f32) {
    let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    (rect.left as f32 / s, rect.top as f32 / s, rect.width() as f32 / s, rect.height() as f32 / s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_a_primary_monitor_first() {
        let ms = list();
        assert!(!ms.is_empty());
        assert!(ms[0].primary);
        for m in &ms {
            assert!(!m.rect.is_empty() && m.dpi >= 96);
            assert_eq!(m.work.intersect(&m.rect), m.work, "the work area is inside the monitor");
        }
    }

    #[test]
    fn logical_bounds_divide_by_the_scale_and_a_nonsense_scale_is_one() {
        assert_eq!(logical_bounds(Rect::new(-1440, 0, 0, 1080), 1.5), (-960.0, 0.0, 960.0, 720.0));
        assert_eq!(logical_bounds(Rect::new(0, 0, 100, 50), 0.0), (0.0, 0.0, 100.0, 50.0));
    }

    #[test]
    fn a_display_matches_the_monitor_it_is_the_size_of() {
        let m = MonitorInfo { rect: Rect::new(-1440, -560, 0, 2000), work: Rect::default(), primary: false, dpi: 144 };
        assert!(is_same_display((-960.0, -373.3, 960.0, 1706.7), &m));
        assert!(!is_same_display((0.0, 0.0, 1920.0, 1080.0), &m));
    }
}
