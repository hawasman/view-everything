//! The Treemap panel: Filtered Sizes as nested rectangles coloured by Category.

use crate::format;
use crate::theme::{FS_BODY, FS_SMALL, Palette, palette};
use crate::ui::{ButtonKind, button, caption, segmented, swatch};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ve_core::{Category, CategoryMap, EntryId, Index, OwnerKind};
use ve_engine::Shared;
use ve_engine::view::{Focus, View};
use ve_ui_model::treemap::{
    ColourBy, GAP, GAP_TOP, HitGrid, LayoutKey, Layouter, MAX_DEPTH, MIN_DEPTH, Rect, Tile, enclosing, folder_of, header_h, tile_name,
    zoom_from, zoom_root,
};

/// How often the panel looks for a new View or finished layout.
const POLL: Duration = Duration::from_millis(50);
/// A panel not painted for this long is off screen: it polls at `IDLE_POLL` and asks for no layout.
const HIDDEN_AFTER: Duration = Duration::from_millis(400);
const IDLE_POLL: Duration = Duration::from_millis(500);

/// How far a transition that began at `since` has run, 0 to 1; 1 when motion is off.
fn fraction(since: Instant, total: Duration) -> f32 {
    if total.is_zero() {
        1.0
    } else {
        (since.elapsed().as_secs_f32() / total.as_secs_f32()).min(1.0)
    }
}

/// A zoom in progress: the tiles are drawn between where they were and where they are.
struct Transition {
    from: Rc<Vec<(Rect, f32)>>,
    started: Instant,
}

/// The colour `t` of the way from `a` to `b`, mixed in RGB.
fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    Hsla::from(Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    })
}

/// A Category colour muted for a tile `level` folders deep: slightly less saturated, then one
/// step lighter (dark theme) or darker (light theme) per level, clamped to 5 steps.
fn shade(color: Hsla, level: u8, dark: bool) -> Hsla {
    let step = f32::from(level.saturating_sub(1).min(4));
    let l = if dark { color.l + 0.03 * step } else { color.l - 0.03 * step };
    Hsla {
        s: color.s * 0.8,
        l: l.clamp(0.0, 1.0),
        ..color
    }
}

/// What a click on the Treemap asks of the rest of the Explorer.
pub enum TreemapEvent {
    /// A single click on a tile: select that Entry in the lists too.
    Select(EntryId),
    /// A double-click or a path crumb: zoom the Query into this folder, or out of any (None).
    Scope(Option<EntryId>),
    /// The Depth control moved: persist the new Depth.
    Depth(u8),
    /// The Colour by control moved: persist the new choice.
    ColourBy(ColourBy),
}

impl EventEmitter<TreemapEvent> for Treemap {}

pub struct Treemap {
    shared: Arc<Shared>,
    categories: CategoryMap,
    layouter: Layouter,
    view: Option<Arc<View>>,
    /// The Entry selected here or in a list; outlined on its tile or the nearest folder drawn.
    selected: Option<EntryId>,
    /// The rest of a multiple selection in a list, outlined more faintly.
    also: Vec<EntryId>,
    /// The newest finished tiles; may trail the current View by one layout.
    tiles: Rc<Vec<Tile>>,
    /// Spatial index over `tiles` for hit-testing.
    grid: Rc<HitGrid>,
    /// When the panel last painted; a panel unseen for `HIDDEN_AFTER` polls slowly and lays out nothing.
    last_paint: Instant,
    /// What `tiles` were laid out for; hit-testing is off while it trails the request.
    tiles_key: Option<LayoutKey>,
    /// The View and size last turned into a layout request.
    asked: Option<(Option<u64>, [i32; 2], u8)>,
    /// How many levels of folders are subdivided; see `ve_ui_model::treemap::layout`.
    depth: u8,
    /// What the tiles are coloured by.
    colour_by: ColourBy,
    /// The drawing area in window coordinates, as of the last paint.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The index of the tile under the pointer, with the pointer's position inside the drawing area.
    hovered: Option<(usize, Point<Pixels>)>,
    /// Length of a transition; zero under Reduce motion. Set on every render and poll.
    motion: Duration,
    /// The zoom being drawn, until it settles.
    transition: Option<Transition>,
    /// The Entry whose tile is hovered, since when, and the outlines drawn for it last frame.
    hover_id: Option<EntryId>,
    hover_since: Instant,
    last_outlines: Vec<(Rect, Hsla)>,
    /// The outlines of the previously hovered tile, fading out since the instant given.
    ghost: Option<(Vec<(Rect, Hsla)>, Instant)>,
}

impl Treemap {
    pub fn new(shared: Arc<Shared>, categories: CategoryMap, depth: u8, colour_by: ColourBy, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            let mut wait = POLL;
            loop {
                cx.background_executor().timer(wait).await;
                match this.update(cx, |this, cx| this.poll(cx)) {
                    Ok(next) => wait = next,
                    Err(_) => break,
                }
            }
        })
        .detach();
        Self {
            layouter: Layouter::start(shared.clone(), categories.clone()),
            shared,
            categories,
            view: None,
            selected: None,
            also: Vec::new(),
            tiles: Rc::new(Vec::new()),
            grid: Rc::default(),
            last_paint: Instant::now() - HIDDEN_AFTER * 2,
            tiles_key: None,
            asked: None,
            depth: depth.clamp(MIN_DEPTH, MAX_DEPTH),
            colour_by,
            bounds: Rc::default(),
            hovered: None,
            motion: Duration::ZERO,
            transition: None,
            hover_id: None,
            hover_since: Instant::now(),
            last_outlines: Vec::new(),
            ghost: None,
        }
    }

    fn set_depth(&mut self, depth: u8, cx: &mut Context<Self>) {
        let depth = depth.clamp(MIN_DEPTH, MAX_DEPTH);
        if depth != self.depth {
            self.depth = depth;
            self.hovered = None;
            cx.emit(TreemapEvent::Depth(depth));
            cx.notify();
        }
    }

    fn set_colour_by(&mut self, colour_by: ColourBy, cx: &mut Context<Self>) {
        if colour_by != self.colour_by {
            self.colour_by = colour_by;
            cx.emit(TreemapEvent::ColourBy(colour_by));
            cx.notify();
        }
    }

    /// Outlines `id`, selected in a list; None clears the outline.
    pub fn set_selected(&mut self, id: Option<EntryId>, cx: &mut Context<Self>) {
        if self.selected != id {
            self.selected = id;
            cx.notify();
        }
    }

    /// Outlines the other Entries of a multiple selection; empty clears them.
    pub fn set_also_selected(&mut self, ids: Vec<EntryId>, cx: &mut Context<Self>) {
        if self.also != ids {
            self.also = ids;
            cx.notify();
        }
    }

    /// One look for a new View or finished layout; the wait until the next one.
    fn poll(&mut self, cx: &mut Context<Self>) -> Duration {
        self.motion = crate::motion::duration(cx);
        let visible = self.last_paint.elapsed() <= HIDDEN_AFTER;
        let changed = self.sync();
        if changed {
            cx.notify();
        }
        if visible || self.tiles_key != self.layouter.requested() {
            POLL
        } else {
            IDLE_POLL
        }
    }

    /// Takes the newest View and layout, and asks for a layout when the View, size or Depth
    /// changed (only while the panel is on screen). True when something changed.
    fn sync(&mut self) -> bool {
        let mut changed = false;
        let latest = self.shared.view.lock().clone();
        if !ve_engine::view::same(&self.view, &latest) {
            self.view = latest;
            changed = true;
        }
        let size = self.bounds.get().size;
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        // Looking up the root locks the Index, so only do it when something it depends on moved.
        let asked = (self.view.as_ref().map(|v| v.id), [w.round() as i32, h.round() as i32], self.depth);
        if let Some(view) = &self.view
            && self.last_paint.elapsed() <= HIDDEN_AFTER
            && w > 0.0
            && h > 0.0
            && self.asked != Some(asked)
        {
            self.asked = Some(asked);
            let root = zoom_root(&self.shared.index.read(), view);
            self.layouter.request(view, root, (w, h), self.depth);
        }
        if let Some((key, tiles)) = self.layouter.finished() {
            // Zooming (same size and Depth, another root) glides from the old tiles to the new.
            self.transition = self
                .tiles_key
                .filter(|old| !self.motion.is_zero() && old.1 != key.1 && old.2 == key.2 && old.3 == key.3)
                .filter(|_| !self.tiles.is_empty() && !tiles.is_empty())
                .map(|_| Transition {
                    from: Rc::new(zoom_from(&self.tiles, &tiles, key.1)),
                    started: Instant::now(),
                });
            self.grid = Rc::new(HitGrid::build(&tiles, key.2[0] as f32, key.2[1] as f32));
            self.tiles = Rc::new(tiles);
            self.tiles_key = Some(key);
            self.hovered = None;
            // The outlines of the old tiles mean nothing on the new ones: no fade-out ghost.
            self.last_outlines.clear();
            self.ghost = None;
            // Screenshots (VE_DEMO): rest the pointer on the second tile.
            #[cfg(feature = "bench")]
            if std::env::var_os("VE_DEMO").is_some() {
                self.hovered = self
                    .tiles
                    .iter()
                    .position(|t| !t.subdivided && t.rect.width() > 60. && t.rect.height() > 50.)
                    .map(|i| (i, point(px(self.tiles[i].rect.x0 + 20.), px(self.tiles[i].rect.y0 + 40.))));
            }
            changed = true;
        }
        changed
    }

    /// Zooms the Query into `folder`, or out of any folder.
    fn scope(&mut self, folder: Option<EntryId>, cx: &mut Context<Self>) {
        self.hovered = None;
        cx.emit(TreemapEvent::Scope(folder));
    }

    /// The tile at a window position, if it is over the drawing area.
    fn tile_at(&self, position: Point<Pixels>) -> Option<(usize, Point<Pixels>)> {
        if self.tiles_key != self.layouter.requested() || self.transition.is_some() {
            return None;
        }
        let local = position - self.bounds.get().origin;
        self.grid
            .hit(&self.tiles, f32::from(local.x), f32::from(local.y))
            .map(|i| (i, local))
    }

    /// Writes the tiles as drawn to a PNG file: the panel's colours, without the text labels.
    fn export_png(&self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.bounds.get().size;
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        if self.tiles.is_empty() || w < 1. || h < 1. {
            window.push_notification(Notification::warning("Nothing to export yet."), cx);
            return;
        }
        let p = palette(cx);
        let rgb = |c: Hsla| {
            let c = Rgba::from(c);
            [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8)
        };
        let free = rgb(p.free);
        // Subdivided folders show only as the gaps between their children: the background.
        let hues = self.hues(&p);
        let blocks: Vec<_> = self
            .tiles
            .iter()
            .zip(&hues)
            .filter(|(t, _)| !t.subdivided)
            .flat_map(|(t, &hue)| {
                let r = t.rect;
                let inner = t.visible();
                [
                    ve_ui_model::export::Block {
                        rect: [r.x0, r.y0, r.x1, r.y1],
                        rgb: free,
                    },
                    ve_ui_model::export::Block {
                        rect: [inner.x0, inner.y0, inner.x1, inner.y1],
                        rgb: rgb(hue),
                    },
                ]
            })
            .collect();
        crate::export::save(window, cx, "treemap.png", move |path| {
            std::fs::write(path, ve_ui_model::export::encode_png(w, h, free, &blocks)?)
        });
    }

    /// Panel title, then the path of what is shown: Index / home / mohammed 109 GB.
    fn header(&self, index: &Index, view: &View, root: Focus, cx: &mut Context<Self>) -> Div {
        let (muted, text) = (palette(cx).muted, palette(cx).text);
        let chain: Vec<EntryId> = std::iter::successors(root.folder(), |&id| index.parent(id)).collect();
        // On a deep path the folders above the last shrink and truncate; the last one and the
        // size always show.
        let crumb = |label: String, last: bool| {
            div()
                .whitespace_nowrap()
                .when(last, |d| d.flex_none().text_color(text).font_weight(FontWeight::MEDIUM))
                .when(!last, |d| d.min_w_0().truncate().text_color(muted))
                .child(label)
        };
        let mut row = h_flex()
            .gap(px(6.))
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .text_xs()
            .text_color(muted);
        row = row.child(
            crumb("Index".into(), chain.is_empty())
                .flex_none()
                .id("crumb-index")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.scope(None, cx))),
        );
        for (i, &id) in chain.iter().rev().enumerate() {
            row = row.child("/").child(
                crumb(index.display_name(id).into_owned(), i + 1 == chain.len())
                    .id(("crumb", id.0 as usize))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.scope(Some(id), cx))),
            );
        }
        let title = h_flex()
            .gap(px(12.))
            .items_center()
            .min_w_0()
            .mb(px(10.))
            .child(
                div()
                    .flex_none()
                    .text_size(px(FS_BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Treemap"),
            )
            .child(
                caption("Filtered Size · double-click a folder to zoom", cx)
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .truncate(),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(6.))
                    .items_center()
                    .child(caption("Depth", cx))
                    .child(
                        button("depth-less", "−")
                            .small()
                            .kind(ButtonKind::Ghost)
                            .build(cx, cx.listener(|this, _, _, cx| this.set_depth(this.depth.saturating_sub(1), cx))),
                    )
                    .child(div().w(px(12.)).text_xs().text_color(text).child(self.depth.to_string()))
                    .child(
                        button("depth-more", "+")
                            .small()
                            .kind(ButtonKind::Ghost)
                            .build(cx, cx.listener(|this, _, _, cx| this.set_depth(this.depth + 1, cx))),
                    )
                    .child(
                        button("export-png", "Export PNG")
                            .small()
                            .kind(ButtonKind::Ghost)
                            .build(cx, cx.listener(|this, _, window, cx| this.export_png(window, cx))),
                    ),
            );
        let colour_by = h_flex()
            .flex_none()
            .gap(px(6.))
            .items_center()
            .child(caption("Colour by", cx))
            .child(segmented(
                "colour-by",
                &["Category", "Owner kind"],
                usize::from(self.colour_by == ColourBy::OwnerKind),
                cx,
                {
                    let this = cx.entity();
                    move |ix, _, cx| {
                        let by = if ix == 0 { ColourBy::Category } else { ColourBy::OwnerKind };
                        this.update(cx, |this, cx| this.set_colour_by(by, cx));
                    }
                },
            ));
        // Under the title: what the colours mean, then where the Treemap is.
        let path = row.mb(px(12.)).child(
            div()
                .flex_none()
                .ml(px(6.))
                .child(format::size(root.totals(index, &view.filter).on_disk)),
        );
        v_flex().child(title).child(colour_by.mb(px(10.))).child(path)
    }

    /// Legend of the colours the tiles show, as `.legend`.
    fn legend(&self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let mut row = h_flex()
            .flex_wrap()
            .gap_x(px(14.))
            .gap_y(px(4.))
            .mt(px(12.))
            .text_xs()
            .text_color(p.muted);
        let item = |color: Hsla, name: &'static str| h_flex().gap(px(6.)).items_center().child(swatch(color)).child(name);
        match self.colour_by {
            ColourBy::Category => {
                let mut seen = [false; Category::ALL.len()];
                for tile in self.tiles.iter().filter(|t| !t.subdivided && t.more.is_none()) {
                    seen[tile.category as usize] = true;
                }
                for category in Category::ALL.into_iter().filter(|c| seen[*c as usize]) {
                    row = row.child(item(p.category(category), category.name()));
                }
            }
            ColourBy::OwnerKind => {
                for kind in OwnerKind::ALL {
                    row = row.child(item(p.owner_kind(Some(kind)), kind.name()));
                }
                row = row.child(item(p.owner_kind(None), "No Owner"));
            }
        }
        row
    }

    /// The colour of every tile under the active colouring (a folder's Owner kind is exact, not sampled).
    fn hues(&self, p: &Palette) -> Vec<Hsla> {
        self.tiles
            .iter()
            .map(|t| match self.colour_by {
                ColourBy::Category => p.category(t.category),
                ColourBy::OwnerKind => p.owner_kind(t.owner),
            })
            .collect()
    }

    /// The pointer's tooltip (`.tip`): inverted; the Volume-relative path as a breadcrumb, the
    /// tile's sizes and share of the zoomed folder, then the folders around it with theirs.
    fn tooltip(&self, index: &Index, view: &View, root: Focus, tile: usize, at: Point<Pixels>, cx: &App) -> Div {
        let id = self.tiles[tile].id;
        let totals = view.filter.totals(index, id);
        let whole = root.totals(index, &view.filter).on_disk.max(1);
        let share = |on_disk: u64| on_disk as f64 * 100.0 / whole as f64;
        let mut names: Vec<Cow<str>> = std::iter::successors(Some(id), |&e| index.parent(e))
            .map(|e| index.display_name(e))
            .collect();
        names.reverse();
        let crumb = names.join(" › ");
        let more = self.tiles[tile].more;
        let first = if let Some((count, size)) = more {
            format!("{} on disk · {} smaller items", format::size(size), format::count(count as u64))
        } else if index.is_dir(id) {
            format!("{} on disk · {} files", format::size(totals.on_disk), format::count(totals.files))
        } else {
            format!(
                "{} on disk · {}",
                format::size(totals.on_disk),
                self.categories.of_name(&index.name(id)).name()
            )
        };
        let second = match more {
            Some((_, size)) => format!("{:.1}% of {}", share(size), root.name(index)),
            None => format!(
                "{} size · {:.1}% of {}",
                format::size(totals.logical),
                share(totals.on_disk),
                root.name(index)
            ),
        };
        let around: Vec<String> = enclosing(&self.tiles, tile)
            .into_iter()
            .rev()
            .map(|i| {
                let t = &self.tiles[i];
                let on_disk = view.filter.totals(index, t.id).on_disk;
                format!("{} · {} · {:.1}%", tile_name(index, t.id), format::size(on_disk), share(on_disk))
            })
            .collect();
        let p = palette(cx);
        // Opens right of and below the pointer, flipping to the other side near an edge.
        let surface = self.bounds.get().size;
        let tip = v_flex().absolute().max_w(px(460.));
        let tip = if at.x + px(280.) > surface.width {
            tip.right(surface.width - at.x + px(14.))
        } else {
            tip.left(at.x + px(14.))
        };
        let tip = if at.y + px(130.) > surface.height {
            tip.bottom(surface.height - at.y + px(14.))
        } else {
            tip.top(at.y + px(14.))
        };
        tip.px(px(10.))
            .py(px(6.))
            .gap(px(2.))
            .rounded(px(8.))
            .bg(p.primary)
            .text_color(p.on_primary)
            .text_xs()
            .line_height(px(16.))
            .child(div().opacity(0.8).child(crumb))
            .child(div().font_weight(FontWeight::MEDIUM).child(match more {
                Some((count, _)) => format!("{} more", format::count(count as u64)),
                None => tile_name(index, id).into_owned(),
            }))
            .child(first)
            .child(second)
            .children(index.entry_owner(id).map(|owner| {
                let detail = if owner.detail.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", owner.detail)
                };
                div().child(format!("Owner: {} · {}{detail}", owner.name, owner.kind.name()))
            }))
            .children(around.into_iter().map(|line| div().opacity(0.8).child(format!("in {line}"))))
    }
}

impl Render for Treemap {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _span = crate::trace::span("Treemap::render");
        // A repaint is what the engine and the layout thread ask for after publishing, so this is
        // where the panel takes up a new View or finished layout.
        self.last_paint = Instant::now();
        self.motion = crate::motion::duration(cx);
        self.sync();
        // A zoom in progress, as how far along it is; it asks for frames only until it settles.
        let zoom = match &self.transition {
            Some(t) if fraction(t.started, self.motion) < 1.0 => {
                window.request_animation_frame();
                Some((t.from.clone(), crate::motion::ease_out(fraction(t.started, self.motion))))
            }
            _ => None,
        };
        if zoom.is_none() {
            self.transition = None;
        }
        let animating = zoom.is_some();
        // The pointer may have left without a mouse event reaching the panel (`poll` keeps
        // re-rendering while something is hovered, so this check runs).
        if self.hovered.is_some() && !self.bounds.get().contains(&window.mouse_position()) {
            self.hovered = None;
        }
        let p = palette(cx);
        let (free, ink, text, muted) = (p.free, p.tileink, p.text, p.muted);
        let panel = crate::ui::panel(cx).size_full().flex().flex_col();
        let shared = self.shared.clone();
        let index = shared.index.read();
        let Some(view) = self.view.clone().filter(|_| index.volumes().next().is_some()) else {
            return panel.child(div().text_color(muted).child("No Volume indexed yet."));
        };
        let root = zoom_root(&index, &view);

        let tiles = self.tiles.clone();
        let hues = self.hues(&p);
        // The selected Entry's own tile, else the nearest folder of it that is drawn.
        let selected = self.selected.filter(|&id| index.is_live(id)).and_then(|id| {
            let chain: Vec<EntryId> = std::iter::successors(Some(id), |&e| index.parent(e)).collect();
            self.tiles
                .iter()
                .filter(|t| t.more.is_none())
                .filter_map(|t| chain.iter().position(|&c| c == t.id).map(|depth| (depth, t.id)))
                .min()
                .map(|(_, tile)| tile)
        });
        // Tiles of the rest of the selection: each Entry's own tile, else its nearest drawn folder.
        let also: Vec<usize> = if self.also.is_empty() {
            Vec::new()
        } else {
            let by_id: HashMap<EntryId, usize> = self
                .tiles
                .iter()
                .enumerate()
                .filter(|(_, t)| t.more.is_none())
                .map(|(i, t)| (t.id, i))
                .collect();
            let mut found: Vec<usize> = self
                .also
                .iter()
                .filter(|&&id| index.is_live(id))
                .filter_map(|&id| std::iter::successors(Some(id), |&e| index.parent(e)).find_map(|e| by_id.get(&e).copied()))
                .collect();
            found.sort_unstable();
            found.dedup();
            found
        };
        let bounds = self.bounds.clone();
        let outlines: Vec<(Rect, Hsla)> = match self.hovered.filter(|&(i, _)| i < self.tiles.len() && !animating) {
            Some((i, _)) => enclosing(&self.tiles, i)
                .into_iter()
                .map(|a| (self.tiles[a].rect, p.accent))
                .chain([(self.tiles[i].rect, text)])
                .collect(),
            None => Vec::new(),
        };
        // Outlines fade in on the tile just hovered and out on the one just left.
        let hover_id = self
            .hovered
            .filter(|&(i, _)| i < self.tiles.len() && !animating)
            .map(|(i, _)| self.tiles[i].id);
        if hover_id != self.hover_id {
            let left = std::mem::take(&mut self.last_outlines);
            self.ghost = (!self.motion.is_zero() && !left.is_empty()).then(|| (left, Instant::now()));
            self.hover_id = hover_id;
            self.hover_since = Instant::now();
        }
        self.last_outlines.clone_from(&outlines);
        let fade_in = crate::motion::ease_out(fraction(self.hover_since, self.motion));
        let fade_out = self
            .ghost
            .as_ref()
            .map(|(rects, since)| (rects.clone(), 1.0 - crate::motion::ease_out(fraction(*since, self.motion))));
        if self.ghost.as_ref().is_some_and(|(_, since)| fraction(*since, self.motion) >= 1.0) {
            self.ghost = None;
        }
        if (hover_id.is_some() && fade_in < 1.0) || self.ghost.is_some() {
            window.request_animation_frame();
        }
        let selected = selected.filter(|_| !animating);

        let surface = canvas(
            move |b, _, _| bounds.set(b),
            move |b, _, window, _| {
                let scale = window.scale_factor();
                let snap = |v: f32| (v * scale).round() / scale;
                let at = |r: Rect| {
                    let (x0, y0, x1, y1) = (snap(r.x0), snap(r.y0), snap(r.x1), snap(r.y1));
                    Bounds::new(b.origin + point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0)))
                };
                let dark = free.l < 0.5;
                for (i, tile) in tiles.iter().enumerate() {
                    let step = f32::from(tile.level.saturating_sub(1).min(4));
                    let color = if tile.more.is_some() {
                        mix(free, muted, 0.3)
                    } else if tile.subdivided {
                        // Shows between the children: a faint tint of the folder's Category.
                        mix(free, hues[i], 0.14 + 0.025 * step)
                    } else {
                        shade(hues[i], tile.level, dark)
                    };
                    // During a zoom the tile is between where it was and where it is.
                    let (cell, opacity) = match &zoom {
                        Some((from, t)) => {
                            let (start, alpha) = from[i];
                            (start.lerp(tile.rect, *t), alpha + (1.0 - alpha) * t)
                        }
                        None => (tile.rect, 1.0),
                    };
                    let vis = cell.shrink(if tile.parent.is_none() { GAP_TOP } else { GAP });
                    if vis.width() <= 0.0 || vis.height() <= 0.0 {
                        continue;
                    }
                    let radius = if !tile.subdivided && vis.width() > 24.0 && vis.height() > 24.0 {
                        2.
                    } else {
                        0.
                    };
                    window.paint_quad(quad(at(vis), radius, color.opacity(opacity), px(0.), free, BorderStyle::Solid));
                    // A strip in the folder's colour across the top of each top-level folder.
                    if tile.subdivided && tile.parent.is_none() {
                        let strip = Rect { y1: vis.y0 + 2.0, ..vis };
                        window.paint_quad(fill(at(strip), hues[i].opacity(opacity)));
                    }
                }
                let clear = gpui_kit::transparent_black();
                for &i in &also {
                    window.paint_quad(quad(
                        at(tiles[i].rect.shrink(1.)),
                        4.,
                        clear,
                        px(2.),
                        text.opacity(0.55),
                        BorderStyle::Solid,
                    ));
                }
                if let Some(tile) = selected.and_then(|s| tiles.iter().find(|t| t.id == s)) {
                    window.paint_quad(quad(at(tile.rect.shrink(1.)), 4., clear, px(2.), text, BorderStyle::Solid));
                }
                // Hovered tile and every folder around it, outermost faintest.
                for (rect, ink) in outlines.iter() {
                    window.paint_quad(quad(
                        at(rect.shrink(0.5)),
                        0.,
                        clear,
                        px(1.5),
                        ink.opacity(fade_in),
                        BorderStyle::Solid,
                    ));
                }
                if let Some((rects, alpha)) = &fade_out {
                    for (rect, ink) in rects.iter() {
                        window.paint_quad(quad(
                            at(rect.shrink(0.5)),
                            0.,
                            clear,
                            px(1.5),
                            ink.opacity(*alpha),
                            BorderStyle::Solid,
                        ));
                    }
                }
            },
        )
        .size_full();

        // Names and sizes on the tiles that have room for them, shallowest level first.
        let mut labels = Vec::new();
        for tile in self
            .tiles
            .iter()
            .filter(|t| !animating && !t.subdivided && t.more.is_none() && t.rect.width() > 70.0 && t.rect.height() > 40.0)
        {
            if labels.len() >= 60 || !index.is_live(tile.id) {
                continue;
            }
            let parent = index
                .parent(tile.id)
                .filter(|&p| Some(p) != root.folder() && !tile.is_dir)
                .map(|p| format!("{}/", index.name(p)));
            let on_disk = view.filter.totals(&index, tile.id).on_disk;
            labels.push(
                v_flex()
                    .absolute()
                    .left(px(tile.rect.x0 + 1.))
                    .top(px(tile.rect.y0 + 1.))
                    .w(px(tile.rect.width() - 2.))
                    .h(px(tile.rect.height() - 2.))
                    .overflow_hidden()
                    .px(px(8.))
                    .py(px(6.))
                    .text_xs()
                    .line_height(px(16.))
                    .text_color(ink)
                    .children(parent.map(|name| div().flex_none().text_size(px(FS_SMALL)).opacity(0.8).child(name)))
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .text_size(px(FS_SMALL))
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .truncate()
                            .child(tile_name(&index, tile.id).into_owned()),
                    )
                    .child(div().flex_none().child(format::size(on_disk))),
            );
        }

        // Header bands: the name and size of each subdivided folder.
        for tile in self.tiles.iter().filter(|t| t.subdivided && !animating).take(400) {
            if !index.is_live(tile.id) {
                continue;
            }
            let on_disk = view.filter.totals(&index, tile.id).on_disk;
            let vis = tile.visible();
            labels.push(
                h_flex()
                    .absolute()
                    .left(px(vis.x0))
                    .top(px(vis.y0))
                    .w(px(vis.width()))
                    .h(px(header_h(tile.level)))
                    .overflow_hidden()
                    .px(px(6.))
                    .pt(px(if tile.level <= 1 { 2. } else { 0. }))
                    .gap(px(6.))
                    .items_center()
                    .text_size(px(FS_SMALL))
                    .line_height(px(14.))
                    .text_color(text)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .truncate()
                            .child(tile_name(&index, tile.id).into_owned()),
                    )
                    .when(vis.width() >= 110.0, |band| {
                        band.child(div().flex_none().text_color(muted).child(format::size(on_disk)))
                    }),
            );
        }

        let tooltip = self
            .hovered
            .filter(|&(i, _)| i < self.tiles.len() && index.is_live(self.tiles[i].id))
            .map(|(i, at)| self.tooltip(&index, &view, root, i, at, cx));
        let header = self.header(&index, &view, root, cx);
        let legend = self.legend(cx);
        panel
            .child(header)
            .child(
                div()
                    .id("treemap-surface")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(12.))
                    .overflow_hidden()
                    .bg(free)
                    .child(surface)
                    .children(labels)
                    .children(tooltip)
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                        let next = this.tile_at(e.position);
                        if next.is_some() || this.hovered.is_some() {
                            this.hovered = next;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, over: &bool, _, cx| {
                        if !over && this.hovered.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                        let Some((i, _)) = this.tile_at(e.position()) else {
                            return;
                        };
                        let id = this.tiles[i].id;
                        if e.click_count() >= 2 {
                            let shared = this.shared.clone();
                            let folder = folder_of(&shared.index.read(), id);
                            if folder.is_some() {
                                this.scope(folder, cx);
                            }
                        } else {
                            this.selected = Some(id);
                            cx.emit(TreemapEvent::Select(id));
                            cx.notify();
                        }
                    })),
            )
            .child(legend)
    }
}
