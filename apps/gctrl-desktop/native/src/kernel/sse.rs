//! Server-sent events from the kernel (`/api/sessions/stream`,
//! `/api/sessions/{id}/stream`). Rule 6 of desktop-gpui.md § Kernel Client:
//! on disconnect the reader reconnects after 1 s with `Last-Event-ID`; a
//! `replay_gap` event tells the view to refetch its list.

use super::client::KernelClient;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{AsyncApp, Context, Task};
use std::io::BufRead;
use std::sync::Arc;
use std::time::Duration;

pub const RECONNECT_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub id: Option<String>,
    /// `message` when the server sent no `event:` field.
    pub event: String,
    pub data: String,
}

impl SseEvent {
    pub fn is_replay_gap(&self) -> bool {
        self.event == "replay_gap"
    }
}

/// Incremental SSE parser (WHATWG event-stream rules, without `retry`).
#[derive(Default)]
pub struct Parser {
    id: Option<String>,
    event: Option<String>,
    data: Vec<String>,
}

impl Parser {
    /// Feed one line without its terminator. Returns an event on the blank
    /// line that ends it.
    pub fn line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            if self.data.is_empty() && self.event.is_none() {
                return None;
            }
            let ev = SseEvent {
                id: self.id.clone(),
                event: self.event.take().unwrap_or_else(|| "message".into()),
                data: std::mem::take(&mut self.data).join("\n"),
            };
            return Some(ev);
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "id" if !value.contains('\0') => self.id = Some(value.to_string()),
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
        None
    }

    /// The last `id` seen, sent as `Last-Event-ID` on reconnect.
    pub fn last_id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

/// Parse a whole body; used by tests and recorded fixtures.
pub fn parse_all(text: &str) -> Vec<SseEvent> {
    let mut p = Parser::default();
    let mut out: Vec<SseEvent> = text
        .lines()
        .filter_map(|l| p.line(l.trim_end_matches('\r')))
        .collect();
    out.extend(p.line(""));
    out
}

/// Read `path` until the subscriber goes away, reconnecting after 1 s with
/// the last event id. Runs on its own thread because the read blocks; it
/// checks for a dropped subscriber after every line, heartbeats included.
fn read_loop(client: Arc<dyn KernelClient>, path: String, tx: mpsc::UnboundedSender<SseEvent>) {
    let mut parser = Parser::default();
    loop {
        if tx.is_closed() {
            return;
        }
        if let Ok(mut body) = client.stream(&path, parser.last_id()) {
            let mut line = String::new();
            loop {
                line.clear();
                match body.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        // Heartbeat comments arrive every 15 s, so a dropped
                        // subscriber is noticed within one of them.
                        if tx.is_closed() {
                            return;
                        }
                        let l = line.trim_end_matches(['\n', '\r']);
                        if let Some(ev) = parser.line(l)
                            && tx.unbounded_send(ev).is_err()
                        {
                            return;
                        }
                    }
                }
            }
        }
        std::thread::sleep(RECONNECT_DELAY);
    }
}

/// Subscribe the entity to an SSE path. Events arrive on the foreground
/// executor; dropping the task ends the subscription.
pub fn subscribe<E: 'static>(
    cx: &mut Context<E>,
    path: impl Into<String>,
    on_event: impl Fn(&mut E, SseEvent, &mut Context<E>) + 'static,
) -> Task<()> {
    let client = super::client(cx);
    let path = path.into();
    let (tx, mut rx) = mpsc::unbounded();
    std::thread::Builder::new()
        .name("gctrl-sse".into())
        .spawn(move || read_loop(client, path, tx))
        .ok();
    cx.spawn(async move |this, cx: &mut AsyncApp| {
        while let Some(ev) = rx.next().await {
            if this.update(cx, |this, cx| on_event(this, ev, cx)).is_err() {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_events_ids_and_multiline_data() {
        let text = ": keep-alive\n\nid: 7\nevent: span\ndata: {\"a\":1}\n\ndata: one\ndata: two\n\nevent: replay_gap\ndata: {}\n\n";
        let evs = parse_all(text);
        assert_eq!(evs.len(), 3);
        assert_eq!(
            evs[0],
            SseEvent {
                id: Some("7".into()),
                event: "span".into(),
                data: "{\"a\":1}".into()
            }
        );
        assert_eq!(evs[1].event, "message");
        assert_eq!(evs[1].data, "one\ntwo");
        // The id persists across events until the server sends a new one.
        assert_eq!(evs[1].id.as_deref(), Some("7"));
        assert!(evs[2].is_replay_gap());
    }

    #[test]
    fn a_comment_or_blank_line_alone_is_not_an_event() {
        assert!(parse_all(":ping\n\n\n").is_empty());
    }
}
