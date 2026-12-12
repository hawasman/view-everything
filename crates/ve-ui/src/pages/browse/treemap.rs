//! The Treemap beside Browse's lists: Filtered Sizes as nested rectangles, coloured by Category
//! or Owner kind, laid out off the UI thread (`ve_ui_model::treemap::Layouter`) whenever the View,
//! the panel's size or the Depth change. Hover names a tile and the folders around it; a click
//! selects its Entry in the lists; a double-click zooms the Query into its folder; the path above
//! zooms back out. Depth, Colour by and Export PNG are in its title rows, which wrap in a narrow
//! column (#108).
//!
//! Nothing here reads the Index on the UI thread: a layout arrives with every tile's name and
//! sizes ([`Laid`]), so drawing, hovering and the tooltip read only it.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::{Color, Cx, El, KeyEvent, LiveRev, PointerEvent, Shape, Tx, canvas_with_live, col, el, memo, row, text};
use ve_core::{Category, EntryId, OwnerKind};
use ve_engine::format::{count, size};
use ve_ui_model::treemap::{
    AskKey, ColourBy, DEFAULT_DEPTH, HitGrid, Laid, Layouter, MAX_DEPTH, MIN_DEPTH, Rect, Tile, ask_key_of, enclosing, header_h,
};

use crate::actions;
use crate::controls;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind};

/// The least width the Treemap keeps, beside the open Filters column or not.
pub const MIN_W: f32 = 200.0;
/// Leaf tiles labelled with their name and size, largest first, and folder bands named.
const LABELS: usize = 60;
const BANDS: usize = 150;

pub struct TreemapState {
    /// Started with the first Engine the window has; a headless scene has none.
    layouter: Option<Layouter>,
    /// The newest finished layout; it may trail the View by one layout.
    pub laid: Option<Arc<Laid>>,
    /// Each tile's position in `laid`, by Entry (the "N more" tiles left out).
    by_id: HashMap<EntryId, usize>,
    /// The Categories the leaf tiles show, for the legend.
    seen: [bool; Category::ALL.len()],
    grid: HitGrid,
    /// Bumped when the tiles or their colours change, so the canvas rebuilds its shape (and only then).
    rev: LiveRev,
    /// What the canvas last painted: the layout, the theme and the colouring.
    painted: Cell<Option<(usize, bool, ColourBy)>>,
    /// The drawing area's size, as last laid out.
    pub size: [f32; 2],
    /// The tile under the pointer, and the pointer in the drawing area.
    hovered: Option<(usize, [f32; 2])>,
    pub depth: u8,
    pub colour_by: ColourBy,
    /// The Depth and Colour by were read from the Settings.
    loaded: bool,
    /// Counts layouts shown, so memos of the labels know when to build again.
    generation: usize,
    /// The headless scene's Index and View, laid out on the UI thread (it has no Engine).
    scene: Option<Box<(ve_core::Index, Arc<ve_engine::view::View>)>>,
}

impl Default for TreemapState {
    fn default() -> TreemapState {
        TreemapState {
            layouter: None,
            laid: None,
            by_id: HashMap::new(),
            seen: [false; Category::ALL.len()],
            grid: HitGrid::default(),
            rev: LiveRev::new(),
            painted: Cell::new(None),
            size: [0.0, 0.0],
            hovered: None,
            depth: DEFAULT_DEPTH,
            colour_by: ColourBy::Category,
            loaded: false,
            generation: 0,
            scene: None,
        }
    }
}

impl TreemapState {
    /// Shows a finished layout.
    pub fn show(&mut self, laid: Laid) {
        self.by_id = laid
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| t.more.is_none())
            .map(|(i, t)| (t.id, i))
            .collect();
        self.seen = [false; Category::ALL.len()];
        for t in laid.tiles.iter().filter(|t| !t.subdivided && t.more.is_none()) {
            self.seen[t.category as usize] = true;
        }
        let [w, h] = laid.key.2.map(|v| v as f32);
        self.grid = HitGrid::build(&laid.tiles, w, h);
        self.laid = Some(Arc::new(laid));
        self.hovered = None;
        self.generation += 1;
    }

    /// Whether the tiles shown are the ones last asked for: hit-testing is off until they are.
    fn current(&self) -> bool {
        let shown = self.laid.as_ref().map(|l| ask_key_of(l.key));
        let asked: Option<AskKey> = self.layouter.as_ref().and_then(Layouter::asked);
        asked.is_none() || shown == asked
    }

    /// The tile under the pointer.
    #[cfg(test)]
    pub fn hovered_tile(&self) -> Option<usize> {
        self.hovered.map(|(i, _)| i)
    }

    fn tiles(&self) -> &[Tile] {
        self.laid.as_ref().map_or(&[], |l| &l.tiles)
    }
}

/// The colour of an Owner kind (or of no Owner): Category colours, as rc.1 had them.
pub fn owner_colour(p: &Palette, kind: Option<OwnerKind>) -> Color {
    p.category(match kind {
        Some(OwnerKind::System) => Category::Image,
        Some(OwnerKind::Program) => Category::Video,
        Some(OwnerKind::Game) => Category::Archive,
        Some(OwnerKind::Project) => Category::Audio,
        None => Category::Other,
    })
}

/// A tile's colour under the colouring.
fn hue(p: &Palette, by: ColourBy, t: &Tile) -> Color {
    match by {
        ColourBy::Category => p.category(t.category),
        ColourBy::OwnerKind => owner_colour(p, t.owner),
    }
}

/// A colour muted for a tile `level` folders deep: a little toward the muted ink, then one step
/// toward the text colour (lighter in dark, darker in light) per level, up to 5 steps.
fn shade(color: Color, level: u8, p: &Palette) -> Color {
    let step = f32::from(level.saturating_sub(1).min(4));
    color.mix(p.muted, 0.15).mix(p.text, 0.04 * step)
}

/// What a tile paints: an "N more" tile a muted grey, a subdivided folder a faint tint of its
/// colour behind its children, anything else its shaded colour.
fn fill(p: &Palette, by: ColourBy, t: &Tile) -> Color {
    let step = f32::from(t.level.saturating_sub(1).min(4));
    if t.more.is_some() {
        p.free.mix(p.muted, 0.3)
    } else if t.subdivided {
        p.free.mix(hue(p, by, t), 0.14 + 0.025 * step)
    } else {
        shade(hue(p, by, t), t.level, p)
    }
}

/// Every tile as one rectangle, with a strip of its colour across the top of each top-level folder.
fn paint(tiles: &[Tile], p: &Palette, by: ColourBy, mut shape: Shape) -> Shape {
    for t in tiles {
        let vis = t.visible();
        if vis.width() <= 0.0 || vis.height() <= 0.0 {
            continue;
        }
        let rect = [vis.x0, vis.y0, vis.width(), vis.height()];
        let colour = fill(p, by, t);
        shape = if !t.subdivided && vis.width() > 24.0 && vis.height() > 24.0 {
            shape.rounded_rect(rect, 2.0, colour)
        } else {
            shape.rect(rect, colour)
        };
        if t.subdivided && t.parent.is_none() {
            shape = shape.rect([vis.x0, vis.y0, vis.width(), 2.0], hue(p, by, t));
        }
    }
    shape
}

/// At the start of a frame: starts the Layouter, takes a finished layout, and asks for one when
/// the View, size or Depth changed while Browse shows. Returns whether the view must run again.
pub fn poll(s: &mut State) -> bool {
    let tm = &mut s.browse.treemap;
    if !tm.loaded {
        tm.loaded = true;
        tm.depth = s.settings.settings.treemap_depth.clamp(MIN_DEPTH, MAX_DEPTH);
        tm.colour_by = s.settings.settings.treemap_colour_by;
    }
    if tm.layouter.is_none()
        && let Some(engine) = &s.engine
    {
        let categories = ve_ui_model::settings::load_categories().unwrap_or_else(|_| ve_core::CategoryMap::builtin());
        tm.layouter = Some(Layouter::start_described(
            engine.shared.clone(),
            categories,
            Arc::new(actions::wake),
        ));
    }
    let mut changed = false;
    if let Some(laid) = tm.layouter.as_ref().and_then(Layouter::finished_laid) {
        tm.show(laid);
        changed = true;
    }
    ask(s);
    changed
}

/// Asks for tiles of the View at the panel's size and Depth, unless already asked.
fn ask(s: &mut State) {
    let tm = &mut s.browse.treemap;
    let [w, h] = tm.size;
    if s.page != ve_engine::ui::Page::Browse || w < 1.0 || h < 1.0 {
        return;
    }
    if let (Some(layouter), Some(view)) = (tm.layouter.as_mut(), s.browse.view.as_ref()) {
        layouter.ask(view, (w, h), tm.depth);
    } else if let Some(scene) = &tm.scene {
        let shown = tm.laid.as_ref().map(|l| ask_key_of(l.key));
        if shown != Some((scene.1.id, [w.round() as i32, h.round() as i32], tm.depth)) {
            let categories = ve_core::CategoryMap::builtin();
            let laid = ve_ui_model::treemap::lay(&scene.0, &scene.1, &categories, (w, h), tm.depth);
            tm.show(laid);
        }
    }
}

fn set_depth(s: &mut State, depth: u8) {
    let depth = depth.clamp(MIN_DEPTH, MAX_DEPTH);
    if depth == s.browse.treemap.depth {
        return;
    }
    s.browse.treemap.depth = depth;
    s.browse.treemap.hovered = None;
    s.settings.settings.treemap_depth = depth;
    save(s);
    ask(s);
}

fn set_colour_by(s: &mut State, by: ColourBy) {
    if by == s.browse.treemap.colour_by {
        return;
    }
    s.browse.treemap.colour_by = by;
    s.settings.settings.treemap_colour_by = by;
    save(s);
}

/// Keeps the Depth and Colour by in the Settings, as rc.1 did. A headless run saves nothing.
fn save(s: &mut State) {
    let Some(engine) = s.engine.clone() else { return };
    if let Err(e) = s.settings.settings.save(|| engine.permissions().list()) {
        actions::say(s, format!("Could not save settings: {e}"));
    }
}

/// The tile under a point of the drawing area, while the tiles shown are the ones asked for.
fn hit(s: &State, x: f32, y: f32) -> Option<usize> {
    let tm = &s.browse.treemap;
    if !tm.current() {
        return None;
    }
    tm.grid.hit(tm.tiles(), x, y)
}

/// A click: the hovered tile's Entry is selected in the lists (an "N more" tile stands for its folder).
fn select(s: &mut State) {
    let Some((i, _)) = s.browse.treemap.hovered else { return };
    let Some(id) = s.browse.treemap.tiles().get(i).map(|t| t.id) else {
        return;
    };
    let Some(query) = s.browse.view.as_ref().map(|v| v.query.clone()) else {
        return;
    };
    super::reveal(s, id, query);
}

/// A double-click: the Query zooms into the folder of the hovered tile.
fn zoom(s: &mut State) {
    let Some((i, _)) = s.browse.treemap.hovered else { return };
    let tm = &s.browse.treemap;
    let Some(laid) = &tm.laid else { return };
    let t = &laid.tiles[i];
    // A file zooms into the folder it is drawn in, or the zoom root's own.
    let folder = if t.is_dir || t.more.is_some() {
        Some(t.id)
    } else {
        t.parent.map(|p| laid.tiles[p].id).or_else(|| laid.key.1.folder())
    };
    if folder.is_some() {
        s.browse.treemap.hovered = None;
        actions::zoom(s, folder);
    }
}

/// Writes the tiles as drawn to a PNG file in the Downloads folder: the panel's colours, without
/// the text. The window has no Save dialog (see `actions::export`).
fn export_png(s: &mut State, p: &Palette) {
    let tm = &s.browse.treemap;
    let Some(laid) = tm.laid.clone().filter(|l| !l.tiles.is_empty()) else {
        actions::say(s, "Nothing to export yet.");
        return;
    };
    let rgb = |c: Color| {
        let h = c.hex();
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
        [byte(1), byte(3), byte(5)]
    };
    let free = rgb(p.free);
    let by = tm.colour_by;
    // Subdivided folders show only as the gaps between their children: the background.
    let blocks: Vec<ve_ui_model::export::Block> = laid
        .tiles
        .iter()
        .filter(|t| !t.subdivided)
        .flat_map(|t| {
            let (r, inner) = (t.rect, t.visible());
            [
                ve_ui_model::export::Block {
                    rect: [r.x0, r.y0, r.x1, r.y1],
                    rgb: free,
                },
                ve_ui_model::export::Block {
                    rect: [inner.x0, inner.y0, inner.x1, inner.y1],
                    rgb: rgb(fill(p, by, t)),
                },
            ]
        })
        .collect();
    let [w, h] = laid.key.2.map(|v| v as f32);
    actions::later(
        "treemap png",
        move || {
            let path = free_name(&downloads(), "treemap");
            let written = ve_ui_model::export::encode_png(w, h, free, &blocks).and_then(|png| std::fs::write(&path, png));
            match written {
                Ok(()) => format!("Exported the Treemap to {}", path.display()),
                Err(e) => format!("Could not export to {}: {e}", path.display()),
            }
        },
        actions::say,
    );
}

/// The Downloads folder, else the home folder, else the working folder (as Export CSV's).
fn downloads() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let downloads = std::env::var_os("XDG_DOWNLOAD_DIR")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join("Downloads")))
        .filter(|d| d.is_dir());
    downloads.or(home).unwrap_or_else(|| PathBuf::from("."))
}

/// `dir/name.png`, or `name (2).png` and on when that is taken.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    (1..)
        .map(|n| match n {
            1 => dir.join(format!("{name}.png")),
            n => dir.join(format!("{name} ({n}).png")),
        })
        .find(|p| !p.exists())
        .expect("some name is free")
}

/// The title rows: Treemap and how to use it, Depth and Export PNG, Colour by, then the path of
/// what is shown. Each row wraps, so a narrow column keeps every control in reach (#108).
fn header(s: &State, p: &Palette) -> El {
    let tm = &s.browse.treemap;
    let depth = row()
        .key("treemap/depth")
        .gap(theme::TIGHT)
        .center_y()
        .child(widgets::caption("Depth", p))
        .child(widgets::button(
            "treemap/depth/less",
            "−",
            Kind::Ghost,
            tm.depth <= MIN_DEPTH,
            p,
            |s: &mut State, _: &mut Tx| set_depth(s, s.browse.treemap.depth.saturating_sub(1)),
        ))
        .child(
            text(tm.depth.to_string().as_str())
                .key("treemap/depth/value")
                .font(theme::BODY)
                .color(p.text),
        )
        .child(widgets::button(
            "treemap/depth/more",
            "+",
            Kind::Ghost,
            tm.depth >= MAX_DEPTH,
            p,
            |s: &mut State, _: &mut Tx| set_depth(s, s.browse.treemap.depth + 1),
        ));
    let palette = *p;
    let title = row()
        .key("treemap/title")
        .w_full()
        .flex_wrap()
        .gap(theme::INNER)
        .center_y()
        .child(text("Treemap").font(theme::BODY_STRONG).color(p.text))
        .child(
            widgets::caption("Filtered Size · double-click a folder to zoom", p)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(depth)
        .child(widgets::button(
            "treemap/export",
            "Export PNG",
            Kind::Ghost,
            tm.laid.is_none(),
            p,
            move |s: &mut State, _: &mut Tx| export_png(s, &palette),
        ));
    let colour_by = row()
        .key("treemap/colour-by")
        .w_full()
        .flex_wrap()
        .gap(theme::INNER)
        .center_y()
        .child(widgets::caption("Colour by", p))
        .child(controls::segmented(
            "treemap/colour-by/choice",
            &["Category", "Owner kind"],
            usize::from(tm.colour_by == ColourBy::OwnerKind),
            p,
            |s: &mut State, i, _| set_colour_by(s, if i == 0 { ColourBy::Category } else { ColourBy::OwnerKind }),
        ));
    col()
        .key("treemap/header")
        .w_full()
        .gap(theme::INNER)
        .child(title)
        .child(colour_by)
        .children(tm.laid.as_ref().map(|l| path(l, p)))
}

/// Where the Treemap is: Index / home / mohammed, and its size. A crumb zooms the Query there.
fn path(laid: &Laid, p: &Palette) -> El {
    let last = laid.path.len();
    let crumb = |key: String, words: &str, here: bool, folder: Option<EntryId>| {
        let t = text(words)
            .font(if here { theme::BODY_STRONG } else { theme::SMALL })
            .color(if here { p.text } else { p.muted })
            .truncate();
        row()
            .key(key)
            .role("link")
            .label(words)
            .min_w(0.0)
            .on_press(move |s: &mut State, _: &mut Tx| actions::zoom(s, folder))
            .child(t)
    };
    let mut r =
        row()
            .key("treemap/path")
            .w_full()
            .gap(theme::TIGHT)
            .center_y()
            .child(crumb("treemap/path/index".into(), "Index", last == 0, None));
    for (i, (id, name)) in laid.path.iter().enumerate() {
        r = r.child(text("/").font(theme::SMALL).color(p.muted)).child(crumb(
            format!("treemap/path/{}", id.0),
            name,
            i + 1 == last,
            Some(*id),
        ));
    }
    r.child(
        text(size(laid.root_on_disk).as_str())
            .key("treemap/path/size")
            .font(theme::SMALL)
            .color(p.muted)
            .ml(theme::TIGHT),
    )
}

/// What the colours mean: the Categories the tiles show, or every Owner kind.
fn legend(s: &State, p: &Palette) -> El {
    let tm = &s.browse.treemap;
    let item = |name: &str, colour: Color| {
        row()
            .key(format!("treemap/legend/{name}"))
            .gap(theme::TIGHT + 2.0)
            .center_y()
            .child(widgets::dot(colour))
            .child(widgets::caption(name, p))
    };
    let mut r = row().key("treemap/legend").w_full().flex_wrap().gap(theme::INNER).center_y();
    match tm.colour_by {
        ColourBy::Category => {
            for c in Category::ALL.into_iter().filter(|c| tm.seen[*c as usize]) {
                r = r.child(item(c.name(), p.category(c)));
            }
        }
        ColourBy::OwnerKind => {
            for k in OwnerKind::ALL {
                r = r.child(item(k.name(), owner_colour(p, Some(k))));
            }
            r = r.child(item("No Owner", owner_colour(p, None)));
        }
    }
    r
}

/// Names and sizes on the tiles with room for them, and the name band of each subdivided folder.
fn labels(laid: &Laid, p: &Palette) -> El {
    let mut layer = el().key("treemap/labels").absolute(0.0, 0.0).w_full().h_full().a11y_hidden();
    let leaves = laid
        .tiles
        .iter()
        .zip(&laid.facts)
        .filter(|(t, f)| !t.subdivided && t.more.is_none() && !f.name.is_empty() && t.rect.width() > 70.0 && t.rect.height() > 40.0)
        .take(LABELS);
    for (t, f) in leaves {
        let r = t.rect;
        layer = layer.child(
            col()
                .absolute(r.x0 + 1.0, r.y0 + 1.0)
                .size(r.width() - 2.0, r.height() - 2.0)
                .clip_rounded(0.0)
                .px(theme::INNER)
                .py(theme::TIGHT + 2.0)
                .children(f.folder.as_ref().map(|folder| {
                    text(format!("{folder}/").as_str())
                        .font(theme::SMALL)
                        .color(p.on_primary.alpha(0.8))
                        .truncate()
                }))
                .child(text(f.name.as_str()).font(theme::SMALL).color(p.on_primary).truncate())
                .child(text(size(f.on_disk).as_str()).font(theme::SMALL).color(p.on_primary)),
        );
    }
    let bands = laid
        .tiles
        .iter()
        .zip(&laid.facts)
        .filter(|(t, f)| t.subdivided && !f.name.is_empty())
        .take(BANDS);
    for (t, f) in bands {
        let vis = t.visible();
        let mut band = row()
            .absolute(vis.x0, vis.y0)
            .size(vis.width(), header_h(t.level))
            .px(theme::TIGHT + 2.0)
            .gap(theme::TIGHT + 2.0)
            .center_y()
            .child(
                text(f.name.as_str())
                    .font(theme::SMALL)
                    .color(p.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
        if vis.width() >= 110.0 {
            band = band.child(text(size(f.on_disk).as_str()).font(theme::SMALL).color(p.muted));
        }
        layer = layer.child(band);
    }
    layer
}

/// The tooltip of tile `i` at the pointer `at`: the path to it, its sizes and share of the zoom
/// root, its Owner, then the folders around it with theirs. Opens below and right of the pointer,
/// flipping near an edge.
fn tooltip(laid: &Laid, i: usize, at: [f32; 2], area: [f32; 2], p: &Palette) -> El {
    let t = &laid.tiles[i];
    let f = &laid.facts[i];
    let whole = laid.root_on_disk.max(1);
    let share = |bytes: u64| bytes as f64 * 100.0 / whole as f64;
    let root = laid.path.last().map_or("Index", |(_, n)| n.as_str());
    let around = enclosing(&laid.tiles, i);
    let mut names: Vec<&str> = laid.path.iter().map(|(_, n)| n.as_str()).collect();
    names.extend(around.iter().rev().map(|&a| laid.facts[a].name.as_str()));
    if t.more.is_none() {
        names.push(f.name.as_str());
    }
    let (title, first, second) = match t.more {
        Some((n, bytes)) => (
            format!("{} more", count(n as u64)),
            format!("{} on disk · {} smaller items", size(bytes), count(n as u64)),
            format!("{:.1}% of {root}", share(bytes)),
        ),
        None => (
            f.name.clone(),
            if t.is_dir {
                format!("{} on disk · {} files", size(f.on_disk), count(f.files))
            } else {
                format!("{} on disk · {}", size(f.on_disk), t.category.name())
            },
            format!("{} size · {:.1}% of {root}", size(f.logical), share(f.on_disk)),
        ),
    };
    let line = |words: &str, strong: bool, faint: bool| {
        text(words)
            .font(if strong { theme::BODY_STRONG } else { theme::SMALL })
            .color(if faint { p.on_primary.alpha(0.8) } else { p.on_primary })
            .truncate()
    };
    let mut tip = col()
        .key("treemap/tip")
        .max_w(460.0)
        .px(theme::INNER + 2.0)
        .py(theme::TIGHT + 2.0)
        .gap(2.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.primary)
        .child(line(&names.join(" › "), false, true))
        .child(line(&title, true, false))
        .child(line(&first, false, false))
        .child(line(&second, false, false));
    if let Some((name, kind, detail)) = &f.owner {
        let detail = if detail.is_empty() { String::new() } else { format!(" ({detail})") };
        tip = tip.child(line(&format!("Owner: {name} · {}{detail}", kind.name()), false, false));
    }
    for &a in &around {
        let af = &laid.facts[a];
        tip = tip.child(line(
            &format!("in {} · {} · {:.1}%", af.name, size(af.on_disk), share(af.on_disk)),
            false,
            true,
        ));
    }
    // Room it needs at most, to flip before it would leave the drawing area.
    let x = if at[0] + 280.0 > area[0] {
        (at[0] - 294.0).max(0.0)
    } else {
        at[0] + 14.0
    };
    let y = if at[1] + 130.0 > area[1] {
        (at[1] - 144.0).max(0.0)
    } else {
        at[1] + 14.0
    };
    tip.absolute(x, y)
}

/// An outline drawn over a tile.
fn outline(key: String, r: Rect, width: f32, colour: Color) -> El {
    el().key(key)
        .absolute(r.x0, r.y0)
        .size(r.width().max(0.0), r.height().max(0.0))
        .border(width, colour)
        .a11y_hidden()
}

/// The tiles of the Entries the list shown selects: each one's own tile, else the nearest folder
/// of it the Treemap draws (as far as the tree lists its folders).
fn selected_tiles(s: &State) -> Vec<usize> {
    let tm = &s.browse.treemap;
    if tm.by_id.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<usize> = super::selected_ancestry(s)
        .into_iter()
        .filter_map(|chain| chain.into_iter().find_map(|id| tm.by_id.get(&id).copied()))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// The panel.
pub fn view(s: &State, _: &mut Cx<State>, p: &Palette) -> El {
    let tm = &s.browse.treemap;
    let by = tm.colour_by;
    let laid = tm.laid.clone();
    // The canvas rebuilds its shape only for new tiles, another theme or another colouring.
    let painted = Some((tm.generation, p.dark, by));
    if tm.painted.get() != painted {
        tm.painted.set(painted);
        tm.rev.bump();
    }
    let palette = *p;
    let tiles = laid.clone();
    let canvas = canvas_with_live(&tm.rev, move |_, _, shape| match &tiles {
        Some(l) => paint(&l.tiles, &palette, by, shape),
        None => shape,
    })
    .key("treemap/tiles")
    .w_full()
    .h_full()
    .a11y_hidden();
    let mut surface = el()
        .key("treemap/surface")
        .label("Treemap")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(theme::RADIUS_CARD)
        .clip_rounded(theme::RADIUS_CARD)
        .fill(p.free)
        .on_layout_tx(|s: &mut State, [_, _, w, h], tx| {
            if [w, h] == s.browse.treemap.size {
                tx.live_only();
                return;
            }
            s.browse.treemap.size = [w, h];
            ask(s);
        })
        .on_pointer_move_local(|s: &mut State, e: PointerEvent, tx| {
            let hit = hit(s, e.x, e.y);
            let tm = &mut s.browse.treemap;
            match (hit, tm.hovered) {
                (None, None) => tx.live_only(),
                (Some(i), _) => tm.hovered = Some((i, [e.x, e.y])),
                (None, Some(_)) => tm.hovered = None,
            }
        })
        .on_hover_change(|s: &mut State, inside, tx| {
            if inside || s.browse.treemap.hovered.is_none() {
                tx.live_only();
            } else {
                s.browse.treemap.hovered = None;
            }
        })
        .on_press(|s: &mut State, _: &mut Tx| select(s))
        // Takes focus on a click, as a list does, so its keys reach Browse's body: Delete there
        // moves the selection a click made here to the Trash (#163). It handles none itself.
        .focusable(true)
        .on_key(|_: &mut State, _: &KeyEvent, _: &mut Tx| false)
        .on_double_press(|s: &mut State, _: &mut Tx| zoom(s))
        .on_secondary_press(|s: &mut State, at, _| {
            let Some(id) = s
                .browse
                .treemap
                .hovered
                .and_then(|(i, _)| s.browse.treemap.tiles().get(i).map(|t| t.id))
            else {
                return;
            };
            actions::open_menu(s, vec![id], id, at);
        })
        .child(canvas);
    if let Some(l) = &laid {
        let generation = tm.generation;
        surface = surface.child(memo("treemap/labels", (generation, p.dark), || labels(l, p)));
        for i in selected_tiles(s) {
            surface = surface.child(outline(format!("treemap/selected/{i}"), l.tiles[i].rect.shrink(1.0), 2.0, p.text));
        }
        if let Some((i, at)) = tm.hovered.filter(|&(i, _)| i < l.tiles.len() && !l.facts.is_empty()) {
            for a in enclosing(&l.tiles, i) {
                surface = surface.child(outline(format!("treemap/around/{a}"), l.tiles[a].rect.shrink(0.5), 1.5, p.accent));
            }
            surface = surface
                .child(outline("treemap/hover".into(), l.tiles[i].rect.shrink(0.5), 1.5, p.text))
                .child(tooltip(l, i, at, tm.size, p));
        }
    }
    let empty = match (&s.engine, &s.browse.view, &laid) {
        (None, _, None) => Some("No Index is loaded in this window."),
        (Some(_), None, _) => Some("Reading the Index…"),
        (_, Some(_), Some(l)) if l.tiles.is_empty() => Some("Nothing the Query matches has a size."),
        _ => None,
    };
    col()
        .key("browse/treemap")
        .w_full()
        .h_full()
        .min_w(0.0)
        .gap(theme::GAP)
        .padding(theme::INNER)
        .radius(theme::RADIUS_CARD)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(header(s, p))
        .children(empty.map(|e| widgets::caption(e, p)))
        .child(surface)
        .child(legend(s, p))
}

/// The headless scene's Treemap: a small Index laid out at once.
pub fn scene(s: &mut State) {
    let (index, view) = scene_index();
    let categories = ve_core::CategoryMap::builtin();
    // Laid out at once for the first frame; again at the panel's size once it is known.
    let laid = ve_ui_model::treemap::lay(&index, &view, &categories, (480.0, 470.0), DEFAULT_DEPTH);
    s.browse.treemap.loaded = true;
    s.browse.treemap.show(laid);
    // The Categories read the View.
    s.browse.view = Some(view.clone());
    s.browse.treemap.scene = Some(Box::new((index, view)));
}

/// A few folders of every Category for the headless scene.
fn scene_index() -> (ve_core::Index, Arc<ve_engine::view::View>) {
    use ve_core::{EntryMeta, Index, SyncState};
    let dir = EntryMeta {
        is_dir: true,
        ..Default::default()
    };
    let mut index = Index::new();
    let volume = index.add_volume(Path::new("/home"), "ext4", "home", dir, SyncState::Walk);
    let root = index.volume(volume).expect("the Volume").root;
    let folders: [(&str, &[(&str, u64)]); 6] = [
        ("Videos", &[("trip.mkv", 21_000), ("talk.mp4", 9_000), ("clip.mp4", 2_400)]),
        (
            "Projects",
            &[("app.tar", 6_000), ("main.rs", 300), ("notes.pdf", 900), ("build.log", 1_500)],
        ),
        ("Photos", &[("raw.png", 5_000), ("beach.jpg", 3_200), ("cat.jpg", 1_100)]),
        ("Music", &[("album.flac", 4_100), ("single.mp3", 800)]),
        ("Downloads", &[("setup.exe", 2_600), ("archive.zip", 3_900), ("paper.pdf", 700)]),
        ("Documents", &[("report.docx", 1_200), ("taxes.pdf", 600)]),
    ];
    let mut key = 1;
    for (name, files) in folders {
        let folder = index.insert(root, name, dir);
        for &(file, mb) in files {
            let bytes = mb * 1_000_000;
            index.insert(
                folder,
                file,
                EntryMeta {
                    logical: bytes,
                    on_disk: bytes,
                    key,
                    ..Default::default()
                },
            );
            key += 1;
        }
    }
    index.idle();
    let view = super::view_of_index(&index);
    (index, view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scene_lays_out_every_folder_and_names_its_tiles() {
        let (index, view) = scene_index();
        let laid = ve_ui_model::treemap::lay(&index, &view, &ve_core::CategoryMap::builtin(), (480.0, 470.0), 3);
        let names: Vec<&str> = laid.facts.iter().map(|f| f.name.as_str()).collect();
        for folder in ["Videos", "Projects", "Photos", "Music", "Downloads", "Documents"] {
            assert!(names.contains(&folder), "{folder} missing from {names:?}");
        }
        assert_eq!(laid.facts.len(), laid.tiles.len());
        let mut tm = TreemapState::default();
        tm.show(laid);
        assert!(tm.seen[Category::Video as usize]);
        // A point inside the largest leaf hits it.
        let laid = tm.laid.clone().unwrap();
        let (i, t) = laid
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.subdivided)
            .max_by(|a, b| a.1.rect.width().total_cmp(&b.1.rect.width()))
            .unwrap();
        let r = t.rect;
        assert_eq!(tm.grid.hit(&laid.tiles, (r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0), Some(i));
    }

    #[test]
    fn colours_follow_the_colouring_and_deeper_tiles_shade() {
        let (dark, light) = (Palette::dark(), Palette::light());
        assert_eq!(owner_colour(&dark, Some(OwnerKind::Program)), dark.category(Category::Video));
        assert_ne!(owner_colour(&dark, None), owner_colour(&dark, Some(OwnerKind::Game)));
        let c = dark.category(Category::Video);
        assert!(shade(c, 4, &dark).luminance() > shade(c, 1, &dark).luminance());
        let c = light.category(Category::Video);
        assert!(shade(c, 4, &light).luminance() < shade(c, 1, &light).luminance());
    }
}
