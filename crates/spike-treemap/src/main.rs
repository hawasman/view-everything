//! Throwaway spike (#82): the real Treemap layout and hit-testing (`ve_ui_model::treemap`) drawn
//! on Rune for a synthetic 5M-Entry Index, with every frame's time logged.
//!
//! - Hover names the Entry under the pointer; a click zooms into the folder under it (one level
//!   down from the zoom root); a right-click zooms out.
//! - Each drawn frame prints `frame-trace: kind=<hover|zoom|resize|other> latency_ms=..
//!   update_ms=.. encode_ms=..` to stderr. `latency_ms` runs from the input (pointer event,
//!   click, or new canvas size) to the end of the frame that shows its result, layout included.
//! - `VE_SPIKE_ENTRIES` sets the Index size (default 5,000,000).
//!
//! Cutover (#105) deletes this crate.

mod synth;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Instant;

use rune::tok::{self, space, type_};
use rune::{App, AppSpec, Color, Cx, El, FrameOutcome, LiveRev, Shape, Tx, Waker, canvas_with_live, col, el, text};
use ve_core::{Category, CategoryMap, Filter, Index};
use ve_engine::format::{count, size};
use ve_engine::view::Focus;
use ve_ui_model::treemap::{DEFAULT_DEPTH, HitGrid, Rect, Tile, enclosing, layout, tile_name};

/// The Index and what the Treemap reads beside it, built once.
struct Model {
    index: Index,
    filter: Filter,
    categories: CategoryMap,
}

impl Model {
    fn new(index: Index) -> Model {
        let filter = Filter::compute(&index, None);
        Model {
            index,
            filter,
            categories: CategoryMap::builtin(),
        }
    }
}

struct State {
    model: Option<Arc<Model>>,
    root: Focus,
    /// The canvas's size in points, as last laid out.
    size: [f32; 2],
    /// The laid-out tiles, shared with the canvas's paint closure.
    tiles: Rc<RefCell<Vec<Tile>>>,
    grid: HitGrid,
    /// Bumped when `tiles` change, so the canvas rebuilds its shape (and only then).
    rev: LiveRev,
    hovered: Option<usize>,
}

impl Default for State {
    fn default() -> Self {
        State {
            model: None,
            root: Focus::Index,
            size: [0.0, 0.0],
            tiles: Rc::default(),
            grid: HitGrid::default(),
            rev: LiveRev::new(),
            hovered: None,
        }
    }
}

impl State {
    /// Lays out the tiles for the zoom root at the canvas's size, on the UI thread.
    fn relayout(&mut self) {
        let Some(m) = &self.model else { return };
        let [w, h] = self.size;
        if w < 1.0 || h < 1.0 {
            return;
        }
        let started = Instant::now();
        let area = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: w,
            y1: h,
        };
        let tiles = layout(&m.index, &m.filter, &m.categories, self.root, area, DEFAULT_DEPTH);
        let laid = started.elapsed();
        self.grid = HitGrid::build(&tiles, w, h);
        eprintln!(
            "layout: {} tiles at {w:.0}x{h:.0} in {:.2} ms (grid {:.2} ms)",
            tiles.len(),
            laid.as_secs_f64() * 1e3,
            (started.elapsed() - laid).as_secs_f64() * 1e3
        );
        *self.tiles.borrow_mut() = tiles;
        self.hovered = None;
        self.rev.bump();
    }

    /// Zooms into the outermost folder drawn around the hovered tile (the hovered tile itself
    /// when it is a top-level folder).
    fn zoom_in(&mut self) -> bool {
        let (Some(i), Some(m)) = (self.hovered, &self.model) else {
            return false;
        };
        let target = {
            let tiles = self.tiles.borrow();
            std::iter::once(i)
                .chain(enclosing(&tiles, i))
                .rfind(|&t| tiles[t].is_dir && tiles[t].more.is_none())
                .map(|t| tiles[t].id)
        };
        let Some(id) = target.filter(|&id| m.index.is_dir(id)) else {
            return false;
        };
        self.root = Focus::Folder(id);
        self.relayout();
        true
    }

    /// Zooms out one folder; from a Location's root, to the whole Index.
    fn zoom_out(&mut self) -> bool {
        let (Focus::Folder(id), Some(m)) = (self.root, &self.model) else {
            return false;
        };
        self.root = match m.index.parent(id) {
            Some(parent) if m.index.volume_with_root(id).is_none() => Focus::Folder(parent),
            _ => Focus::Index,
        };
        self.relayout();
        true
    }
}

/// What a frame shows the result of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Hover,
    Zoom,
    Resize,
}

thread_local! {
    /// The input the next drawn frame answers, and when it came. Handlers and the frame hook
    /// both run on the UI thread.
    static PENDING: Cell<Option<(Kind, Instant)>> = const { Cell::new(None) };
}

/// Records `kind` for the next drawn frame. A burst of one kind keeps its earliest input (the
/// worst latency); a zoom or resize is never replaced by a hover that follows it.
fn mark(kind: Kind, at: Instant) {
    PENDING.with(|p| {
        let keep = match p.get() {
            Some((k, _)) => k == kind || (kind == Kind::Hover && k != Kind::Hover),
            None => false,
        };
        if !keep {
            p.set(Some((kind, at)));
        }
    });
}

/// The Index size: `VE_SPIKE_ENTRIES`, else 5,000,000.
fn entries() -> usize {
    std::env::var("VE_SPIKE_ENTRIES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5_000_000)
}

fn trace_frame(frame: &rune::FrameEncoded) {
    if frame.outcome() != FrameOutcome::Drawn {
        return;
    }
    let pending = PENDING.with(Cell::take);
    let kind = pending.map_or("other", |(k, _)| match k {
        Kind::Hover => "hover",
        Kind::Zoom => "zoom",
        Kind::Resize => "resize",
    });
    let latency = pending.map_or(f64::NAN, |(_, at)| frame.at().saturating_duration_since(at).as_secs_f64() * 1e3);
    eprintln!(
        "frame-trace: kind={kind} latency_ms={latency:.2} update_ms={:.2} encode_ms={:.2}",
        frame.update_ms().unwrap_or(f64::NAN),
        frame.encode_ms().unwrap_or(f64::NAN)
    );
}

/// The Category colours of the app's dark theme (`crates/ve-app/src/theme.rs`).
fn category_colour(category: Category) -> Color {
    const HEX: [&str; Category::ALL.len()] = [
        "#4a7fbf", "#c98a3d", "#c0638f", "#86a44a", "#8479c4", "#3f9bb8", "#bf7448", "#8a8a85",
    ];
    rune::color::hex(HEX[category as usize]).unwrap_or(Color::WHITE)
}

/// The background between tiles.
fn free() -> Color {
    rune::color::hex("#2e2e2e").unwrap_or(Color::BLACK)
}

/// Every tile as one rectangle: a leaf in its Category colour, a subdivided folder as a faint
/// tint of its Category behind its children.
fn paint(tiles: &[Tile], mut shape: Shape) -> Shape {
    let free = free();
    for t in tiles {
        let vis = t.visible();
        let hue = category_colour(t.category);
        let colour = if t.subdivided {
            free.mix(hue, 0.14 + 0.025 * f32::from(t.level))
        } else {
            hue
        };
        shape = shape.rect([vis.x0, vis.y0, vis.width(), vis.height()], colour);
    }
    shape
}

fn setup(_: &mut State, waker: Waker) {
    // A headless `--snap` shows its scene's small Index; it builds no large one.
    if rune::is_headless() {
        return;
    }
    let entries = entries();
    thread::Builder::new()
        .name("spike-index".into())
        .spawn(move || {
            let started = Instant::now();
            let index = synth::index(entries);
            let built = started.elapsed();
            let model = Model::new(index);
            eprintln!(
                "index: {} Entries built in {:.1} s, Filter in {:.1} s",
                model.index.live_count(),
                built.as_secs_f64(),
                (started.elapsed() - built).as_secs_f64()
            );
            let _ = LOADED.set(Arc::new(model));
            waker();
        })
        .expect("spawn index thread");
}

static LOADED: OnceLock<Arc<Model>> = OnceLock::new();

fn poll(s: &mut State, _: f64, _: &mut Tx) -> bool {
    if s.model.is_some() {
        return false;
    }
    let Some(model) = LOADED.get() else { return false };
    s.model = Some(model.clone());
    s.relayout();
    true
}

/// The line above the Treemap: the hovered Entry, else what is shown.
fn caption(s: &State) -> String {
    let Some(m) = &s.model else {
        return "Building the Index…".to_owned();
    };
    let tiles = s.tiles.borrow();
    match s.hovered.and_then(|i| tiles.get(i)) {
        Some(t) => match t.more {
            Some((n, bytes)) => format!("{} more in {} · {}", count(n as u64), tile_name(&m.index, t.id), size(bytes)),
            None => format!(
                "{} · {} · {}",
                tile_name(&m.index, t.id),
                if t.is_dir { "Folder" } else { t.category.name() },
                size(m.filter.totals(&m.index, t.id).on_disk)
            ),
        },
        None => {
            let shown = match s.root {
                Focus::Index => "Index".to_owned(),
                Focus::Folder(id) => tile_name(&m.index, id).into_owned(),
            };
            format!(
                "{shown} · {} Entries · {} tiles",
                count(m.index.live_count() as u64),
                count(tiles.len() as u64)
            )
        }
    }
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(cx.system_dark());
    let tiles = s.tiles.clone();
    let canvas = canvas_with_live(&s.rev, move |_, _, shape| paint(&tiles.borrow(), shape))
        .key("treemap/tiles")
        .w_full()
        .h_full();
    let outline = s.hovered.and_then(|i| s.tiles.borrow().get(i).map(|t| t.visible())).map(|r| {
        el().key("treemap/hover")
            .absolute(r.x0, r.y0)
            .size(r.width(), r.height())
            .border(2.0, Color::WHITE)
    });
    let treemap = el()
        .key("treemap")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(free())
        .on_layout_tx(|s: &mut State, [_, _, w, h], tx| {
            if [w, h] == s.size {
                tx.live_only();
                return;
            }
            mark(Kind::Resize, Instant::now());
            s.size = [w, h];
            s.relayout();
        })
        .on_pointer_move_local(|s: &mut State, p, tx| {
            let hit = s.grid.hit(&s.tiles.borrow(), p.x, p.y);
            if hit == s.hovered {
                tx.live_only();
                return;
            }
            mark(Kind::Hover, tx.input_time().unwrap_or_else(Instant::now));
            s.hovered = hit;
        })
        .on_hover_change(|s: &mut State, inside, tx| {
            if inside || s.hovered.is_none() {
                tx.live_only();
                return;
            }
            mark(Kind::Hover, tx.input_time().unwrap_or_else(Instant::now));
            s.hovered = None;
        })
        .on_press(|s: &mut State, tx: &mut Tx| {
            let at = tx.input_time().unwrap_or_else(Instant::now);
            if s.zoom_in() {
                mark(Kind::Zoom, at);
            }
        })
        .on_secondary_press(|s: &mut State, _, tx| {
            let at = tx.input_time().unwrap_or_else(Instant::now);
            if s.zoom_out() {
                mark(Kind::Zoom, at);
            }
        })
        .child(canvas)
        .children(outline);
    col()
        .w_full()
        .h_full()
        .gap(space::S3)
        .padding(space::S3)
        .fill(t.bg)
        .child(text(caption(s).as_str()).key("caption").font(type_::BODY).color(t.text).truncate())
        .child(treemap)
}

/// How many times [`layout_bench`] lays out each zoom level.
const BENCH_RUNS: usize = 20;

/// The env var `VE_SPIKE_LAYOUT_BENCH`: no window; times `layout` alone, with no Rune, at the
/// sandbox's canvas size for each zoom level from the whole Index down to a Package, so a zoom's
/// frame time splits into the model's layout and Rune's frame.
fn layout_bench(entries: usize) {
    let model = Model::new(synth::index(entries));
    let area = Rect {
        x0: 0.0,
        y0: 0.0,
        x1: 1416.0,
        y1: 848.0,
    };
    let mut root = Focus::Index;
    for level in ["Index", "Location", "Area", "Project", "Package"] {
        let mut times: Vec<f64> = Vec::new();
        let mut tiles = Vec::new();
        for _ in 0..BENCH_RUNS {
            let started = Instant::now();
            tiles = layout(&model.index, &model.filter, &model.categories, root, area, DEFAULT_DEPTH);
            times.push(started.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(f64::total_cmp);
        // Nearest-rank percentiles.
        let at = |p: f64| times[((p * times.len() as f64).ceil() as usize).clamp(1, times.len()) - 1];
        println!(
            "layout-bench: {level}: {} tiles, min {:.1} ms, median {:.1} ms, p95 {:.1} ms, max {:.1} ms",
            tiles.len(),
            times[0],
            at(0.5),
            at(0.95),
            times[times.len() - 1]
        );
        // One level down: the largest folder directly under this root (tiles come largest first).
        let Some(next) = tiles.iter().find(|t| t.is_dir && t.parent.is_none() && t.more.is_none()) else {
            break;
        };
        root = Focus::Folder(next.id);
    }
}

fn main() {
    if std::env::var_os("VE_SPIKE_LAYOUT_BENCH").is_some() {
        layout_bench(entries());
        return;
    }
    let spec = AppSpec::<State> {
        scenes: &[("small", |s| {
            s.model = Some(Arc::new(Model::new(synth::index(100_000))));
        })],
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("View Everything (Treemap spike)", (1440.0, 900.0), State::default, view)
    };
    App::new(spec).on_frame_encoded(trace_frame).run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn runtime(model: &Arc<Model>) -> Runtime<State> {
        let state = State {
            model: Some(model.clone()),
            ..State::default()
        };
        let mut rt = Runtime::new(
            state,
            view,
            (800.0, 600.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        // The first frame lays out the canvas; its size lays out the tiles.
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    /// The tiles the spike lays out for `root` in the canvas `rt` shows, and the canvas's origin.
    fn tiles(rt: &Runtime<State>, model: &Model, root: Focus) -> (Vec<Tile>, [f32; 2]) {
        let ([x, y, w, h], _) = rt.presented("treemap").expect("treemap drawn");
        let area = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: w,
            y1: h,
        };
        (
            layout(&model.index, &model.filter, &model.categories, root, area, DEFAULT_DEPTH),
            [x, y],
        )
    }

    #[test]
    fn hover_names_the_entry_under_the_pointer() {
        let model = Arc::new(Model::new(synth::index(100_000)));
        let mut rt = runtime(&model);
        let (tiles, [x, y]) = tiles(&rt, &model, Focus::Index);
        let leaf = tiles
            .iter()
            .find(|t| !t.subdivided && t.rect.width() > 20.0 && t.rect.height() > 20.0)
            .expect("a large leaf tile");
        let r = leaf.rect;
        rt.pointer_move(x + (r.x0 + r.x1) / 2.0, y + (r.y0 + r.y1) / 2.0);
        rt.frame(2.0 / 60.0);
        let name = model.index.display_name(leaf.id).into_owned();
        let a11y = rt.a11y_json();
        assert!(a11y.contains(&name), "{name} missing from {a11y}");
    }

    #[test]
    fn a_click_zooms_into_the_folder_under_the_pointer() {
        let model = Arc::new(Model::new(synth::index(100_000)));
        let mut rt = runtime(&model);
        let (tiles, [x, y]) = tiles(&rt, &model, Focus::Index);
        // The Location's root is the only top-level tile; its first child is an Area.
        let area = tiles
            .iter()
            .find(|t| t.parent == Some(0) && t.is_dir && t.rect.width() > 20.0)
            .expect("an Area tile");
        let r = area.visible();
        let (px, py) = (x + r.x0 + 3.0, y + r.y0 + 3.0);
        rt.pointer_move(px, py);
        rt.frame(2.0 / 60.0);
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(3.0 / 60.0);
        rt.frame(4.0 / 60.0);
        // Zoomed into the Location's root, the outermost folder around the pointer.
        let root = tiles[0].id;
        let caption_shown = rt.a11y_json();
        rt.pointer_move(-10.0, -10.0);
        rt.frame(5.0 / 60.0);
        let a11y = rt.a11y_json();
        let name = model.index.display_name(root).into_owned();
        assert!(
            a11y.contains(&format!("{name} · ")),
            "{name} not the zoom root in {a11y} (hovered: {caption_shown})"
        );
    }

    #[test]
    fn tiles_paint_in_their_category_colours() {
        let model = Model::new(synth::index(100_000));
        let area = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: 800.0,
            y1: 600.0,
        };
        let top = layout(&model.index, &model.filter, &model.categories, Focus::Index, area, DEFAULT_DEPTH);
        // At the Index the Depth ends at the Projects; inside one, files show.
        let project = top.iter().find(|t| t.level == 3 && t.is_dir).expect("a Project tile").id;
        let tiles = layout(
            &model.index,
            &model.filter,
            &model.categories,
            Focus::Folder(project),
            area,
            DEFAULT_DEPTH,
        );
        let leaf = tiles.iter().find(|t| !t.is_dir && t.more.is_none()).expect("a file tile");
        assert_eq!(model.categories.of_name(&model.index.display_name(leaf.id)), leaf.category);
        assert_ne!(category_colour(Category::Video), category_colour(Category::Code));
        assert!(!paint(&tiles, Shape::new()).is_empty());
    }
}
