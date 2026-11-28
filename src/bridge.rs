//! The `Bridge`: glaze-hud's one connection to GlazeWM's IPC, on its own thread.
//!
//! It subscribes to the spec's events, re-queries the monitors tree after each one, and hands
//! every new `Snapshot` to its sink in order. When the socket drops or GlazeWM isn't running yet,
//! it retries with backoff until `application_exiting` arrives.

use std::collections::VecDeque;
use std::net::TcpStream;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tracing::{debug, info};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::snapshot::Snapshot;

/// GlazeWM's default IPC address.
pub const DEFAULT_URL: &str = "ws://127.0.0.1:6123";

/// The environment variable that overrides `DEFAULT_URL`.
pub const URL_ENV: &str = "GLAZE_HUD_IPC_URL";

/// The events the bridge subscribes to (the spec's list).
const EVENTS: &str = "workspace_activated workspace_deactivated workspace_updated focus_changed \
    focused_container_moved window_managed window_unmanaged monitor_added monitor_removed \
    monitor_updated pause_changed user_config_changed application_exiting";

/// The first retry delay, doubled after each failed attempt up to `MAX_BACKOFF`.
const MIN_BACKOFF: Duration = Duration::from_millis(100);

/// The longest wait between connection attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(2);

/// What the bridge reports.
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeEvent {
    /// A fresh picture of GlazeWM, after connecting or after an event.
    Snapshot(Snapshot),
    /// The actual file loaded by GlazeWM, from `user_config_changed`.
    UserConfigChanged(PathBuf),
    /// GlazeWM is exiting (`application_exiting`); the bridge has stopped.
    Exiting,
}

/// The IPC URL: `URL_ENV` when set, otherwise `DEFAULT_URL`.
pub fn url_from_env() -> String {
    std::env::var(URL_ENV).unwrap_or_else(|_| DEFAULT_URL.to_string())
}

/// Starts the bridge thread for `url`. `sink` gets every event in order, on the bridge thread.
/// The thread ends after `BridgeEvent::Exiting`.
pub fn spawn(url: String, mut sink: impl FnMut(BridgeEvent) + Send + 'static) -> Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("glaze-hud-bridge".into())
        .spawn(move || {
            let mut backoff = MIN_BACKOFF;
            loop {
                match session(&url, &mut sink, &mut backoff) {
                    Ok(()) => return,
                    Err(e) => debug!("GlazeWM IPC unavailable, retrying in {backoff:?}: {e:#}"),
                }
                thread::sleep(backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        })
        .context("spawn bridge thread")
}

/// Runs one connection until it fails (`Err`) or GlazeWM exits (`Ok`).
fn session(url: &str, sink: &mut impl FnMut(BridgeEvent), backoff: &mut Duration) -> Result<()> {
    let (ws, _) = tungstenite::connect(url).with_context(|| format!("connect to {url}"))?;
    info!("connected to GlazeWM at {url}");
    *backoff = MIN_BACKOFF;
    let mut conn = Conn { ws, events: VecDeque::new() };
    // Subscribe before querying so nothing that happens in between is missed.
    conn.ask(&format!("sub -e {EVENTS}"))?;
    let mut snapshot = Snapshot::from_monitors(&conn.ask("query monitors")?["monitors"], conn.paused()?);
    sink(BridgeEvent::Snapshot(snapshot.clone()));
    loop {
        let event = conn.next_event()?;
        match event["eventType"].as_str().unwrap_or_default() {
            "application_exiting" => {
                info!("GlazeWM is exiting");
                sink(BridgeEvent::Exiting);
                return Ok(());
            }
            "pause_changed" => snapshot.paused = conn.paused()?,
            kind => {
                if kind == "user_config_changed"
                    && let Some(path) = event["configPath"].as_str()
                {
                    sink(BridgeEvent::UserConfigChanged(PathBuf::from(path)));
                }
                snapshot = Snapshot::from_monitors(&conn.ask("query monitors")?["monitors"], snapshot.paused);
            }
        }
        sink(BridgeEvent::Snapshot(snapshot.clone()));
    }
}

/// An open IPC socket plus events read while waiting for a reply.
struct Conn {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    events: VecDeque<Value>,
}

impl Conn {
    /// Sends `request` and returns its reply's `data`, queueing events that arrive first.
    fn ask(&mut self, request: &str) -> Result<Value> {
        self.ws.send(Message::text(request)).with_context(|| format!("send {request:?}"))?;
        loop {
            let mut msg = self.read()?;
            match msg["messageType"].as_str() {
                Some("event_subscription") => self.events.push_back(msg["data"].take()),
                Some("client_response") if msg["clientMessage"] == request => {
                    if msg["success"] != true {
                        bail!("GlazeWM rejected {request:?}: {}", msg["error"]);
                    }
                    return Ok(msg["data"].take());
                }
                _ => {}
            }
        }
    }

    /// Queries whether GlazeWM is paused.
    fn paused(&mut self) -> Result<bool> {
        Ok(self.ask("query paused")?["paused"].as_bool().unwrap_or(false))
    }

    /// The next event, queued or read from the socket.
    fn next_event(&mut self) -> Result<Value> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Ok(event);
            }
            let mut msg = self.read()?;
            if msg["messageType"] == "event_subscription" {
                return Ok(msg["data"].take());
            }
        }
    }

    /// Reads the next JSON text frame.
    fn read(&mut self) -> Result<Value> {
        loop {
            match self.ws.read().context("read from GlazeWM")? {
                Message::Text(text) => return serde_json::from_str(&text).context("parse GlazeWM message"),
                Message::Close(_) => bail!("GlazeWM closed the connection"),
                _ => {}
            }
        }
    }
}
