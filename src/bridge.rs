//! The `Bridge`: glaze-hud's one connection to GlazeWM's IPC, on its own thread.
//!
//! It subscribes to the spec's events, re-queries the monitors tree after each one, and hands
//! every new `Snapshot` to its sink in order. It sends commands from its command channel on the
//! same connection and hands over each reply before any snapshot the command caused. When the
//! socket drops or GlazeWM isn't running yet, it retries with backoff until `application_exiting`
//! arrives.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::io::ErrorKind;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tracing::{debug, info, warn};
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

/// How long a read waits before the bridge checks its command channel again.
const POLL: Duration = Duration::from_millis(20);

/// How long a query or subscription waits for its reply before the bridge reconnects.
const DEADLINE: Duration = Duration::from_secs(3);

/// What the bridge reports.
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeEvent {
    /// A fresh picture of GlazeWM, after connecting or after an event.
    Snapshot(Snapshot),
    /// The actual file loaded by GlazeWM, from `user_config_changed`.
    UserConfigChanged(PathBuf),
    /// GlazeWM's reply to a command from the command channel, delivered before any snapshot the
    /// command caused. A command that got no reply because the connection was down or dropped
    /// fails with a message saying so.
    CommandReply {
        /// The command as sent on the channel, without the `command ` prefix.
        command: String,
        /// `Err` carries GlazeWM's error message.
        result: Result<(), String>,
    },
    /// GlazeWM is exiting (`application_exiting`); the bridge has stopped.
    Exiting,
}

/// The IPC URL: `URL_ENV` when set, otherwise `DEFAULT_URL`.
pub fn url_from_env() -> String {
    std::env::var(URL_ENV).unwrap_or_else(|_| DEFAULT_URL.to_string())
}

/// Where one command's reply goes besides the sink: `Err` carries GlazeWM's error message.
pub type Reply = Sender<Result<(), String>>;

/// A command for the command channel (without the `command ` prefix, e.g. `focus --workspace 3`)
/// and, for a caller waiting on that one command, where its reply goes.
pub type Request = (String, Option<Reply>);

/// Starts the bridge thread for `url`. `sink` gets every event in order, on the bridge thread.
/// Returns the command channel and the thread, which ends after `BridgeEvent::Exiting` or once
/// every sender of the command channel is gone.
pub fn spawn(
    url: String,
    mut sink: impl FnMut(BridgeEvent) + Send + 'static,
) -> Result<(Sender<Request>, JoinHandle<()>)> {
    let (commands, queued) = channel::<Request>();
    let thread = thread::Builder::new()
        .name("glaze-hud-bridge".into())
        .spawn(move || {
            let mut backoff = MIN_BACKOFF;
            loop {
                let mut pending = Vec::new();
                let Err(e) = session(&url, &queued, &mut pending, &mut sink, &mut backoff);
                // Commands in flight, or queued while disconnected, will never get a reply.
                for request in pending.into_iter().chain(queued.try_iter()) {
                    answer(request, Err("not connected to GlazeWM".into()), &mut sink);
                }
                match e.downcast_ref::<End>() {
                    Some(End::Exiting) => {
                        info!("GlazeWM is exiting");
                        sink(BridgeEvent::Exiting);
                        return;
                    }
                    Some(End::Stopped) => return info!("the bridge stops: nothing can send it commands"),
                    None => debug!("GlazeWM IPC unavailable, retrying in {backoff:?}: {e:#}"),
                }
                // Waits out the backoff, failing commands sent meanwhile, until the senders are gone.
                let until = Instant::now() + backoff;
                loop {
                    match queued.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        Ok(request) => answer(request, Err("not connected to GlazeWM".into()), &mut sink),
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return info!("the bridge stops while disconnected"),
                    }
                }
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        })
        .context("spawn bridge thread")?;
    Ok((commands, thread))
}

/// Hands `result` to the caller waiting on `request`, if any, and to the sink.
fn answer((command, reply): Request, result: Result<(), String>, sink: &mut dyn FnMut(BridgeEvent)) {
    if let Some(reply) = reply {
        let _ = reply.send(result.clone());
    }
    sink(BridgeEvent::CommandReply { command, result });
}

/// Why the bridge stops instead of reconnecting.
#[derive(Debug)]
enum End {
    /// GlazeWM announced `application_exiting`.
    Exiting,
    /// Every sender of the command channel is gone, so glaze-hud is quitting.
    Stopped,
}

impl std::fmt::Display for End {
    /// Describes the stop.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            End::Exiting => "GlazeWM is exiting",
            End::Stopped => "the command channel closed",
        })
    }
}

impl std::error::Error for End {}

/// Runs one connection until it fails or stops for good (an `End` error). Commands sent but
/// not yet answered stay in `pending` for the caller to fail.
fn session(
    url: &str,
    queued: &Receiver<Request>,
    pending: &mut Vec<Request>,
    sink: &mut dyn FnMut(BridgeEvent),
    backoff: &mut Duration,
) -> Result<Infallible> {
    let (ws, _) = tungstenite::connect(url).with_context(|| format!("connect to {url}"))?;
    if let MaybeTlsStream::Plain(stream) = ws.get_ref() {
        stream.set_read_timeout(Some(POLL)).context("set read timeout")?;
    }
    info!("connected to GlazeWM at {url}");
    let mut conn = Conn { ws, events: VecDeque::new(), pending, sink };
    // Subscribe before querying so nothing that happens in between is missed.
    conn.ask(&format!("sub -e {EVENTS}"))?;
    let mut snapshot = Snapshot::from_monitors(&conn.ask("query monitors")?["monitors"], conn.paused()?);
    // Only a working session resets the backoff, so a GlazeWM that accepts but then fails keeps it.
    *backoff = MIN_BACKOFF;
    (conn.sink)(BridgeEvent::Snapshot(snapshot.clone()));
    loop {
        let event = conn.next_event(queued)?;
        match event["eventType"].as_str().unwrap_or_default() {
            "pause_changed" => {
                snapshot.paused = match event["isPaused"].as_bool() {
                    Some(paused) => paused,
                    None => conn.paused()?,
                }
            }
            kind => {
                if kind == "user_config_changed"
                    && let Some(path) = event["configPath"].as_str()
                {
                    (conn.sink)(BridgeEvent::UserConfigChanged(PathBuf::from(path)));
                }
                snapshot = Snapshot::from_monitors(&conn.ask("query monitors")?["monitors"], snapshot.paused);
            }
        }
        (conn.sink)(BridgeEvent::Snapshot(snapshot.clone()));
    }
}

/// An open IPC socket, events read while waiting for a reply, and commands awaiting theirs.
struct Conn<'a> {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    events: VecDeque<Value>,
    pending: &'a mut Vec<Request>,
    sink: &'a mut dyn FnMut(BridgeEvent),
}

impl Conn<'_> {
    /// Sends `request` and returns its reply's `data`, queueing events that arrive first. Gives
    /// up after `DEADLINE`, so a GlazeWM that stops answering gets a fresh connection.
    fn ask(&mut self, request: &str) -> Result<Value> {
        self.ws.send(Message::text(request)).with_context(|| format!("send {request:?}"))?;
        let deadline = Instant::now() + DEADLINE;
        loop {
            if let Some(mut reply) = self.read()?
                && reply["clientMessage"] == request
            {
                if reply["success"] != true {
                    bail!("GlazeWM rejected {request:?}: {}", reply["error"]);
                }
                return Ok(reply["data"].take());
            }
            ensure!(Instant::now() < deadline, "GlazeWM didn't answer {request:?} within {DEADLINE:?}");
        }
    }

    /// Queries whether GlazeWM is paused (`query paused` replies with a bare boolean).
    fn paused(&mut self) -> Result<bool> {
        let data = self.ask("query paused")?;
        Ok(data.as_bool().unwrap_or_else(|| {
            warn!("query paused returned {data}, not a boolean; assuming not paused");
            false
        }))
    }

    /// The next event, queued or read from the socket, sending queued commands while waiting.
    /// Ends the session with `End::Stopped` once every sender of `queued` is gone.
    fn next_event(&mut self, queued: &Receiver<Request>) -> Result<Value> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Ok(event);
            }
            loop {
                let request = match queued.try_recv() {
                    Ok(request) => request,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => bail!(End::Stopped),
                };
                let frame = format!("command {}", request.0);
                self.pending.push(request);
                self.ws.send(Message::text(&frame)).with_context(|| format!("send {frame:?}"))?;
            }
            self.read()?;
        }
    }

    /// Reads one message, or `None` when the read times out. Queues events, ends the session on
    /// `application_exiting`, delivers command replies, and returns any other reply.
    fn read(&mut self) -> Result<Option<Value>> {
        let text = match self.ws.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) => bail!("GlazeWM closed the connection"),
            Ok(_) => return Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Ok(None);
            }
            Err(e) => return Err(e).context("read from GlazeWM"),
        };
        let mut msg: Value = serde_json::from_str(&text).context("parse GlazeWM message")?;
        if msg["messageType"] == "event_subscription" {
            let event = msg["data"].take();
            // Handled as soon as it's read, so a socket closing mid-query can't swallow it.
            if event["eventType"] == "application_exiting" {
                bail!(End::Exiting);
            }
            self.events.push_back(event);
            return Ok(None);
        }
        let command = msg["clientMessage"].as_str().and_then(|m| m.strip_prefix("command "));
        // GlazeWM answers in order, so a reply goes to the oldest request with its text.
        if let Some(i) = command.and_then(|c| self.pending.iter().position(|p| p.0 == c)) {
            let request = self.pending.remove(i);
            let result = match msg["success"] == true {
                true => Ok(()),
                false => Err(msg["error"].as_str().unwrap_or("command failed").to_string()),
            };
            answer(request, result, self.sink);
            return Ok(None);
        }
        Ok(Some(msg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_glazewm::{FakeGlazeWm, monitor, workspace};
    use serde_json::json;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Instant;

    /// One monitor with workspaces 1 and 2, `focused` holding focus.
    fn monitors(focused: &str) -> Vec<Value> {
        let ws = ["1", "2"].iter().map(|&n| workspace(n, n == focused, n == focused, vec![])).collect();
        vec![monitor("m", "D", (0, 0, 1920, 1080), true, ws)]
    }

    /// Starts a bridge against `fake`, its events on a channel.
    fn start(fake: &FakeGlazeWm) -> (Sender<Request>, JoinHandle<()>, Receiver<BridgeEvent>) {
        let (tx, rx) = channel();
        let (commands, thread) = spawn(fake.url(), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        (commands, thread, rx)
    }

    /// Receives bridge events until `last` matches one, returning all of them.
    fn until(rx: &Receiver<BridgeEvent>, last: impl Fn(&BridgeEvent) -> bool) -> Vec<BridgeEvent> {
        let mut seen = Vec::new();
        while !seen.last().is_some_and(&last) {
            seen.push(rx.recv_timeout(Duration::from_secs(5)).expect("bridge event"));
        }
        seen
    }

    /// Whether `e` is a snapshot with workspace `name` focused.
    fn focused(e: &BridgeEvent, name: &str) -> bool {
        matches!(e, BridgeEvent::Snapshot(s) if s.focused_workspace().is_some_and(|w| w.name == name))
    }

    #[test]
    fn a_command_reply_comes_before_the_snapshot_its_event_caused() {
        let fake = FakeGlazeWm::start();
        fake.set_monitors(monitors("1"));
        let (commands, _, rx) = start(&fake);
        until(&rx, |e| focused(e, "1"));
        // Like GlazeWM, the fake emits the command's event before its reply.
        fake.set_monitors(monitors("2"));
        fake.script_request("command focus --workspace 2", vec![json!({"eventType": "workspace_activated"})], false);
        commands.send(("focus --workspace 2".into(), None)).unwrap();
        let seen = until(&rx, |e| focused(e, "2"));
        let reply = BridgeEvent::CommandReply { command: "focus --workspace 2".into(), result: Ok(()) };
        assert_eq!(seen[seen.len() - 2], reply, "{seen:?}");
    }

    #[test]
    fn a_rejected_command_reports_its_error_to_its_caller_and_the_sink() {
        let fake = FakeGlazeWm::start();
        fake.set_monitors(monitors("1"));
        fake.script_command("wm-reload-config", Err("bad config".into()));
        let (commands, _, rx) = start(&fake);
        until(&rx, |e| matches!(e, BridgeEvent::Snapshot(_)));
        let (reply_tx, replies) = channel();
        commands.send(("wm-reload-config".into(), None)).unwrap();
        commands.send(("wm-reload-config".into(), Some(reply_tx))).unwrap();
        let reply = BridgeEvent::CommandReply { command: "wm-reload-config".into(), result: Err("bad config".into()) };
        until(&rx, |e| *e == reply);
        assert_eq!(replies.recv_timeout(Duration::from_secs(5)), Ok(Err("bad config".into())));
        assert!(replies.try_recv().is_err(), "one reply per request");
    }

    #[test]
    fn stops_once_nothing_can_send_it_commands() {
        let wait = |thread: JoinHandle<()>| {
            let began = Instant::now();
            while !thread.is_finished() && began.elapsed() < Duration::from_secs(3) {
                thread::sleep(Duration::from_millis(10));
            }
            thread.is_finished()
        };
        let fake = FakeGlazeWm::start();
        fake.set_monitors(monitors("1"));
        let (commands, thread, rx) = start(&fake);
        until(&rx, |e| matches!(e, BridgeEvent::Snapshot(_)));
        drop(commands);
        assert!(wait(thread), "connected");
        let (commands, thread, _rx) = start(&FakeGlazeWm::reserve());
        drop(commands);
        assert!(wait(thread), "disconnected");
    }

    #[test]
    fn a_query_without_a_reply_gives_up_and_reconnects() {
        let fake = FakeGlazeWm::start();
        fake.script_silence("query monitors");
        let _bridge = start(&fake);
        let began = Instant::now();
        while fake.frames().iter().filter(|f| f.starts_with("sub -e")).count() < 2 {
            assert!(began.elapsed() < DEADLINE + Duration::from_secs(2), "still waiting on the first query");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn exiting_mid_query_stops_the_bridge() {
        let fake = FakeGlazeWm::start();
        fake.set_monitors(monitors("1"));
        let (_commands, thread, rx) = start(&fake);
        until(&rx, |e| matches!(e, BridgeEvent::Snapshot(_)));
        // GlazeWM announces its exit and closes while `query monitors` is outstanding.
        fake.script_request("query monitors", vec![json!({"eventType": "application_exiting"})], true);
        fake.push_event(json!({"eventType": "workspace_activated"}));
        until(&rx, |e| *e == BridgeEvent::Exiting);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Err(RecvTimeoutError::Disconnected));
        assert!(thread.is_finished());
    }

    #[test]
    fn failing_initialization_keeps_backing_off() {
        let fake = FakeGlazeWm::start();
        // Every handshake succeeds, but GlazeWM hangs up on the first query.
        fake.script_request("query monitors", vec![], true);
        let _bridge = start(&fake);
        let began = Instant::now();
        thread::sleep(Duration::from_secs(1));
        let attempts = fake.frames().iter().filter(|f| f.starts_with("sub -e")).count();
        // Backoff of 100, 200, 400 ms allows about 4 attempts in a second; no backoff allows ~10.
        assert!(attempts <= 5, "{attempts} attempts in {:?}", began.elapsed());
    }
}
