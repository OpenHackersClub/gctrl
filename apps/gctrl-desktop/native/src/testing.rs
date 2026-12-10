//! Helpers for `#[gpui_kit::test]` view tests: a window with the app's
//! theme and a `FakeKernel` installed as the kernel.

use crate::kernel::{Kernel, fake::FakeKernel};
use gpui_kit::base::Root;
use gpui_kit::{
    App, AppContext as _, Bounds, Entity, Point, Render, TestAppContext, Window, WindowBounds,
    WindowHandle, WindowOptions, px, size,
};
use std::sync::Arc;

/// Initialize components, theme and menus' actions, and install `fake`.
pub fn init(cx: &mut TestAppContext, fake: Arc<FakeKernel>) {
    cx.update(|cx| {
        crate::ui::preinit(cx);
        gpui_kit::init(cx);
        crate::ui::init(cx);
        Kernel::install(fake, cx);
    });
}

/// Open a 1280×820 test window whose content `build` returns.
pub fn open<V: Render>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> (WindowHandle<Root>, Entity<V>) {
    let opening = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(1280.), px(820.)),
                })),
                ..Default::default()
            },
            cx,
            build,
        )
    });
    let (window, content) = cx
        .foreground_executor()
        .block_test(opening)
        .expect("open test window");
    (window.downcast::<Root>().expect("Base Root"), content)
}

/// `open` for a view built with `cx.new`.
pub fn open_view<V: Render + 'static>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut gpui_kit::Context<V>) -> V + 'static,
) -> (WindowHandle<Root>, Entity<V>) {
    open(cx, |window, cx| cx.new(|cx| build(window, cx)))
}

/// One request a [`StubServer`] received.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
}

/// A loopback HTTP/1.1 server for transport tests. `answer` maps each
/// request to a status and a body; every request is logged.
pub struct StubServer {
    pub port: u16,
    seen: Arc<std::sync::Mutex<Vec<Seen>>>,
}

impl StubServer {
    pub fn start(answer: impl Fn(&Seen) -> (u16, String) + Send + 'static) -> Self {
        use std::io::{BufRead as _, BufReader, Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind stub");
        let port = listener.local_addr().expect("stub addr").port();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let Ok(read) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(read);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or_default().to_string();
                let path = parts.next().unwrap_or_default().to_string();
                let (mut authorization, mut len) = (None, 0usize);
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 {
                        break;
                    }
                    let header = header.trim_end();
                    if header.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = header.split_once(':') {
                        match k.trim().to_ascii_lowercase().as_str() {
                            "authorization" => authorization = Some(v.trim().to_string()),
                            "content-length" => len = v.trim().parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
                let mut body = vec![0; len];
                let _ = reader.read_exact(&mut body);
                let req = Seen {
                    method,
                    path,
                    authorization,
                };
                log.lock().unwrap().push(req.clone());
                let (status, body) = answer(&req);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Stub\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { port, seen }
    }

    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Every request so far, oldest first.
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}
