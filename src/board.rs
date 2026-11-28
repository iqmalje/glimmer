//! The board: running apps on the left, workspaces on the right. Dragging an app onto a workspace,
//! or picking one from the app's menu, assigns it; Save writes the assignments as GlazeWM rules.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};

use rune::tok::{self, type_};
use rune::{AppHandle, Cx, El, Phase, Pixels, col, el, row, text};

use crate::State;
use crate::rules::Assignments;

/// The board window's size in logical points.
pub const SIZE: (f32, f32) = (900.0, 620.0);

/// App icon side in points.
const ICON: f32 = 24.0;
/// Width of the apps column.
const LEFT_W: f32 = 380.0;
/// Height of each column's header.
const HEAD: f32 = 48.0;
/// Height of an app row or a workspace row.
const ROW_H: f32 = 40.0;
/// Space between rows.
const GAP: f32 = 6.0;
/// Pointer travel, in points, below which a release on an app is a click rather than a drop.
const CLICK_SLOP: f32 = 4.0;

/// How the last save went.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Status {
    /// Nothing saved since the board opened.
    #[default]
    Idle,
    /// Saving; waiting for GlazeWM's reply.
    Saving,
    /// The rules are written and GlazeWM reloaded.
    Saved,
    /// The save failed; the file is as it was.
    Failed(String),
}

/// The board's editable state.
pub struct Board {
    /// Assignments as edited, saved by the Save button.
    pub draft: Assignments,
    /// The app whose workspace menu is open.
    pub menu: Option<String>,
    /// How the last save went.
    pub status: Status,
    /// The workspaces the config declares, as (name, label), loaded as the board opens.
    pub configured: Vec<(String, String)>,
    /// This window's own handle, to wake it when a save finishes.
    pub handle: Option<AppHandle<State>>,
    results: Sender<Result<(), String>>,
    finished: Receiver<Result<(), String>>,
}

impl Default for Board {
    /// An empty board.
    fn default() -> Self {
        let (results, finished) = channel();
        Self { draft: Assignments::new(), menu: None, status: Status::Idle, configured: Vec::new(), handle: None, results, finished }
    }
}

impl State {
    /// Loads the managed block's assignments and the configured workspaces into a fresh board,
    /// as the board opens. A save in flight keeps its status, so its outcome still lands.
    pub fn reset_board(&mut self) {
        let file = self.core.rules_file();
        self.board_ui.configured = file.as_ref().ok().and_then(|f| f.workspaces().ok()).unwrap_or_default();
        let loaded = file.and_then(|f| f.read());
        self.board_ui.menu = None;
        let status;
        (self.board_ui.draft, status) = match loaded {
            Ok(draft) => (draft, Status::Idle),
            Err(e) => (Assignments::new(), Status::Failed(format!("{e:#}"))),
        };
        if self.board_ui.status != Status::Saving {
            self.board_ui.status = status;
        }
    }

    /// Starts saving the draft, unless a save is in flight; the outcome lands in
    /// `board_ui.status` through `poll_board`.
    pub fn save_board(&mut self) {
        if self.board_ui.status == Status::Saving {
            return;
        }
        let results = self.board_ui.results.clone();
        let handle = self.board_ui.handle.clone();
        let started = self.core.save_rules(self.board_ui.draft.clone(), move |r| {
            let _ = results.send(r.map_err(|e| format!("{e:#}")));
            if let Some(h) = handle {
                h.update(|s: &mut State, _| s.poll_board());
            }
        });
        self.board_ui.status = match started {
            Ok(()) => Status::Saving,
            Err(e) => Status::Failed(format!("{e:#}")),
        };
    }

    /// Takes a finished save's outcome, if there is one.
    pub fn poll_board(&mut self) {
        if let Ok(result) = self.board_ui.finished.try_recv() {
            self.board_ui.status = result.map_or_else(Status::Failed, |()| Status::Saved);
        }
    }

    /// Every workspace across monitors, left to right, then the configured ones not active now,
    /// as (name, label).
    fn board_workspaces(&self) -> Vec<(String, String)> {
        let mut monitors: Vec<_> = self.core.snapshot().iter().flat_map(|s| &s.monitors).collect();
        monitors.sort_by_key(|m| m.rect.0);
        let mut all: Vec<_> =
            monitors.iter().flat_map(|m| &m.workspaces).map(|w| (w.name.clone(), w.label().to_string())).collect();
        for (name, label) in &self.board_ui.configured {
            if !all.iter().any(|(n, _)| n == name) {
                all.push((name.clone(), label.clone()));
            }
        }
        all
    }

    /// Running apps with their first window's handle, plus assigned apps that aren't running.
    fn board_apps(&self) -> Vec<(String, u64)> {
        let mut apps = BTreeMap::new();
        for m in self.core.snapshot().iter().flat_map(|s| &s.monitors) {
            for win in m.workspaces.iter().flat_map(|w| &w.windows) {
                apps.entry(win.process_name.clone()).or_insert(win.handle);
            }
        }
        for app in self.board_ui.draft.keys() {
            apps.entry(app.clone()).or_insert(0);
        }
        apps.into_iter().collect()
    }
}

/// The workspace under window point (`x`, `y`): rows sit at fixed heights below the header.
fn drop_target(workspaces: &[(String, String)], x: f32, y: f32) -> Option<&str> {
    let slot = (y - HEAD) / (ROW_H + GAP);
    let hit = x > LEFT_W && slot >= 0.0 && slot.fract() * (ROW_H + GAP) < ROW_H;
    workspaces.get(slot as usize).filter(|_| hit).map(|(name, _)| name.as_str())
}

/// Assigns `app` to `workspace`, or clears it; a save in flight keeps its status.
fn assign(state: &mut State, app: &str, workspace: Option<&str>) {
    if state.board_ui.status != Status::Saving {
        state.board_ui.status = Status::Idle;
    }
    match workspace {
        Some(w) => state.board_ui.draft.insert(app.to_owned(), w.to_owned()),
        None => state.board_ui.draft.remove(app),
    };
}

/// The board view.
pub fn view(state: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let workspaces = state.board_workspaces();

    let mut left = col().w(LEFT_W).gap(GAP).child(text("Running apps").font(type_::TITLE).color(t.text).h(HEAD));
    for (app, handle) in state.board_apps() {
        left = left.child(app_row(state, &app, handle));
        if state.board_ui.menu.as_deref() == Some(app.as_str()) {
            // shortcut: one unwrapped row of choices, upgrade to a popup when workspaces overflow it.
            let mut menu = row().gap(4.0).h(ROW_H);
            for (name, label) in &workspaces {
                menu = menu.child(choice(&app, name, label));
            }
            left = left.child(menu.child(choice(&app, "none", "None")));
        }
    }

    let saving = state.board_ui.status == Status::Saving;
    let mut head = row().gap(12.0).h(HEAD).child(text("Workspaces").font(type_::TITLE).color(t.text)).child(
        text(if saving { "Saving…" } else { "Save" })
            .key("save")
            .padding(8.0)
            .radius(8.0)
            .fill(t.press)
            .color(t.text)
            .on_press_tx::<State>(|s, _| {
                if s.board_ui.status != Status::Saving {
                    s.save_board();
                }
            }),
    );
    match &state.board_ui.status {
        Status::Saved => {
            head = head.child(
                text("Saved and reloaded. Open windows of assigned apps may move.")
                    .key("save-ok")
                    .font(type_::BODY)
                    .color(t.text),
            );
        }
        Status::Failed(e) => head = head.child(text(e.clone()).key("save-error").color(t.text)),
        _ => {}
    }
    let mut right = col().w_full().gap(GAP).child(head);
    for (name, label) in &workspaces {
        let mut r = row()
            .key(format!("workspace:{name}"))
            .h(ROW_H)
            .gap(8.0)
            .padding(8.0)
            .radius(8.0)
            .fill(t.card)
            .child(text(label.clone()).font(type_::BODY).color(t.text).w(40.0));
        for app in state.board_ui.draft.iter().filter(|(_, w)| *w == name).map(|(a, _)| a) {
            r = r.child(text(app.clone()).key(format!("assignment:{name}:{app}")).color(t.text));
        }
        right = right.child(r);
    }
    row().w_full().h_full().fill(t.bg).child(left).child(right)
}

/// One draggable app; a click opens its workspace menu.
fn app_row(state: &State, app: &str, handle: u64) -> El {
    let t = tok::theme(true);
    let icon = state.icons.borrow_mut().get(handle as isize, app);
    let pixels = Pixels::new();
    pixels.set(icon.width, icon.height, icon.rgba.clone());
    let assigned = state.board_ui.draft.get(app).map(|w| format!("→ {w}")).unwrap_or_default();
    let name = app.to_owned();
    row()
        .key(format!("app:{app}"))
        .h(ROW_H)
        .gap(8.0)
        .padding(8.0)
        .radius(8.0)
        .fill(t.card)
        .child(el().w(ICON).h(ICON).pixels(&pixels))
        .child(text(app.to_owned()).font(type_::BODY).color(t.text).w(200.0))
        .child(text(assigned).color(t.text))
        .on_drag::<State>(move |s, d, _| {
            if d.phase != Phase::Up || d.cancelled() {
                return;
            }
            if d.dx.abs() < CLICK_SLOP && d.dy.abs() < CLICK_SLOP {
                s.board_ui.menu = (s.board_ui.menu.as_deref() != Some(&name)).then(|| name.clone());
                return;
            }
            let [x, y] = d.window_point();
            let workspaces = s.board_workspaces();
            if let Some(w) = drop_target(&workspaces, x, y).map(str::to_owned) {
                assign(s, &name, Some(&w));
            }
        })
}

/// One entry of an app's menu: a workspace, or `none` to clear.
fn choice(app: &str, workspace: &str, label: &str) -> El {
    let t = tok::theme(true);
    let key = format!("menu:{app}:{workspace}");
    let (app, workspace) = (app.to_owned(), workspace.to_owned());
    text(label.to_owned()).key(key).padding(6.0).radius(6.0).fill(t.press).color(t.text).on_press_tx::<State>(
        move |s, _| {
            assign(s, &app, (workspace != "none").then_some(workspace.as_str()));
            s.board_ui.menu = None;
        },
    )
}
