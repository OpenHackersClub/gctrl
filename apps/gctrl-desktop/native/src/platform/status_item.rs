//! Menu-bar status item with the prevent-sleep menu. Rules: desktop-gpui.md
//! § Status item. [`build`] ports `apps/gctrl-desktop/src/main/tray-menu.ts`
//! and its tests; [`StatusItem`] owns the NSStatusItem through `tray-icon`
//! and `muda`, whose menu events arrive on GPUI's run loop.

use crate::kernel::{self, api::power};
use crate::platform::power::PowerAssertion;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, AsyncApp, Context, Entity, Task};
use std::time::Duration;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub const REFRESH_EVERY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedWindow {
    pub label: &'static str,
    pub duration: Duration,
}

pub const TIMED: [TimedWindow; 2] = [
    TimedWindow {
        label: "1 hour",
        duration: Duration::from_secs(60 * 60),
    },
    TimedWindow {
        label: "4 hours",
        duration: Duration::from_secs(4 * 60 * 60),
    },
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuState {
    pub awake: bool,
    pub supported: bool,
    pub timed_label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Toggle,
    Timed(usize),
    Open,
    Quit,
}

impl TrayAction {
    pub fn id(self) -> String {
        match self {
            TrayAction::Toggle => "toggle".into(),
            TrayAction::Timed(i) => format!("timed:{i}"),
            TrayAction::Open => "open".into(),
            TrayAction::Quit => "quit".into(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "toggle" => Some(TrayAction::Toggle),
            "open" => Some(TrayAction::Open),
            "quit" => Some(TrayAction::Quit),
            _ => id
                .strip_prefix("timed:")
                .and_then(|i| i.parse().ok())
                .filter(|i: &usize| *i < TIMED.len())
                .map(TrayAction::Timed),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Disabled(String),
    Separator,
    Check {
        action: TrayAction,
        label: String,
        checked: bool,
    },
    Item {
        action: TrayAction,
        label: String,
    },
}

/// The menu, top to bottom.
pub fn build(state: &MenuState) -> Vec<Entry> {
    let mut items = Vec::new();
    if !state.supported {
        items.push(Entry::Disabled(
            "Kernel power unavailable — using app fallback".into(),
        ));
        items.push(Entry::Separator);
    }
    if let (true, Some(label)) = (state.awake, &state.timed_label) {
        items.push(Entry::Disabled(format!("Awake for {label}")));
        items.push(Entry::Separator);
    }
    items.push(Entry::Check {
        action: TrayAction::Toggle,
        label: "Keep Mac awake".into(),
        checked: state.awake,
    });
    for (i, t) in TIMED.iter().enumerate() {
        items.push(Entry::Item {
            action: TrayAction::Timed(i),
            label: format!("Awake for {}", t.label),
        });
    }
    items.push(Entry::Separator);
    items.push(Entry::Item {
        action: TrayAction::Open,
        label: "Open gctrl".into(),
    });
    items.push(Entry::Item {
        action: TrayAction::Quit,
        label: "Quit gctrl".into(),
    });
    items
}

pub fn tooltip(state: &MenuState) -> &'static str {
    if state.awake {
        "gctrl — keeping your Mac awake"
    } else {
        "gctrl — Mac can sleep"
    }
}

fn native_menu(entries: &[Entry]) -> Menu {
    let menu = Menu::new();
    for e in entries {
        let _ = match e {
            Entry::Disabled(label) => menu.append(&MenuItem::new(label, false, None)),
            Entry::Separator => menu.append(&PredefinedMenuItem::separator()),
            Entry::Check {
                action,
                label,
                checked,
            } => menu.append(&CheckMenuItem::with_id(
                action.id(),
                label,
                true,
                *checked,
                None,
            )),
            Entry::Item { action, label } => {
                menu.append(&MenuItem::with_id(action.id(), label, true, None))
            }
        };
    }
    menu
}

fn tray_image() -> Option<Icon> {
    let bytes = include_bytes!("../../assets/tray-template@2x.png");
    let decoder = png::Decoder::new(std::io::Cursor::new(&bytes[..]));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    Icon::from_rgba_with_scale(buf, info.width, info.height, 2.0).ok()
}

pub struct StatusItem {
    tray: Option<TrayIcon>,
    state: MenuState,
    local: PowerAssertion,
    timer: Option<Task<()>>,
    _refresh: Task<()>,
    _events: Task<()>,
    pending: Option<Task<()>>,
    open_main_window: fn(&mut App),
}

impl StatusItem {
    /// Create the status item and start listening for its menu events.
    pub fn install(open_main_window: fn(&mut App), cx: &mut App) -> Entity<StatusItem> {
        let (tx, mut rx) = mpsc::unbounded::<String>();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let _ = tx.unbounded_send(e.id.0);
        })));
        cx.new(|cx| {
            let events = cx.spawn(async move |this, cx: &mut AsyncApp| {
                while let Some(id) = rx.next().await {
                    let Some(action) = TrayAction::from_id(&id) else {
                        continue;
                    };
                    if this
                        .update(cx, |s: &mut StatusItem, cx| s.handle(action, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let refresh = kernel::poll(cx, REFRESH_EVERY, |s: &mut StatusItem, cx| s.refresh(cx));
            let state = MenuState {
                awake: false,
                supported: true,
                timed_label: None,
            };
            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(native_menu(&build(&state))))
                .with_tooltip(tooltip(&state))
                .with_icon_templated(tray_image().unwrap_or_else(|| {
                    Icon::from_rgba(vec![0; 4 * 16 * 16], 16, 16).expect("blank icon")
                }))
                .build()
                .map_err(|e| log::error!("status item: {e}"))
                .ok();
            StatusItem {
                tray,
                state,
                local: PowerAssertion::default(),
                timer: None,
                _refresh: refresh,
                _events: events,
                pending: None,
                open_main_window,
            }
        })
    }

    pub fn state(&self) -> &MenuState {
        &self.state
    }

    fn rebuild(&mut self) {
        if let Some(tray) = &self.tray {
            tray.set_menu(Some(Box::new(native_menu(&build(&self.state)))));
            let _ = tray.set_tooltip(Some(tooltip(&self.state)));
        }
    }

    fn handle(&mut self, action: TrayAction, cx: &mut Context<Self>) {
        match action {
            TrayAction::Toggle => self.apply_awake(!self.state.awake, cx),
            TrayAction::Timed(i) => {
                let t = TIMED[i];
                self.apply_awake(true, cx);
                self.state.timed_label = Some(t.label.to_string());
                self.timer = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
                    cx.background_executor().timer(t.duration).await;
                    this.update(cx, |s, cx| {
                        s.timer = None;
                        s.apply_awake(false, cx);
                    })
                    .ok();
                }));
                self.rebuild();
            }
            TrayAction::Open => (self.open_main_window)(cx),
            TrayAction::Quit => cx.quit(),
        }
    }

    /// Prefer the kernel; fall back to the app's own assertion.
    fn apply_awake(&mut self, enable: bool, cx: &mut Context<Self>) {
        if !enable {
            self.timer = None;
            self.state.timed_label = None;
        }
        self.pending = Some(kernel::run(
            cx,
            move |k| power::set(k, enable),
            move |s: &mut StatusItem, result, cx| {
                match result {
                    Ok(status) if status.supported => {
                        // The kernel is authoritative; never hold both.
                        s.local.release();
                        s.state.supported = true;
                        s.state.awake = status.active;
                    }
                    _ => {
                        s.state.supported = false;
                        if enable {
                            s.local.acquire();
                        } else {
                            s.local.release();
                        }
                        s.state.awake = enable;
                    }
                }
                s.rebuild();
                cx.notify();
            },
        ));
    }

    /// Reconcile with the kernel (external toggles, kernel restarts). Keeps a
    /// timed label set from this menu.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pending = Some(kernel::run(
            cx,
            power::status,
            |s: &mut StatusItem, result, cx| {
                match result {
                    Ok(status) if status.supported => {
                        s.local.release();
                        s.state.supported = true;
                        s.state.awake = status.active;
                    }
                    _ => {
                        s.state.supported = false;
                        s.state.awake = s.local.is_held();
                    }
                }
                if !s.state.awake {
                    s.state.timed_label = None;
                    s.timer = None;
                }
                s.rebuild();
                cx.notify();
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(items: &[Entry]) -> Vec<String> {
        items
            .iter()
            .map(|e| match e {
                Entry::Disabled(l) => format!("({l})"),
                Entry::Separator => "---".into(),
                Entry::Check { label, checked, .. } => {
                    format!("[{}] {label}", if *checked { "x" } else { " " })
                }
                Entry::Item { label, .. } => label.clone(),
            })
            .collect()
    }

    fn state(awake: bool, supported: bool, timed: Option<&str>) -> MenuState {
        MenuState {
            awake,
            supported,
            timed_label: timed.map(str::to_string),
        }
    }

    #[test]
    fn reflects_the_awake_state_in_the_checkbox() {
        assert_eq!(
            labels(&build(&state(false, true, None)))[0],
            "[ ] Keep Mac awake"
        );
        assert_eq!(
            labels(&build(&state(true, true, None)))[0],
            "[x] Keep Mac awake"
        );
    }

    #[test]
    fn offers_each_preset_timed_window_then_open_and_quit() {
        assert_eq!(
            labels(&build(&state(false, true, None))),
            [
                "[ ] Keep Mac awake",
                "Awake for 1 hour",
                "Awake for 4 hours",
                "---",
                "Open gctrl",
                "Quit gctrl"
            ]
        );
    }

    #[test]
    fn shows_the_active_timed_window_only_when_awake() {
        let active = labels(&build(&state(true, true, Some("4 hours"))));
        assert_eq!(active[0], "(Awake for 4 hours)");
        assert_eq!(active[1], "---");
        let inactive = labels(&build(&state(false, true, Some("4 hours"))));
        assert_eq!(inactive[0], "[ ] Keep Mac awake");
    }

    #[test]
    fn surfaces_the_local_fallback_hint_when_the_kernel_is_unsupported() {
        let items = build(&state(false, false, None));
        assert_eq!(
            items[0],
            Entry::Disabled("Kernel power unavailable — using app fallback".into())
        );
        assert_eq!(items[1], Entry::Separator);
    }

    #[test]
    fn wires_each_entry_to_an_action() {
        let actions: Vec<TrayAction> = build(&state(false, true, None))
            .into_iter()
            .filter_map(|e| match e {
                Entry::Check { action, .. } | Entry::Item { action, .. } => Some(action),
                _ => None,
            })
            .collect();
        assert_eq!(
            actions,
            [
                TrayAction::Toggle,
                TrayAction::Timed(0),
                TrayAction::Timed(1),
                TrayAction::Open,
                TrayAction::Quit
            ]
        );
        for a in actions {
            assert_eq!(TrayAction::from_id(&a.id()), Some(a));
        }
        assert_eq!(TrayAction::from_id("timed:9"), None);
    }

    #[test]
    fn describes_the_current_state() {
        assert_eq!(
            tooltip(&state(true, true, None)),
            "gctrl — keeping your Mac awake"
        );
        assert_eq!(tooltip(&state(false, true, None)), "gctrl — Mac can sleep");
    }

    #[test]
    fn the_template_icon_decodes() {
        assert!(tray_image().is_some());
    }
}
