use super::*;
use crate::{hooks, keys, shell};
use rune::{App, AppSpec, Env, Runtime};

const KEY: &str = "table/demo";

fn runtime(rows: usize) -> Runtime<State> {
    // As `main` builds the window: the window's keys (Esc) first, the hooks' poll every frame.
    let spec = AppSpec {
        poll: Some(hooks::poll),
        ..AppSpec::new("table", theme::WINDOW, State::default, shell::view)
    };
    let mut rt = App::new(spec)
        .on_key_capture(keys::capture)
        .init(move || {
            let mut s = State::default();
            crate::scenes::SCENES.iter().find(|(n, _)| *n == "table").expect("table scene").1(&mut s);
            s.table_demo = Some(demo::table(rows));
            s
        })
        .headless_runtime(
            theme::WINDOW,
            Env {
                system_dark: false,
                scale: 1.0,
            },
        );
    rt.frame(0.0);
    rt.frame(0.016);
    rt
}

fn table(rt: &Runtime<State>) -> &Table {
    rt.state.table_demo.as_ref().unwrap()
}

fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.016);
}

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Mods::default()
    }
}

fn row_key(pos: usize) -> String {
    format!("{KEY}/r{pos}")
}

#[test]
fn keys_move_the_cursor_and_shift_extends_the_selection() {
    let mut rt = runtime(10_000);
    rt.click(&row_key(0));
    rt.frame(0.016);
    press(&mut rt, Key::Down, Mods::default());
    assert_eq!(table(&rt).selection().cursor(), Some(1));
    press(&mut rt, Key::End, shift());
    assert_eq!(table(&rt).selection().count(), 9_999);
    press(&mut rt, Key::Up, shift());
    assert_eq!(table(&rt).selection().count(), 9_998);
    assert!(rt.a11y_json().contains("9,998 selected"));
}

#[test]
fn ctrl_keys_pick_rows_apart_and_ctrl_a_takes_every_row() {
    let mut rt = runtime(1000);
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    rt.click(&row_key(0));
    rt.frame(0.016);
    for _ in 0..3 {
        press(&mut rt, Key::Down, ctrl);
    }
    press(&mut rt, Key::Text(" ".into()), ctrl);
    let t = table(&rt);
    assert_eq!(t.selected_ids().collect::<Vec<_>>(), vec![t.order.rows[0], t.order.rows[3]]);
    press(&mut rt, Key::Text("a".into()), ctrl);
    assert_eq!(table(&rt).selection().count(), 1000);
}

#[test]
fn a_jump_shows_every_row_in_full_within_three_frames() {
    let mut rt = runtime(10_000);
    rt.click(&row_key(0));
    rt.frame(0.016);
    press(&mut rt, Key::End, Mods::default());
    let named = |rt: &mut Runtime<State>| {
        let tree = rt.a11y_json();
        let t = table(rt);
        (10_000 - 8..10_000)
            .filter(|&pos| tree.contains(t.rows.cell(t.order.rows[pos], 0).as_ref()))
            .count()
    };
    rt.frame(0.032);
    rt.frame(0.048);
    assert_eq!(named(&mut rt), 8);
    assert!(rt.a11y_json().contains("Back to top"));
}

#[test]
fn a_click_fills_the_inspector_and_one_escape_clears_both() {
    let mut rt = runtime(1000);
    rt.click(&row_key(2));
    rt.frame(0.016);
    let t = table(&rt);
    assert_eq!(t.selection().cursor(), Some(2));
    assert_eq!(t.selection().count(), 1);
    let name = t.rows.cell(t.order.rows[2], 0).into_owned();
    assert_eq!(rt.state.selection.as_ref().map(|x| x.name.as_str()), Some(name.as_str()));
    // Esc is the window's key (`keys::capture`): one clears the Inspector, and the table follows.
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(rt.state.selection, None);
    assert_eq!(table(&rt).selection().count(), 0);
    assert_eq!(table(&rt).selection().shown_cursor(), None);
    // The table kept focus (keys still move it) and draws no ring of its own (#112).
    press(&mut rt, Key::Down, Mods::default());
    assert_eq!(table(&rt).selection().cursor(), Some(3));
}

#[test]
fn toggling_the_cursor_row_off_takes_it_out_of_the_inspector() {
    let mut rt = runtime(100);
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    rt.click(&row_key(1));
    rt.frame(0.016);
    press(&mut rt, Key::Down, ctrl);
    press(&mut rt, Key::Text(" ".into()), ctrl);
    assert!(rt.state.selection.is_some());
    press(&mut rt, Key::Text(" ".into()), ctrl);
    assert_eq!(table(&rt).selection().count(), 1);
    assert_eq!(rt.state.selection, None);
}

#[test]
fn a_finished_sort_shows_the_rows_in_order_with_its_arrow() {
    let mut rt = runtime(1000);
    rt.click(&format!("{KEY}/sort/2"));
    for i in 0..200 {
        rt.frame(0.016 * f64::from(i + 2));
        if table(&rt).sort().is_some() {
            break;
        }
    }
    let t = table(&rt);
    assert_eq!(t.sort(), Some(Sort { col: 2, descending: false }));
    let sizes: Vec<f32> = t.order.rows.iter().map(|&id| t.rows.bar(id)).collect();
    assert!(sizes.windows(2).all(|w| w[0] <= w[1]));
    rt.frame(1.0);
    rt.frame(1.1);
    assert!(rt.a11y_json().contains("Size ↑"));
}

#[test]
fn counts_have_thousands_separators() {
    assert_eq!(count(0), "0");
    assert_eq!(count(999), "999");
    assert_eq!(count(200_000), "200,000");
    assert_eq!(count(10_000_000), "10,000,000");
}

/// Frame times headless (`Runtime::frame`: handlers, view, layout, text; no GPU), paced as a
/// window draws them. `cargo test --release -p ve-ui table::tests::frame_times -- --ignored --nocapture`
#[test]
#[ignore]
fn frame_times() {
    use std::time::{Duration, Instant};
    const DT: f64 = 1.0 / 120.0;
    let mut rt = runtime(demo::ROWS);
    rt.click(&row_key(0));
    rt.frame(0.016);
    let mut clock = 1.0;
    let mut timed = |rt: &mut Runtime<State>, step: &mut dyn FnMut(&mut Runtime<State>)| {
        step(rt);
        let before = rt.stats;
        let start = Instant::now();
        clock += DT;
        rt.frame(clock);
        let ms = start.elapsed().as_secs_f64() * 1e3;
        if ms > 4.0 {
            let s = rt.stats;
            println!(
                "  {ms:.2} ms: {} rebuilds, {} remounts, {} relayouts, {} shaped, {} layout nodes",
                s.rebuilds - before.rebuilds,
                s.remounts - before.remounts,
                s.relayouts - before.relayouts,
                s.shaped,
                s.layout_nodes
            );
        }
        std::thread::sleep(Duration::from_secs_f64(DT).saturating_sub(start.elapsed()));
        ms
    };
    let report = |name: &str, ms: Vec<f64>| {
        let mut v = ms.clone();
        v.sort_by(f64::total_cmp);
        let over = v.iter().filter(|&&m| m > 8.0).count();
        let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
        println!(
            "{name}: {} frames, p50 {:.2}, p95 {:.2}, max {:.2} ms, {over} over 8 ms",
            v.len(),
            at(0.5),
            at(0.95),
            at(1.0)
        );
    };
    let wheel: Vec<f64> = (0..600).map(|_| timed(&mut rt, &mut |rt| rt.wheel(700.0, 500.0, 120.0))).collect();
    report("wheel down", wheel);
    let fling: Vec<f64> = (0..300).map(|_| timed(&mut rt, &mut |rt| rt.wheel(700.0, 500.0, 4000.0))).collect();
    report("wheel fling", fling);
    let page: Vec<f64> = (0..300)
        .map(|i| {
            timed(&mut rt, &mut |rt| {
                if i % 5 == 0 {
                    rt.key(KeyEvent::from(Key::PageDown))
                }
            })
        })
        .collect();
    report("Page Down at 24/s", page);
    let down: Vec<f64> = (0..300)
        .map(|_| timed(&mut rt, &mut |rt| rt.key(KeyEvent::from(Key::Down))))
        .collect();
    report("Down every frame", down);
    let jumps: Vec<f64> = (0..20)
        .flat_map(|i| {
            let k = if i % 2 == 0 { Key::End } else { Key::Home };
            let mut v = vec![timed(&mut rt, &mut |rt| rt.key(KeyEvent::from(k.clone())))];
            v.extend((0..10).map(|_| timed(&mut rt, &mut |_| {})));
            v
        })
        .collect();
    report("End/Home", jumps);
}

/// Rows named by one word each, the same thing across readings by that word.
struct Named(Vec<&'static str>);

impl Rows for Named {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn cell(&self, id: u32, _: usize) -> Cow<'_, str> {
        Cow::Borrowed(self.0[id as usize])
    }

    fn sorted(&self, _: usize, descending: bool) -> Vec<u32> {
        let mut ids: Vec<u32> = (0..self.0.len() as u32).collect();
        ids.sort_by_key(|&id| self.0[id as usize]);
        if descending {
            ids.reverse();
        }
        ids
    }

    fn inspect(&self, id: u32) -> Inspected {
        Inspected {
            kind: "Entry",
            id: self.0[id as usize].to_owned(),
            name: self.0[id as usize].to_owned(),
        }
    }

    fn same(&self, id: u32) -> u64 {
        self.0[id as usize].bytes().fold(0, |h, b| h * 31 + u64::from(b))
    }
}

#[test]
fn new_rows_keep_the_selected_row_and_its_place_and_draw_their_own_text() {
    let mut t = Table::new("named", demo::COLUMNS, Arc::new(Named(vec!["a", "b", "c"])));
    t.click(1, Mods::default());
    let generation = t.generation;
    // "a" went, "x" came, the ids moved.
    t.set_rows(Arc::new(Named(vec!["x", "c", "b"])));
    assert_eq!(t.len(), 3);
    assert_eq!(t.selected_ids().collect::<Vec<_>>(), [2]);
    // "b" and "c" keep their order, "x" goes last until the sort runs again.
    assert_eq!(t.order.rows, [2, 1, 0]);
    assert_eq!(t.selection().cursor(), Some(0));
    assert_ne!(t.generation, generation);
}

#[test]
fn new_rows_are_sorted_again_by_the_table_sort() {
    let mut t = Table::new("named", demo::COLUMNS, Arc::new(Named(vec!["b", "a"])));
    t.apply_sort(Sort { col: 0, descending: false }, Order::new(vec![1, 0]));
    t.set_rows(Arc::new(Named(vec!["c", "b", "a"])));
    assert_eq!(t.sorting, Some(Sort { col: 0, descending: false }));
    for _ in 0..500 {
        let done = t.sorted.lock().unwrap().take();
        if let Some((by, order)) = done {
            t.apply_sort(by, order);
            break;
        }
        thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(t.order.rows, [2, 1, 0]);
}

#[test]
fn deep_tree_rows_are_indented_less_so_their_names_keep_room() {
    assert_eq!(super::indent(0), 0.0);
    assert_eq!(super::indent(3), 3.0 * super::INDENT);
    // Every level still steps right, by less past the third, and never past a bound.
    for d in 1..40u16 {
        assert!(super::indent(d) >= super::indent(d - 1));
    }
    assert!(super::indent(8) < super::indent(3) + 5.0 * super::INDENT);
    assert_eq!(super::indent(100), super::indent(15));
}
