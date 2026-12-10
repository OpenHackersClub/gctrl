//! Captures on the Tasks graph: a thumbnail strip under the graph, and a
//! full-size viewer over it. Rules: agent-panel.md § Board page item 10.2
//! and § Captures.
//!
//! - A capture is fetched the first time its thumbnail is in view (or the
//!   viewer opens on it). Its encoded bytes stay in memory for the selected
//!   run; the strip shows a thumbnail, decoded on a background thread and
//!   downscaled to at most [`THUMB_MAX_H`] pixels tall (the first frame of
//!   a GIF).
//! - Full-size decodes exist only for the viewer's capture and its two
//!   neighbours in the strip. The others, and every image of a run that is
//!   no longer selected, go to GPUI's `drop_image` so the sprite atlas
//!   releases them.
//! - The strip lays out only the thumbnails near the viewport, so a run with
//!   300 captures fetches the ones in view, not all of them.
//! - GIF and WebP frames animate in the viewer through GPUI's `img` element.

use super::AgentsView;
use super::model::{move_selection, strip};
use crate::kernel::api::agents::{self, Capture, TasksResponse};
use crate::kernel::client::KernelError;
use crate::kernel::{self, KernelResult};
use crate::ui::{hue, time};
use chrono::Utc;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Image, ImageFormat, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, SvgRenderer, Task, Window, div, img, px,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const THUMB_W: f32 = 148.;
const THUMB_IMAGE_H: f32 = 84.;
const THUMB_GAP: f32 = 8.;
const STRIP_H: f32 = 142.;
/// Tallest thumbnail decode: twice the displayed height, for retina screens.
pub const THUMB_MAX_H: u32 = (THUMB_IMAGE_H as u32) * 2;

/// A thumbnail's fetch state.
pub enum Shot {
    Loading(#[allow(dead_code)] Task<()>),
    Ready(Arc<RenderImage>),
    Failed(String),
}

/// A full-size decode's state.
enum Full {
    Loading(#[allow(dead_code)] Task<()>),
    Ready(Arc<RenderImage>),
    Failed(String),
}

/// The image formats a capture can have.
fn format_of(content_type: &str) -> KernelResult<ImageFormat> {
    let kind = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    ImageFormat::from_mime_type(&kind)
        .filter(|f| {
            matches!(
                f,
                ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Webp
            )
        })
        .ok_or_else(|| KernelError::Decode(format!("unsupported image type {kind:?}")))
}

fn decode_error(e: impl std::fmt::Display) -> KernelError {
    KernelError::Decode(e.to_string())
}

/// The first frame of `bytes`, at most [`THUMB_MAX_H`] pixels tall.
fn thumbnail(
    format: ImageFormat,
    bytes: &[u8],
    renderer: SvgRenderer,
) -> KernelResult<Arc<RenderImage>> {
    let codec = match format {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Gif => image::ImageFormat::Gif,
        _ => image::ImageFormat::WebP,
    };
    let mut frame = image::load_from_memory_with_format(bytes, codec).map_err(decode_error)?;
    if frame.height() > THUMB_MAX_H {
        let w = (frame.width() as u64 * THUMB_MAX_H as u64 / frame.height() as u64).max(1);
        frame = frame.resize_exact(w as u32, THUMB_MAX_H, image::imageops::FilterType::Triangle);
    }
    let mut png = std::io::Cursor::new(Vec::new());
    frame
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(decode_error)?;
    Image::from_bytes(ImageFormat::Png, png.into_inner())
        .to_image_data(renderer)
        .map_err(decode_error)
}

/// Per-run capture state of the Tasks view.
pub struct CaptureState {
    /// Encoded bytes per capture id.
    bytes: HashMap<String, (ImageFormat, Arc<Vec<u8>>)>,
    thumbs: HashMap<String, Shot>,
    /// Full-size decodes: the viewer's capture and its neighbours.
    full: HashMap<String, Full>,
    /// Limits the strip to one node's captures.
    pub node: Option<String>,
    /// The capture the viewer shows.
    pub viewer: Option<String>,
    scroll: ScrollHandle,
}

impl CaptureState {
    pub fn new() -> Self {
        Self {
            bytes: HashMap::new(),
            thumbs: HashMap::new(),
            full: HashMap::new(),
            node: None,
            viewer: None,
            scroll: ScrollHandle::new(),
        }
    }

    /// Captures with a thumbnail loading, ready or failed.
    pub fn cached(&self) -> usize {
        self.thumbs.len()
    }

    /// Full-size decodes held.
    pub fn full_held(&self) -> usize {
        self.full
            .values()
            .filter(|f| matches!(f, Full::Ready(_)))
            .count()
    }

    /// Pixel height of a decoded thumbnail.
    pub fn thumbnail_height(&self, id: &str) -> Option<i32> {
        match self.thumbs.get(id) {
            Some(Shot::Ready(image)) => Some(i32::from(image.size(0).height)),
            _ => None,
        }
    }

    /// Every decoded image, for release through `drop_image`.
    fn images(&self) -> Vec<Arc<RenderImage>> {
        let thumbs = self.thumbs.values().filter_map(|s| match s {
            Shot::Ready(i) => Some(i.clone()),
            _ => None,
        });
        let full = self.full.values().filter_map(|f| match f {
            Full::Ready(i) => Some(i.clone()),
            _ => None,
        });
        thumbs.chain(full).collect()
    }
}

impl AgentsView {
    /// Fetch capture `id` of the selected run unless it is cached, loading
    /// or failed: keep its bytes and decode its thumbnail.
    fn fetch_capture(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.graphs.captures.thumbs.contains_key(id) {
            return;
        }
        let Some(run) = self.graphs.selected.clone() else {
            return;
        };
        let renderer = cx.svg_renderer();
        let (call_run, call_id, key) = (run.clone(), id.to_string(), id.to_string());
        let task = kernel::run(
            cx,
            move |k| {
                let raw = agents::capture(k, &call_run, &call_id)?;
                let format = format_of(&raw.content_type)?;
                let thumb = thumbnail(format, &raw.bytes, renderer)?;
                Ok((format, raw.bytes, thumb))
            },
            move |this: &mut Self, result, cx| {
                // A selection that moved on dropped this run's cache.
                if this.graphs.selected.as_deref() != Some(run.as_str()) {
                    return;
                }
                let st = &mut this.graphs.captures;
                match result {
                    Ok((format, bytes, thumb)) => {
                        st.bytes.insert(key.clone(), (format, Arc::new(bytes)));
                        st.thumbs.insert(key, Shot::Ready(thumb));
                    }
                    Err(e) => {
                        st.thumbs.insert(key, Shot::Failed(e.message()));
                    }
                }
                cx.notify();
            },
        );
        self.graphs
            .captures
            .thumbs
            .insert(id.to_string(), Shot::Loading(task));
    }

    /// Keep full-size decodes for the viewer's capture and its neighbours in
    /// the strip, and queue the rest for release.
    pub(super) fn sync_full(&mut self, resp: &TasksResponse, cx: &mut Context<Self>) {
        let st = &self.graphs.captures;
        let ids: Vec<&str> = strip(&resp.captures, st.node.as_deref())
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        let mut wanted: Vec<String> = Vec::new();
        if let Some(i) = st
            .viewer
            .as_deref()
            .and_then(|v| ids.iter().position(|id| *id == v))
        {
            wanted.extend(
                ids[i.saturating_sub(1)..(i + 2).min(ids.len())]
                    .iter()
                    .map(|s| s.to_string()),
            );
        } else if let Some(v) = &st.viewer {
            wanted.push(v.clone());
        }
        let keep: HashSet<&str> = wanted.iter().map(String::as_str).collect();
        let stale: Vec<String> = st
            .full
            .keys()
            .filter(|k| !keep.contains(k.as_str()))
            .cloned()
            .collect();
        for k in stale {
            if let Some(Full::Ready(image)) = self.graphs.captures.full.remove(&k) {
                self.graphs.to_drop.push(image);
            }
        }
        for id in wanted {
            let st = &self.graphs.captures;
            if st.full.contains_key(&id) {
                continue;
            }
            let Some((format, bytes)) = st.bytes.get(&id).cloned() else {
                continue;
            };
            let renderer = cx.svg_renderer();
            let bg = cx.background_executor().spawn(async move {
                Image::from_bytes(format, bytes.as_ref().clone())
                    .to_image_data(renderer)
                    .map_err(decode_error)
            });
            let (run, key) = (self.graphs.selected.clone(), id.clone());
            let task = cx.spawn(async move |this, cx| {
                let result = bg.await;
                this.update(cx, |this, cx| {
                    if this.graphs.selected != run {
                        return;
                    }
                    let full = match result {
                        Ok(image) => Full::Ready(image),
                        Err(e) => Full::Failed(e.message()),
                    };
                    // A capture the viewer moved off meanwhile is dropped at once.
                    match this.graphs.captures.full.get_mut(&key) {
                        Some(slot) => *slot = full,
                        None => {
                            if let Full::Ready(image) = full {
                                this.graphs.to_drop.push(image);
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
            });
            self.graphs.captures.full.insert(id, Full::Loading(task));
        }
    }

    /// Hand every decoded capture image to `drop_image`.
    pub(super) fn release_captures(&mut self) {
        let images = self.graphs.captures.images();
        self.graphs.to_drop.extend(images);
    }

    /// Queue the full-size decodes for release.
    pub(super) fn release_full_images(&mut self) {
        for (_, full) in self.graphs.captures.full.drain() {
            if let Full::Ready(image) = full {
                self.graphs.to_drop.push(image);
            }
        }
    }

    /// Release the images queued for dropping from GPUI's sprite atlas.
    pub(in crate::views::agents) fn flush_dropped_images(&mut self, window: &mut Window) {
        for image in std::mem::take(&mut self.graphs.to_drop) {
            window.drop_image(image).ok();
        }
    }

    /// A click on a node with captures limits the strip to it; a second
    /// click shows all of them again.
    pub(super) fn toggle_capture_node(&mut self, node: &str, cx: &mut Context<Self>) {
        let st = &mut self.graphs.captures;
        st.node = if st.node.as_deref() == Some(node) {
            None
        } else {
            Some(node.to_string())
        };
        st.scroll.set_offset(Default::default());
        cx.notify();
    }

    pub fn clear_capture_node(&mut self, cx: &mut Context<Self>) {
        self.graphs.captures.node = None;
        self.graphs.captures.scroll.set_offset(Default::default());
        cx.notify();
    }

    pub fn open_capture(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.graphs.captures.viewer = Some(id.to_string());
        // ← and → read the page's key handler, not the filter input.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn close_capture(&mut self, cx: &mut Context<Self>) {
        self.graphs.captures.viewer = None;
        cx.notify();
    }

    /// Move the viewer `step` captures along the strip.
    pub fn step_capture(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(resp) = self.graphs.tasks.as_ref() else {
            return;
        };
        let st = &self.graphs.captures;
        let ids: Vec<&str> = strip(&resp.captures, st.node.as_deref())
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        if let Some(next) = move_selection(&ids, st.viewer.as_deref(), step) {
            self.graphs.captures.viewer = Some(next);
            cx.notify();
        }
    }

    /// Keys while the viewer is open: Escape closes it, ← and → step.
    /// Returns whether the key was used.
    pub(in crate::views::agents) fn viewer_key(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.graphs.captures.viewer.is_none() {
            return false;
        }
        match key {
            "escape" => self.close_capture(cx),
            "left" => self.step_capture(-1, cx),
            "right" => self.step_capture(1, cx),
            _ => return false,
        }
        true
    }

    /// The thumbnail strip, when the run has captures.
    pub(super) fn render_capture_strip(
        &mut self,
        resp: &TasksResponse,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if resp.captures.is_empty() {
            return None;
        }
        let node = self.graphs.captures.node.clone();
        let shown: Vec<Capture> = strip(&resp.captures, node.as_deref())
            .into_iter()
            .cloned()
            .collect();
        let step = THUMB_W + THUMB_GAP;
        let scroll = self.graphs.captures.scroll.clone();
        let from = (-f32::from(scroll.offset().x)).max(0.);
        let width = f32::from(scroll.bounds().size.width);
        let width = if width > 0. { width } else { 1200. };
        let first = ((from / step).floor() as usize).saturating_sub(1);
        let last = (((from + width) / step).ceil() as usize + 1).min(shown.len());

        let node_label = |id: &str| -> String {
            resp.nodes
                .iter()
                .find(|n| n.id == id)
                .map_or_else(|| id.to_string(), |n| n.label.clone())
        };
        let mut thumbs = Vec::new();
        for (i, c) in shown.iter().enumerate().take(last).skip(first) {
            self.fetch_capture(&c.id, cx);
            let body = self.shot_view(&c.id, THUMB_W, THUMB_IMAGE_H, ObjectFit::Cover);
            let id = c.id.clone();
            thumbs.push(
                div()
                    .id(SharedString::from(format!("capture-{}", c.id)))
                    .absolute()
                    .left(px(i as f32 * step))
                    .top_0()
                    .w(px(THUMB_W))
                    .cursor_pointer()
                    .border_1()
                    .border_color(hue::zinc(800))
                    .hover(|s| s.border_color(hue::zinc(600)))
                    .bg(hue::zinc(900))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_capture(&id, window, cx)),
                    )
                    .child(body)
                    .child(
                        v_flex()
                            .px_1p5()
                            .py_1()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(hue::zinc(200))
                                    .child(c.label.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(10.))
                                    .text_color(hue::zinc(500))
                                    .child(node_label(&c.node)),
                            ),
                    )
                    .test_support()
                    .into_any_element(),
            );
        }

        let header = h_flex()
            .gap_2()
            .px_4()
            .py_1()
            .text_size(px(11.))
            .text_color(hue::zinc(500))
            .child(match &node {
                Some(n) => {
                    format!("Captures · {} of {}", shown.len(), resp.captures.len())
                        + &format!(" · {}", node_label(n))
                }
                None => format!("Captures · {}", resp.captures.len()),
            })
            .when(resp.truncated.captures > 0, |d| {
                d.child(format!("{} older not shown", resp.truncated.captures))
            })
            .when(node.is_some(), |d| {
                d.child(
                    Button::new("captures-show-all")
                        .label("Show all")
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| this.clear_capture_node(cx))),
                )
            });
        let strip_box = div()
            .id("captures-strip")
            .w_full()
            .h(px(STRIP_H))
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .child(
                div()
                    .relative()
                    .h_full()
                    .w(px(shown.len() as f32 * step + 16.))
                    .ml_4()
                    .children(thumbs),
            );
        Some(
            v_flex()
                .flex_none()
                .border_t_1()
                .border_color(hue::zinc(800))
                .child(header)
                .child(strip_box)
                .into_any_element(),
        )
    }

    /// The image of capture `id`, or its loading or error placeholder.
    fn shot_view(&self, id: &str, w: f32, h: f32, fit: ObjectFit) -> AnyElement {
        let frame = div().w(px(w)).h(px(h)).bg(hue::zinc(950)).overflow_hidden();
        match self.graphs.captures.thumbs.get(id) {
            Some(Shot::Ready(image)) => frame
                .child(img(image.clone()).w(px(w)).h(px(h)).object_fit(fit))
                .into_any_element(),
            Some(Shot::Failed(e)) => {
                let tip: SharedString = e.clone().into();
                frame
                    .id(SharedString::from(format!("capture-error-{id}")))
                    .p_2()
                    .text_size(px(10.))
                    .text_color(hue::rose())
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(format!("cannot load: {e}"))
                    .test_support()
                    .into_any_element()
            }
            _ => frame
                .p_2()
                .text_size(px(10.))
                .text_color(hue::zinc(600))
                .child("loading…")
                .into_any_element(),
        }
    }

    /// The full-size viewer over the graph, when a capture is open.
    pub(super) fn render_capture_viewer(
        &mut self,
        resp: &TasksResponse,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = self.graphs.captures.viewer.clone()?;
        let c = resp.captures.iter().find(|c| c.id == id)?;
        self.fetch_capture(&id, cx);
        let ids: Vec<&str> = strip(&resp.captures, self.graphs.captures.node.as_deref())
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        let at = ids.iter().position(|i| *i == id);
        let node = resp
            .nodes
            .iter()
            .find(|n| n.id == c.node)
            .map_or_else(|| c.node.clone(), |n| n.label.clone());
        let when =
            c.at.as_deref()
                .map(|t| format!(" · {}", time::relative(t, Utc::now())))
                .unwrap_or_default();
        let position = at
            .map(|i| format!("{} / {}", i + 1, ids.len()))
            .unwrap_or_default();
        let st = &self.graphs.captures;
        // Until the full-size decode is ready, the thumbnail stands in.
        let ready = match (st.full.get(&id), st.thumbs.get(&id)) {
            (Some(Full::Ready(image)), _) | (_, Some(Shot::Ready(image))) => Some(image.clone()),
            _ => None,
        };
        let failed = match (st.full.get(&id), st.thumbs.get(&id)) {
            (Some(Full::Failed(e)), _) | (_, Some(Shot::Failed(e))) => Some(e.clone()),
            _ => None,
        };
        let shot = match (ready, failed) {
            (Some(image), _) => div()
                .size_full()
                .child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            (None, Some(e)) => div()
                .p_4()
                .text_color(hue::rose())
                .child(format!("cannot load: {e}"))
                .into_any_element(),
            (None, None) => div()
                .p_4()
                .text_color(hue::zinc(500))
                .child("loading…")
                .into_any_element(),
        };
        Some(
            v_flex()
                .id("capture-viewer")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(hue::zinc(950))
                .child(
                    h_flex()
                        .gap_3()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(hue::zinc(800))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.))
                                .text_color(hue::zinc(100))
                                .child(c.label.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(hue::zinc(500))
                                .child(format!("{node}{when}")),
                        )
                        .child(
                            h_flex()
                                .ml_auto()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(hue::zinc(500))
                                        .child(position),
                                )
                                .child(
                                    Button::new("viewer-prev")
                                        .label("‹")
                                        .ghost()
                                        .xsmall()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.step_capture(-1, cx)),
                                        ),
                                )
                                .child(
                                    Button::new("viewer-next")
                                        .label("›")
                                        .ghost()
                                        .xsmall()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.step_capture(1, cx)),
                                        ),
                                )
                                .child(
                                    Button::new("viewer-close")
                                        .label("×")
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Close (Esc)")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.close_capture(cx)),
                                        ),
                                ),
                        ),
                )
                .child(div().flex_1().min_h_0().p_3().child(shot))
                .when_some(c.caption.clone().filter(|t| !t.is_empty()), |d, t| {
                    d.child(
                        div()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(hue::zinc(800))
                            .text_size(px(12.))
                            .text_color(hue::zinc(300))
                            .child(t),
                    )
                })
                .test_support()
                .into_any_element(),
        )
    }
}
