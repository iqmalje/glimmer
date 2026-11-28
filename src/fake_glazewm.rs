//! Test support: a fake GlazeWM IPC server (see the spec's "GlazeWM IPC contract").
//!
//! Every slice and acceptance test points the bridge at this instead of real GlazeWM. It listens on
//! a free local port, answers queries from a scripted snapshot, acknowledges subscriptions, pushes
//! events, replies to commands as scripted, and records every text frame it receives. Like GlazeWM,
//! `command wm-toggle-pause` flips the paused state and emits `pause_changed` before replying.

use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

/// Builds a monitor container in GlazeWM v3's JSON shape.
pub fn monitor(id: &str, device: &str, rect: (i32, i32, i32, i32), focus: bool, children: Vec<Value>) -> Value {
    json!({"type": "monitor", "id": id, "x": rect.0, "y": rect.1, "width": rect.2, "height": rect.3,
        "deviceName": device, "hasFocus": focus, "children": children})
}

/// Builds a workspace container in GlazeWM v3's JSON shape.
pub fn workspace(name: &str, focus: bool, displayed: bool, children: Vec<Value>) -> Value {
    json!({"type": "workspace", "id": format!("ws-{name}"), "name": name, "displayName": null,
        "hasFocus": focus, "isDisplayed": displayed, "children": children})
}

/// Builds a split container in GlazeWM v3's JSON shape.
pub fn split(id: &str, children: Vec<Value>) -> Value {
    json!({"type": "split", "id": id, "children": children})
}

/// Builds a window container in GlazeWM v3's JSON shape, at `(0, 0)` with zero size.
pub fn window(handle: u64, process: &str, title: &str, focus: bool) -> Value {
    json!({"type": "window", "id": format!("win-{handle}"), "handle": handle, "processName": process,
        "title": title, "hasFocus": focus, "x": 0, "y": 0, "width": 0, "height": 0, "children": []})
}

/// State shared between the fake's handle and its server threads.
#[derive(Default)]
struct Shared {
    monitors: Vec<Value>,
    paused: bool,
    /// Scripted command replies by command text; `Err` carries the error message.
    replies: HashMap<String, Result<(), String>>,
    /// Scripted behaviour by full request text: events to push before replying, and whether to
    /// then drop the connection instead of replying.
    scripts: HashMap<String, (Vec<Value>, bool)>,
    /// Full request texts GlazeWM records but never answers, as if hung.
    silent: Vec<String>,
    frames: Vec<String>,
    /// One entry per live connection: its outgoing queue and subscribed event names.
    conns: Vec<(usize, Sender<String>, Option<Vec<String>>)>,
}


/// A running (or not yet started) fake GlazeWM server.
pub struct FakeGlazeWm {
    addr: SocketAddr,
    shared: Arc<Mutex<Shared>>,
    /// Stop flag of the current listen run; a fresh one per run so old threads stay stopped.
    stop: Mutex<Arc<AtomicBool>>,
}

impl FakeGlazeWm {
    /// Picks a free local port and starts listening on it.
    pub fn start() -> Self {
        let fake = Self::reserve();
        fake.listen();
        fake
    }

    /// Picks a free local port but does not listen yet, so a client can start first.
    pub fn reserve() -> Self {
        let addr = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("free port");
        Self { addr, shared: Arc::default(), stop: Mutex::new(Arc::new(AtomicBool::new(true))) }
    }

    /// The WebSocket URL clients connect to.
    pub fn url(&self) -> String {
        format!("ws://{}", self.addr)
    }

    /// Starts listening on the reserved port (after `reserve` or `stop`).
    pub fn listen(&self) {
        let listener = TcpListener::bind(self.addr).expect("bind reserved port");
        listener.set_nonblocking(true).expect("nonblocking listener");
        let stop = Arc::new(AtomicBool::new(false));
        *self.stop.lock().unwrap() = stop.clone();
        let shared = self.shared.clone();
        thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (shared, stop) = (shared.clone(), stop.clone());
                        thread::spawn(move || serve(stream, shared, stop));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
        });
    }

    /// Stops listening and drops every connection, as if GlazeWM died. `listen` can resume it.
    pub fn stop(&self) {
        self.stop.lock().unwrap().store(true, Ordering::SeqCst);
        self.shared.lock().unwrap().conns.clear();
        // Give the accept thread time to drop its listener so the port is free to rebind.
        thread::sleep(Duration::from_millis(50));
    }

    /// Replaces the monitors tree that `query monitors` returns.
    pub fn set_monitors(&self, monitors: Vec<Value>) {
        self.shared.lock().unwrap().monitors = monitors;
    }

    /// Sets what `query paused` returns.
    pub fn set_paused(&self, paused: bool) {
        self.shared.lock().unwrap().paused = paused;
    }

    /// Scripts the reply to a command, given without its `command ` prefix.
    /// `Err(message)` replies `success: false` with that error. Unscripted commands succeed.
    pub fn script_command(&self, command: &str, reply: Result<(), String>) {
        self.shared.lock().unwrap().replies.insert(command.to_string(), reply);
    }

    /// Scripts `request` (the full frame, e.g. `query monitors`): push `events` before handling
    /// it, then reply as usual or, with `hang_up`, drop the connection without replying.
    pub fn script_request(&self, request: &str, events: Vec<Value>, hang_up: bool) {
        self.shared.lock().unwrap().scripts.insert(request.to_string(), (events, hang_up));
    }

    /// Scripts `request` (the full frame) to get no reply at all, the connection kept open.
    pub fn script_silence(&self, request: &str) {
        self.shared.lock().unwrap().silent.push(request.to_string());
    }

    /// Pushes an event (a JSON object with an `eventType`) to every connection subscribed to it.
    pub fn push_event(&self, event: Value) {
        push(&self.shared.lock().unwrap(), event);
    }

    /// Every text frame received so far, in order, across all connections.
    pub fn frames(&self) -> Vec<String> {
        self.shared.lock().unwrap().frames.clone()
    }

    /// Waits up to 2 s until a frame equal to `frame` was received.
    pub fn wait_for_frame(&self, frame: &str) -> bool {
        for _ in 0..400 {
            if self.frames().iter().any(|f| f == frame) {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }
}

impl Drop for FakeGlazeWm {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The subscription id every `sub` acknowledgement and event carries.
const SUB_ID: &str = "00000000-0000-0000-0000-000000000001";

/// Pushes `event` to every connection in `shared` subscribed to it.
fn push(shared: &Shared, event: Value) {
    let name = event["eventType"].as_str().unwrap_or_default().to_string();
    for (_, tx, subs) in &shared.conns {
        if subs.as_ref().is_some_and(|s| s.contains(&name)) {
            let frame = json!({"messageType": "event_subscription", "subscriptionId": SUB_ID,
                "data": event, "error": null, "success": true});
            let _ = tx.send(frame.to_string());
        }
    }
}

/// Serves one client connection until it closes or the run stops.
fn serve(stream: TcpStream, shared: Arc<Mutex<Shared>>, stop: Arc<AtomicBool>) {
    let Ok(mut ws) = tungstenite::accept(stream) else { return };
    let _ = ws.get_ref().set_nonblocking(true);
    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    let (tx, rx): (Sender<String>, Receiver<String>) = channel();
    shared.lock().unwrap().conns.push((id, tx, None));
    // Sends every queued event. `stop()` clears `conns`, which drops the sender; a disconnected
    // queue ends this client.
    let flush = |ws: &mut WebSocket<TcpStream>| loop {
        match rx.try_recv() {
            Ok(frame) => send(ws, frame)?,
            Err(TryRecvError::Empty) => return Ok(()),
            Err(TryRecvError::Disconnected) => return Err(()),
        }
    };
    while !stop.load(Ordering::SeqCst) {
        if flush(&mut ws).is_err() {
            return;
        }
        match ws.read() {
            Ok(Message::Text(text)) => {
                // Events the request caused go out before its reply, as GlazeWM sends them.
                let reply = handle(&text, id, &shared);
                if flush(&mut ws).is_err() {
                    return;
                }
                let Some(reply) = reply else { return };
                if shared.lock().unwrap().silent.contains(&text.to_string()) {
                    continue;
                }
                if send(&mut ws, reply).is_err() {
                    return;
                }
            }
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return,
        }
    }
}

/// Sends a text frame, retrying while the nonblocking socket is momentarily full.
fn send(ws: &mut WebSocket<TcpStream>, frame: String) -> Result<(), ()> {
    let mut pending = Some(Message::text(frame));
    loop {
        let result = match pending.take() {
            Some(m) => ws.send(m),
            None => ws.flush(),
        };
        match result {
            Ok(()) => return Ok(()),
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(_) => return Err(()),
        }
    }
}

/// Records a request frame, pushes the events it causes and builds its `client_response`, or
/// returns `None` when scripted to hang up.
fn handle(request: &str, id: usize, shared: &Mutex<Shared>) -> Option<String> {
    let mut s = shared.lock().unwrap();
    s.frames.push(request.to_string());
    if let Some((events, hang_up)) = s.scripts.get(request).cloned() {
        events.into_iter().for_each(|e| push(&s, e));
        if hang_up {
            return None;
        }
    }
    let words: Vec<&str> = request.split_whitespace().collect();
    let (data, error) = match words.as_slice() {
        ["query", "monitors"] => (json!({"monitors": s.monitors}), None),
        ["query", "workspaces"] => {
            let workspaces: Vec<Value> = s
                .monitors
                .iter()
                .flat_map(|m| m["children"].as_array().cloned().unwrap_or_default())
                .collect();
            (json!({"workspaces": workspaces}), None)
        }
        ["query", "paused"] => (json!(s.paused), None),
        ["sub", "-e", events @ ..] => {
            let names = events.iter().map(|e| e.to_string()).collect();
            if let Some(c) = s.conns.iter_mut().find(|c| c.0 == id) {
                c.2 = Some(names);
            }
            (json!({"subscriptionId": SUB_ID}), None)
        }
        ["command", "wm-toggle-pause"] => {
            s.paused = !s.paused;
            push(&s, json!({"eventType": "pause_changed", "isPaused": s.paused}));
            (json!({"subjectContainerId": null}), None)
        }
        ["command", rest @ ..] => match s.replies.get(&rest.join(" ")) {
            Some(Err(e)) => (Value::Null, Some(e.clone())),
            _ => (json!({"subjectContainerId": null}), None),
        },
        _ => (Value::Null, Some(format!("Unrecognized request: {request}"))),
    };
    Some(
        json!({"messageType": "client_response", "clientMessage": request, "success": error.is_none(),
            "data": data, "error": error})
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tungstenite::stream::MaybeTlsStream;

    type Client = WebSocket<MaybeTlsStream<TcpStream>>;

    fn connect(fake: &FakeGlazeWm) -> Client {
        tungstenite::connect(fake.url()).expect("connect").0
    }

    fn read(ws: &mut Client) -> Value {
        serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
    }

    fn ask(ws: &mut Client, req: &str) -> Value {
        ws.send(Message::text(req)).unwrap();
        read(ws)
    }

    #[test]
    fn query_monitors_has_v3_shape() {
        let fake = FakeGlazeWm::start();
        fake.set_monitors(vec![monitor(
            "m1",
            "DISPLAY1",
            (0, 0, 1920, 1080),
            true,
            vec![workspace("1", true, true, vec![split("s1", vec![window(42, "chrome", "Tab", true)])])],
        )]);
        let mut ws = connect(&fake);
        let reply = ask(&mut ws, "query monitors");
        assert_eq!(reply["messageType"], "client_response");
        assert_eq!(reply["clientMessage"], "query monitors");
        assert_eq!(reply["success"], true);
        assert!(reply["error"].is_null());
        let mon = &reply["data"]["monitors"][0];
        assert_eq!(mon["type"], "monitor");
        assert_eq!(mon["deviceName"], "DISPLAY1");
        assert_eq!(mon["width"], 1920);
        assert_eq!(mon["hasFocus"], true);
        let w = &mon["children"][0];
        assert_eq!(w["type"], "workspace");
        assert_eq!(w["name"], "1");
        assert_eq!(w["isDisplayed"], true);
        let win = &w["children"][0]["children"][0];
        assert_eq!(win["type"], "window");
        assert_eq!(win["processName"], "chrome");
        assert_eq!(win["handle"], 42);

        let reply = ask(&mut ws, "query workspaces");
        assert_eq!(reply["data"]["workspaces"][0]["name"], "1");
        fake.set_paused(true);
        assert_eq!(ask(&mut ws, "query paused")["data"], true);
    }

    #[test]
    fn sub_then_events_are_pushed_and_filtered() {
        let fake = FakeGlazeWm::start();
        let mut ws = connect(&fake);
        let ack = ask(&mut ws, "sub -e workspace_activated focus_changed");
        assert_eq!(ack["success"], true);
        assert!(ack["data"]["subscriptionId"].is_string());
        fake.push_event(json!({"eventType": "pause_changed", "isPaused": true}));
        fake.push_event(json!({"eventType": "focus_changed"}));
        let ev = read(&mut ws);
        assert_eq!(ev["messageType"], "event_subscription");
        assert_eq!(ev["data"]["eventType"], "focus_changed");
        assert_eq!(ev["subscriptionId"], ack["data"]["subscriptionId"]);
    }

    #[test]
    fn commands_reply_as_scripted_and_frames_are_recorded_in_order() {
        let fake = FakeGlazeWm::start();
        fake.script_command("wm-reload-config", Err("bad config".into()));
        let mut ws = connect(&fake);
        assert_eq!(ask(&mut ws, "command focus --workspace 3")["success"], true);
        let bad = ask(&mut ws, "command wm-reload-config");
        assert_eq!(bad["success"], false);
        assert_eq!(bad["error"], "bad config");
        assert_eq!(fake.frames(), ["command focus --workspace 3", "command wm-reload-config"]);
    }

    #[test]
    fn can_start_late_and_stop_mid_session() {
        let fake = FakeGlazeWm::reserve();
        assert!(tungstenite::connect(fake.url()).is_err());
        fake.listen();
        let mut ws = connect(&fake);
        assert_eq!(ask(&mut ws, "query paused")["success"], true);
        fake.stop();
        assert!(ws.send(Message::text("query paused")).and_then(|_| ws.read()).is_err());
        assert!(tungstenite::connect(fake.url()).is_err());
        fake.listen();
        let mut ws = connect(&fake);
        assert_eq!(ask(&mut ws, "query paused")["success"], true);
    }
}
