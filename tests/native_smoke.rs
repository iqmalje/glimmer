//! Native smoke tests of the thin adapters, run on the main thread outside the test harness
//! (`harness = false`) since Rune's event loop needs it: the tray icon, and a real Rune HUD
//! overlay's window styles. Exits 0 once every check passed.

use std::process::exit;
use std::time::Duration;

use glaze_hud::hud::{HudFeed, compose_overlay, overlay};
use glaze_hud::{MenuState, TrayView, tray};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetLayeredWindowAttributes, GetWindowLongPtrW, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

fn main() {
    the_tray_icon_takes_a_view_and_a_menu();
    a_hud_overlay_is_click_through_never_activated_and_out_of_alt_tab();
}

/// Creates the tray icon, shows a workspace on it and updates its menu; dropping it removes it.
fn the_tray_icon_takes_a_view_and_a_menu() {
    let menu = MenuState { show_hud: true, hud_at_top: false, pause_tiling_checked: false };
    let tray = tray::create(&menu, || {}, |_| {}).unwrap_or_else(|e| fail(&format!("create tray icon: {e:#}")));
    tray::show(&tray, &TrayView { label: "2".into(), tooltip: "Workspace 2".into() });
    tray::show_menu(&tray, &MenuState { pause_tiling_checked: true, ..menu });
    println!("tray: created, shows a workspace, menu updated");
}

/// Opens the HUD's overlay on the first display and checks the styles Windows gave it.
fn a_hud_overlay_is_click_through_never_activated_and_out_of_alt_tab() -> ! {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        fail("overlay: never created");
    });
    let ran = rune::try_run_windows_with_args(rune::RunOptions::default(), Vec::<String>::new(), |displays| {
        let Some(display) = displays.first() else {
            println!("overlay: skipped, no display");
            exit(0);
        };
        [overlay("smoke", display, HudFeed::default()).on_created(|window| {
            let hwnd = compose_overlay("smoke", &window).unwrap_or_else(|| fail("overlay: not composed"));
            // SAFETY: reads of a live window's style and attributes, on the thread that owns it.
            let (style, alpha) = unsafe {
                let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                let (mut alpha, mut flags) = (0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
                let alpha = GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).ok().map(|_| (alpha, flags));
                (style, alpha)
            };
            let flags = [(WS_EX_TRANSPARENT, "click-through"), (WS_EX_NOACTIVATE, "no-activate"), (WS_EX_TOOLWINDOW, "tool window"), (WS_EX_LAYERED, "layered")];
            let missing: Vec<_> = flags.iter().filter(|(f, _)| style & f.0 == 0).map(|(_, name)| *name).collect();
            if !missing.is_empty() {
                fail(&format!("overlay: not {}", missing.join(", ")));
            }
            if alpha != Some((255, LWA_ALPHA)) {
                fail(&format!("overlay: layered attributes {alpha:?}"));
            }
            println!("overlay: click-through, no-activate, tool window, composed");
            exit(0);
        })]
    });
    fail(&format!("overlay: the event loop ended first: {ran:?}"))
}

/// Reports `why` and ends the run as failed.
fn fail(why: &str) -> ! {
    eprintln!("native smoke test failed: {why}");
    exit(1)
}
