//! The HUD: one click-through overlay per monitor whose capsule lists that monitor's workspaces,
//! a few app icons each and a marker on the displayed one, for a moment after each workspace
//! switch there.
//!
//! Look and motion after Spaceman's HUD (github.com/anomalyco/spaceman, MIT, `agent/src/hud.rs`):
//! a dark rounded capsule, a soft marker that slides to the new workspace, then a short fade.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context;
use rune::raw_window_handle::RawWindowHandle;
use rune::tok::type_;
use rune::{
    AppSpec, Color, Cx, Display, El, Pixels, Tx, Waker, WindowHandle, WindowOptions, WindowSpec,
    WindowsWindowOptions, col, el, row, text,
};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW, WS_EX_LAYERED,
};

use crate::icons::{self, Icons};
use crate::settings::HudPosition;
use crate::snapshot::{Monitor, Snapshot};

/// Seconds the capsule stays fully visible after a trigger.
pub const VISIBLE: f64 = 1.2;
/// Seconds the capsule takes to fade out after that.
pub const FADE: f64 = 0.25;
/// Seconds the marker takes to slide to the new workspace.
const SLIDE: f64 = 0.22;
/// A workspace cell's width and height in points.
const CELL: (f32, f32) = (84.0, 52.0);
/// Space between cells, and around them inside the capsule.
const GAP: f32 = 4.0;
/// App icon side in points.
const ICON: f32 = 18.0;
/// App icons shown per workspace before "+N".
const MAX_ICONS: usize = 3;
/// Points between the capsule and the work area's edge.
const MARGIN: f32 = 24.0;

/// What one monitor's HUD is told to show, shared between the app state and the HUD's window.
#[derive(Clone, Default)]
pub struct HudFeed(Arc<Mutex<Feed>>);

/// The inside of a `HudFeed`.
#[derive(Default)]
struct Feed {
    /// How many times the HUD was told to show.
    shows: u64,
    /// The latest monitor and position to show, and when it was told to.
    latest: Option<(Monitor, HudPosition, Instant)>,
    /// Wakes the HUD's window, once it runs.
    waker: Option<Waker>,
}

impl HudFeed {
    /// Shows `monitor`'s capsule at `position`, restarting its timer, and wakes the HUD's window.
    pub fn show(&self, monitor: Monitor, position: HudPosition) {
        let waker = {
            let mut feed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            feed.shows += 1;
            feed.latest = Some((monitor, position, Instant::now()));
            feed.waker.clone()
        };
        waker.iter().for_each(|wake| wake());
    }

    /// The latest show and its age in seconds, when there was one after the `seen`th. The age
    /// keeps an overlay opened again for a changed monitor from replaying an expired show.
    fn since(&self, seen: u64) -> Option<(u64, Monitor, HudPosition, f64)> {
        let feed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (monitor, position, at) = feed.latest.clone().filter(|_| feed.shows != seen)?;
        Some((feed.shows, monitor, position, at.elapsed().as_secs_f64()))
    }
}

/// Every monitor's HUD feed, and in the app the overlay windows that show them.
#[derive(Default)]
pub struct Huds {
    /// Feeds by GlazeWM monitor id.
    feeds: HashMap<String, HudFeed>,
    /// Open overlays by monitor id, with the rectangle each was opened for; `None` when headless.
    overlays: Option<HashMap<String, Overlay>>,
}

/// What an overlay was opened for: its monitor's rectangle, and its display's work area and scale.
type Fit = ((i64, i64, i64, i64), ((i32, i32), (u32, u32)), f64);

/// An open overlay: what it was opened for, and its window.
type Overlay = (Fit, WindowHandle);

impl Huds {
    /// HUDs that open an overlay window per monitor.
    pub fn native() -> Self {
        Self { overlays: Some(HashMap::new()), ..Self::default() }
    }

    /// The feed of the monitor with GlazeWM id `monitor_id`.
    pub fn feed(&mut self, monitor_id: &str) -> HudFeed {
        self.feeds.entry(monitor_id.to_string()).or_default().clone()
    }

    /// Shows `monitor`'s HUD at `position`, restarting its timer.
    pub fn show(&mut self, monitor: Monitor, position: HudPosition) {
        self.feed(&monitor.id).show(monitor, position);
    }

    /// Opens an overlay for each of `snapshot`'s monitors that lacks one, and reopens or closes
    /// those whose monitor is gone or whose display changed. Does nothing when headless.
    pub fn sync(&mut self, snapshot: &Snapshot) {
        let Some(overlays) = &mut self.overlays else { return };
        // Read each time: moving the taskbar changes a work area under an unchanged monitor.
        let displays = rune::displays();
        overlays.retain(|id, (opened_for, window)| {
            let keep = snapshot.monitors.iter().any(|m| m.id == *id && fit(m, &displays).is_some_and(|(f, _)| f == *opened_for));
            if !keep {
                window.close();
            }
            keep
        });
        for monitor in &snapshot.monitors {
            if overlays.contains_key(&monitor.id) {
                continue;
            }
            let Some((opened_for, display)) = fit(monitor, &displays) else {
                tracing::warn!("no display matches GlazeWM monitor {} at {:?}", monitor.id, monitor.rect);
                continue;
            };
            let feed = self.feeds.entry(monitor.id.clone()).or_default().clone();
            overlays.insert(monitor.id.clone(), (opened_for, rune::open_window(overlay(&monitor.id, display, feed))));
        }
    }
}

/// What an overlay for `monitor` would be opened for now, and the display it would cover.
fn fit<'a>(monitor: &Monitor, displays: &'a [Display]) -> Option<(Fit, &'a Display)> {
    let display = display_for(monitor, displays)?;
    Some(((monitor.rect, display.work_area(), display.scale), display))
}

/// The Rune display with `monitor`'s physical rectangle.
pub fn display_for<'a>(monitor: &Monitor, displays: &'a [Display]) -> Option<&'a Display> {
    let (x, y, w, h) = monitor.rect;
    displays.iter().find(|d| {
        (i64::from(d.position.0), i64::from(d.position.1)) == (x, y)
            && (i64::from(d.size.0), i64::from(d.size.1)) == (w, h)
    })
}

/// The spec of a transparent, click-through, never-activated overlay covering `display`, kept
/// out of the taskbar and Alt-Tab, showing `feed`.
pub fn overlay(monitor_id: &str, display: &Display, feed: HudFeed) -> WindowSpec<Hud> {
    let ((_, work_y), (_, work_h)) = display.work_area();
    let (top, height) = (display.position.1, display.size.1 as i32);
    let scale = display.scale.max(1.0) as f32;
    let insets = ((work_y - top) as f32 / scale, (top + height - work_y - work_h as i32) as f32 / scale);
    let options = WindowOptions::overlay(display)
        .windows(WindowsWindowOptions::default().no_activate(true).tool_window(true));
    let (at, px) = (display.position, display.size);
    tracing::debug!("HUD overlay for monitor {monitor_id} at {at:?}, {px:?} px, insets {insets:?} pt");
    let id = monitor_id.to_string();
    WindowSpec::from_app(format!("hud:{monitor_id}"), app(feed, insets))
        .configured_options(options)
        .on_created(move |window| {
            compose_overlay(&id, &window);
        })
}

/// Composes a newly created overlay (see `compose_layered`), logging how that went, and returns
/// its Win32 window when it worked.
pub fn compose_overlay(monitor_id: &str, window: &WindowHandle) -> Option<HWND> {
    let hwnd = window.with_raw_handle(|h| match h.as_raw() {
        RawWindowHandle::Win32(w) => Some(HWND(w.hwnd.get() as *mut _)),
        _ => None,
    });
    let Some(hwnd) = hwnd.ok().flatten() else {
        tracing::warn!("HUD overlay for monitor {monitor_id} has no Win32 window");
        return None;
    };
    match compose_layered(hwnd) {
        Ok(()) => tracing::debug!("HUD overlay for monitor {monitor_id} created, layered and composed"),
        Err(e) => {
            tracing::warn!("HUD overlay for monitor {monitor_id} stays invisible: {e:#}");
            return None;
        }
    }
    Some(hwnd)
}

/// Gives `hwnd` opaque layered attributes so Windows composes it.
///
/// winit makes a click-through window `WS_EX_LAYERED` but never sets its layered attributes, and
/// Windows never composes a layered window without them: the overlay drew every frame and none
/// reached the screen. Opaque attributes leave the content's own alpha as its only transparency,
/// as Rune's own overlays do.
pub fn compose_layered(hwnd: HWND) -> anyhow::Result<()> {
    // SAFETY: style and attribute changes on a live window of this thread; a stale `hwnd` fails.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).context("set layered attributes")
    }
}

/// One monitor's HUD window state.
pub struct Hud {
    /// Where the shows come from.
    feed: HudFeed,
    /// The feed's show count last taken.
    seen: u64,
    /// The monitor as of the latest show.
    monitor: Option<Monitor>,
    /// Where the capsule sits.
    position: HudPosition,
    /// The frame clock reading when the latest show was told, while the capsule is up.
    shown_at: Option<f64>,
    /// The marker's cell position when its slide started, and when that was.
    slide: (f32, f64),
    /// The frame clock now.
    now: f64,
    /// Points to keep clear at the top and bottom: the work area's edges.
    insets: (f32, f32),
    /// App icons by process name.
    icons: Icons,
    /// Their pixels, uploaded once each, and a fallback tile's letter.
    pixels: HashMap<String, (Pixels, Option<char>)>,
}

impl Hud {
    /// A hidden HUD showing `feed`, keeping `insets` (top, bottom) points clear.
    fn new(feed: HudFeed, insets: (f32, f32)) -> Self {
        Self {
            feed,
            seen: 0,
            monitor: None,
            position: HudPosition::default(),
            shown_at: None,
            slide: (0.0, 0.0),
            now: 0.0,
            insets,
            icons: Icons::new(48),
            pixels: HashMap::new(),
        }
    }

    /// The marker's position in cells at time `t`, easing out towards the displayed workspace.
    fn marker(&self, t: f64) -> f32 {
        let to = self.monitor.as_ref().map_or(0.0, displayed);
        let p = ((t - self.slide.1) / SLIDE).clamp(0.0, 1.0) as f32;
        self.slide.0 + (to - self.slide.0) * (1.0 - (1.0 - p).powi(3))
    }
}

impl Default for Hud {
    /// A hidden HUD with a feed nobody shows.
    fn default() -> Self {
        Self::new(HudFeed::default(), (0.0, 0.0))
    }
}

/// The index of `monitor`'s displayed workspace.
fn displayed(monitor: &Monitor) -> f32 {
    monitor.workspaces.iter().position(|w| w.is_displayed).unwrap_or(0) as f32
}

/// The HUD app for one monitor: shows `feed`, keeping `insets` (top, bottom) points clear.
pub fn app(feed: HudFeed, insets: (f32, f32)) -> rune::App<Hud> {
    let spec = AppSpec { poll: Some(poll), setup: Some(setup), ..AppSpec::new("glaze-hud HUD", (960.0, 180.0), Hud::default, view) };
    rune::App::new(spec).init(move || Hud::new(feed, insets))
}

/// Lets the feed wake this window.
fn setup(hud: &mut Hud, waker: Waker) {
    hud.feed.0.lock().unwrap_or_else(PoisonError::into_inner).waker = Some(waker);
}

/// Takes new shows and runs the timer from the frame clock `t`.
fn poll(hud: &mut Hud, t: f64, tx: &mut Tx) -> bool {
    hud.now = t;
    let shown = hud.feed.since(hud.seen);
    if let Some((seen, monitor, position, age)) = shown.clone() {
        let from = if hud.monitor.is_some() { hud.marker(t) } else { displayed(&monitor) };
        for window in monitor.workspaces.iter().flat_map(|w| &w.windows) {
            if !hud.pixels.contains_key(&window.process_name) {
                let icon = hud.icons.get(window.handle as isize, &window.process_name);
                let pixels = Pixels::new();
                pixels.set(icon.width, icon.height, icon.rgba.clone());
                hud.pixels.insert(window.process_name.clone(), (pixels, icon.letter));
            }
        }
        let shown = monitor.workspaces.iter().find(|w| w.is_displayed).map(|w| w.label().to_string());
        tracing::debug!("HUD shows on monitor {} at {position:?}: workspace {shown:?}", monitor.id);
        (hud.seen, hud.position, hud.slide) = (seen, position, (from, t));
        hud.monitor = Some(monitor);
        hud.shown_at = Some(t - age);
    }
    match hud.shown_at {
        Some(at) if t - at < VISIBLE + FADE => {
            tx.wake_after(Duration::ZERO);
            true
        }
        Some(_) => {
            tracing::debug!("HUD hides on monitor {}", hud.monitor.as_ref().map_or("?", |m| m.id.as_str()));
            hud.shown_at = None;
            true
        }
        None => shown.is_some(),
    }
}

/// The overlay's view: the capsule at the top or bottom while it is up, otherwise nothing.
pub fn view(hud: &Hud, _: &mut Cx<Hud>) -> El {
    let root = col().w_full().h_full().items_center().pt(hud.insets.0 + MARGIN).pb(hud.insets.1 + MARGIN);
    let root = match hud.position {
        HudPosition::Top => root.justify_start(),
        HudPosition::Bottom => root.justify_end(),
    };
    let (Some(at), Some(monitor)) = (hud.shown_at, &hud.monitor) else { return root };
    let opacity = 1.0 - ((hud.now - at - VISIBLE) / FADE).clamp(0.0, 1.0) as f32;
    tracing::debug!("HUD frame on monitor {} at {:.3} s, opacity {opacity:.2}", monitor.id, hud.now - at);
    let white = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let marker = el()
        .key("marker")
        .size(CELL.0, CELL.1)
        .radius(12.0)
        .fill(white.alpha(0.16))
        .pin(Some(hud.marker(hud.now) * (CELL.0 + GAP)), Some(0.0), None, None);
    let mut cells = row().gap(GAP);
    for w in &monitor.workspaces {
        let mut seen = HashSet::new();
        let apps: Vec<_> = w.windows.iter().map(|win| win.process_name.as_str()).filter(|p| seen.insert(*p)).collect();
        let mut icons = row().gap(3.0).items_center();
        for process in apps.iter().take(MAX_ICONS) {
            let key = format!("icon:{}:{process}", w.name);
            icons = icons.child(match hud.pixels.get(*process) {
                Some((pixels, letter)) => icons::tile(key, pixels, *letter, ICON),
                None => el().key(key).size(ICON, ICON),
            });
        }
        if apps.len() > MAX_ICONS {
            let more = format!("+{}", apps.len() - MAX_ICONS);
            icons = icons.child(text(more).key(format!("more:{}", w.name)).font(type_::LABEL).color(white.alpha(0.7)));
        }
        let label = text(w.label()).key(format!("workspace-label:{}", w.name)).font(type_::TITLE).color(white);
        cells = cells.child(col().key(format!("workspace:{}", w.name)).size(CELL.0, CELL.1).center().gap(4.0).child(label).child(icons));
    }
    let capsule = el()
        .key("hud")
        .padding(GAP)
        .radius(CELL.1 / 2.0 + GAP)
        .fill(Color { r: 0.08, g: 0.08, b: 0.09, a: 0.82 })
        .shadow(6.0, 18.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.35 })
        .opacity(opacity)
        .child(el().child(marker).child(cells));
    root.child(capsule)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_glazewm::{monitor, window, workspace};
    use rune::{Env, Runtime};
    use serde_json::json;

    /// Monitor `m` with workspaces 1 to 3, `shown` displayed, and every app in `apps` on 1.
    fn screen(shown: &str, apps: &[&str]) -> Monitor {
        let ws = ["1", "2", "3"].map(|n| {
            let windows = if n == "1" { apps.iter().enumerate().map(|(i, p)| window(i as u64, p, p, false)).collect() } else { vec![] };
            workspace(n, n == shown, n == shown, windows)
        });
        Snapshot::from_monitors(&json!([monitor("m", "D", (0, 0, 1920, 1080), true, ws.to_vec())]), false).monitors[0].clone()
    }

    /// A headless HUD on `feed`.
    fn runtime(feed: &HudFeed) -> Runtime<Hud> {
        let mut rt = app(feed.clone(), (0.0, 0.0)).headless_runtime((960.0, 180.0), Env::default());
        rt.frame(0.0);
        rt
    }

    /// The rect of the element keyed `key`, if laid out.
    fn rect(rt: &Runtime<Hud>, key: &str) -> Option<[f32; 4]> {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect)
    }

    #[test]
    fn icons_are_deduplicated_and_capped_with_a_count_of_the_rest() {
        let feed = HudFeed::default();
        let mut rt = runtime(&feed);
        feed.show(screen("1", &["chrome", "code", "chrome", "slack", "zoom", "obs"]), HudPosition::Bottom);
        rt.frame(0.05);
        for app in ["chrome", "code", "slack"] {
            assert!(rect(&rt, &format!("icon:1:{app}")).is_some(), "{app}");
        }
        assert!(rect(&rt, "icon:1:zoom").is_none());
        let more = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("more:1")).and_then(|e| e.text);
        assert_eq!(more.as_deref(), Some("+2"));
    }

    #[test]
    fn the_marker_slides_to_the_new_workspace() {
        let feed = HudFeed::default();
        let mut rt = runtime(&feed);
        let centre = |rt: &Runtime<Hud>, key| rect(rt, key).map(|r| r[0] + r[2] / 2.0).unwrap();
        feed.show(screen("1", &[]), HudPosition::Bottom);
        rt.frame(0.05);
        assert!((centre(&rt, "marker") - centre(&rt, "workspace:1")).abs() < 1.0);
        feed.show(screen("3", &[]), HudPosition::Bottom);
        rt.frame(0.05);
        rt.frame(0.05);
        let midway = centre(&rt, "marker");
        assert!(centre(&rt, "workspace:1") + 1.0 < midway && midway < centre(&rt, "workspace:3") - 1.0);
        for _ in 0..10 {
            rt.frame(0.05);
        }
        assert!((centre(&rt, "marker") - centre(&rt, "workspace:3")).abs() < 1.0);
    }

    #[test]
    fn the_capsule_sits_at_the_bottom_or_top_per_settings() {
        let feed = HudFeed::default();
        let mut rt = runtime(&feed);
        feed.show(screen("1", &[]), HudPosition::Bottom);
        rt.frame(0.05);
        let [_, y, _, h] = rect(&rt, "hud").unwrap();
        assert!((y + h - (180.0 - MARGIN)).abs() < 1.0, "bottom: {y} + {h}");
        feed.show(screen("1", &[]), HudPosition::Top);
        rt.frame(0.05);
        assert!((rect(&rt, "hud").unwrap()[1] - MARGIN).abs() < 1.0);
    }

    #[test]
    fn a_click_through_overlay_gets_the_layered_attributes_windows_needs_to_compose_it() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetLayeredWindowAttributes, LAYERED_WINDOW_ATTRIBUTES_FLAGS, WS_EX_TRANSPARENT, WS_POPUP,
        };
        // What winit makes of a click-through overlay: layered, never shown, no attributes.
        // SAFETY: a system window class and no parent; the window is destroyed below.
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_LAYERED | WS_EX_TRANSPARENT, windows::core::w!("STATIC"), None, WS_POPUP, 0, 0, 1, 1, None, None, None, None)
        }
        .unwrap();
        let attributes = || {
            let (mut alpha, mut flags) = (0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
            // SAFETY: `alpha` and `flags` outlive the call on the live `hwnd`.
            unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)) }.ok().map(|_| (alpha, flags))
        };
        assert_eq!(attributes(), None, "Windows composes no layered window in this state");
        compose_layered(hwnd).unwrap();
        assert_eq!(attributes(), Some((255, LWA_ALPHA)));
        // SAFETY: `hwnd` was created above on this thread and is not used afterwards.
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn an_overlay_opened_again_does_not_replay_an_expired_show() {
        let feed = HudFeed::default();
        feed.show(screen("2", &[]), HudPosition::Bottom);
        // The monitor changed long after the show, so its overlay opens again on a stale feed.
        if let Some(latest) = feed.0.lock().unwrap().latest.as_mut() {
            latest.2 = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
        }
        let mut rt = runtime(&feed);
        rt.frame(0.05);
        assert!(rect(&rt, "hud").is_none());
        feed.show(screen("1", &[]), HudPosition::Bottom);
        rt.frame(0.05);
        assert!(rect(&rt, "hud").is_some(), "a new show still shows");
    }

    #[test]
    fn an_app_without_an_icon_shows_its_letter() {
        let feed = HudFeed::default();
        let mut rt = runtime(&feed);
        feed.show(screen("1", &["obsidian"]), HudPosition::Bottom);
        rt.frame(0.05);
        let letter = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("letter:icon:1:obsidian")).and_then(|e| e.text);
        assert_eq!(letter.as_deref(), Some("O"));
    }

    #[test]
    fn monitors_match_displays_by_physical_rectangle() {
        let display = |x, w| Display { id: None, name: None, position: (x, 0), size: (w, 1080), scale: 1.0, primary: false };
        let displays = [display(0, 1920), display(1920, 2560)];
        let m = |x, w| Monitor { id: "m".into(), device_name: String::new(), rect: (x, 0, w, 1080), has_focus: false, workspaces: vec![] };
        assert_eq!(display_for(&m(1920, 2560), &displays), Some(&displays[1]));
        assert_eq!(display_for(&m(1920, 1920), &displays), None);
    }
}
