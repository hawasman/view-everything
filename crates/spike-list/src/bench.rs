//! `spike-list --bench`: the list's frame times, sort times and selection times, headless.
//!
//! Each frame is timed around `Runtime::frame`, which runs the handlers, the view when state
//! changed, layout, the virtual window and builds the frame's GPU instances (text shaped and
//! laid out). It leaves out the GPU itself; `live.sh` times the real window.

use std::time::Instant;

use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::table::{Column, Sort};
use crate::{SORTED, State, count, on_key, poll_rows, start_sort, view};

const SIZE: (f32, f32) = (1440.0, 900.0);
const DT: f64 = 1.0 / 120.0;

struct Timed {
    name: String,
    ms: Vec<f64>,
}

impl Timed {
    fn row(&self) -> String {
        let mut v = self.ms.clone();
        v.sort_by(f64::total_cmp);
        let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
        let over = v.iter().filter(|&&m| m > 8.0).count();
        format!(
            "| {} | {} | {:.2} | {:.2} | {:.2} | {:.2} | {} |",
            self.name,
            v.len(),
            at(0.5),
            at(0.95),
            at(0.99),
            v[v.len() - 1],
            over
        )
    }
}

thread_local! {
    /// What each frame over 4 ms did, for the report.
    static SLOW: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn frame(rt: &mut Runtime<State>) -> f64 {
    let before = rt.stats;
    let start = Instant::now();
    rt.frame(DT);
    let ms = start.elapsed().as_secs_f64() * 1e3;
    if ms > 4.0 {
        let s = rt.stats;
        let note = format!(
            "{ms:.2} ms: {} rebuilds, {} remounts, {} relayouts, {} shaped, {} layout nodes, kind {:?}",
            s.rebuilds - before.rebuilds,
            s.remounts - before.remounts,
            s.relayouts - before.relayouts,
            s.shaped,
            s.layout_nodes,
            s.layout_commit_kind,
        );
        SLOW.with(|v| v.borrow_mut().push(note));
    }
    // Frames 1/120 s apart, as a window draws them: a CPU idle between frames clocks down, so
    // back-to-back frames would time a faster CPU than the window gets.
    std::thread::sleep(std::time::Duration::from_secs_f64(DT).saturating_sub(start.elapsed()));
    ms
}

fn key(rt: &mut Runtime<State>, key: Key, mods: Mods) -> f64 {
    rt.key(KeyEvent { key, mods });
    frame(rt)
}

fn frames(rt: &mut Runtime<State>, name: &str, n: usize, mut step: impl FnMut(&mut Runtime<State>) -> f64) -> Timed {
    let t = Timed {
        name: name.into(),
        ms: (0..n).map(|_| step(rt)).collect(),
    };
    let slow = SLOW.with(|v| std::mem::take(&mut *v.borrow_mut()));
    if !slow.is_empty() {
        eprintln!("{name}: {} frames over 4 ms", slow.len());
        for s in slow.iter().take(8) {
            eprintln!("  {s}");
        }
    }
    t
}

fn offset(rt: &Runtime<State>) -> f64 {
    rt.scroll_offset_f64("scroll").map_or(0.0, |o| o.1)
}

pub fn run(rows: usize) {
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    let none = Mods::default();

    let start = Instant::now();
    let state = State::new(rows);
    let generate = start.elapsed().as_secs_f64() * 1e3;
    let mut rt = Runtime::new(
        state,
        view,
        SIZE,
        Env {
            system_dark: false,
            scale: 1.0,
        },
    );
    rt.on_key = Some(on_key);
    // The rows' per-frame budget; the sort below is handed over by hand, to time its frame.
    rt.poll = Some(poll_rows);
    let first = frame(&mut rt);
    for _ in 0..30 {
        frame(&mut rt);
    }
    println!("## spike-list bench: {} rows, {}x{} logical px", count(rows), SIZE.0, SIZE.1);
    println!();
    println!("Rows generated in {generate:.0} ms; first frame (keys every row once) {first:.0} ms.");
    println!();

    let mut table = Vec::new();
    let (x, y) = (SIZE.0 / 2.0, SIZE.1 / 2.0);

    // Rune's wheel delta is positive upwards, as the platform reports it.
    table.push(frames(&mut rt, "wheel down, 120 px a frame", 1200, |rt| {
        rt.wheel(x, y, -120.0);
        frame(rt)
    }));
    let after_wheel = offset(&rt);
    table.push(frames(&mut rt, "wheel fling down, 4000 px a frame", 600, |rt| {
        rt.wheel(x, y, -4000.0);
        frame(rt)
    }));
    let after_fling = offset(&rt);
    table.push(frames(&mut rt, "wheel fling up, 4000 px a frame", 600, |rt| {
        rt.wheel(x, y, 4000.0);
        frame(rt)
    }));
    // Key repeat on KDE is 25 a second; at 120 frames a second, a press every 5th frame is 24.
    let mut n = 0;
    table.push(frames(&mut rt, "Page Down held (repeat 24/s)", 1200, |rt| {
        n += 1;
        if n % 5 == 0 { key(rt, Key::PageDown, none) } else { frame(rt) }
    }));
    table.push(frames(&mut rt, "Page Down every frame (120/s, stress)", 600, |rt| {
        key(rt, Key::PageDown, none)
    }));
    table.push(frames(&mut rt, "Down arrow every frame", 600, |rt| key(rt, Key::Down, none)));
    let mut jumps = Timed {
        name: "End / Home jumps (+ 10 settle frames each)".into(),
        ms: Vec::new(),
    };
    for i in 0..20 {
        jumps.ms.push(key(&mut rt, if i % 2 == 0 { Key::End } else { Key::Home }, none));
        for _ in 0..10 {
            jumps.ms.push(frame(&mut rt));
        }
    }
    table.push(jumps);

    // Scroll at 120 frames a second while a sort runs on its own thread; the frame that shows the
    // sorted rows is in here too.
    let mut sorting = Timed {
        name: "wheel down while sorting by Name (incl. the frame showing it)".into(),
        ms: Vec::new(),
    };
    let mut shown = 0.0;
    start_sort(&mut rt.state, Column::Name);
    while rt.state.sorting.is_some() {
        let start = Instant::now();
        rt.wheel(x, y, -120.0);
        // What `AppSpec::poll` does once the sort thread wakes the window.
        let done = SORTED.lock().unwrap().take();
        let applying = done.is_some();
        if let Some((by, order, ms)) = done {
            rt.state.apply_sort(by, order, ms);
            rt.invalidate();
        }
        rt.frame(DT);
        let ms = start.elapsed().as_secs_f64() * 1e3;
        if applying {
            shown = ms;
        }
        sorting.ms.push(ms);
        std::thread::sleep(std::time::Duration::from_secs_f64(DT).saturating_sub(start.elapsed()));
    }
    for _ in 0..30 {
        rt.wheel(x, y, -120.0);
        sorting.ms.push(frame(&mut rt));
    }
    table.push(sorting);
    SLOW.with(|v| v.borrow_mut().clear());

    println!("### Frame times (ms)");
    println!();
    println!("| scenario | frames | p50 | p95 | p99 | max | over 8 ms |");
    println!("|---|---:|---:|---:|---:|---:|---:|");
    for t in &table {
        println!("{}", t.row());
    }
    println!();
    println!(
        "Scroll offsets reached: {after_wheel:.0} px after the wheel run, {after_fling:.0} px after the fling (list height {:.0} px).",
        rows as f64 * f64::from(crate::ROW_H)
    );
    println!();
    println!(
        "The sort itself took {:.0} ms in the app (a quarter of the cores, nice 19); the frame that showed it took {shown:.2} ms.",
        rt.state.sort_ms.unwrap_or(0.0)
    );
    println!();

    // Selection: each change plus the frame that shows it.
    println!("### Selection at {} rows (ms, change + its frame)", count(rows));
    println!();
    println!("| action | ms | selected after |");
    println!("|---|---:|---:|");
    let sel = |rt: &mut Runtime<State>, name: &str, k: Key, mods: Mods| {
        let ms = key(rt, k, mods);
        println!("| {name} | {ms:.2} | {} |", count(rt.state.sel.count()));
    };
    sel(&mut rt, "Home (select the first row)", Key::Home, none);
    sel(&mut rt, "Shift+End (range of every row)", Key::End, shift);
    sel(&mut rt, "Shift+Up (shrink the range by one)", Key::Up, shift);
    sel(&mut rt, "Shift+Home (range flips to one row)", Key::Home, shift);
    sel(&mut rt, "Ctrl+A (select all)", Key::Text("a".into()), ctrl);
    sel(&mut rt, "Esc (clear)", Key::Escape, none);
    rt.click("r5");
    let ms = frame(&mut rt);
    println!("| click a row | {ms:.2} | {} |", count(rt.state.sel.count()));
    sel(&mut rt, "Page Down ×1 with Shift", Key::PageDown, shift);
    sel(&mut rt, "Ctrl+Space (toggle the cursor row)", Key::Text(" ".into()), ctrl);
    println!();

    println!("### Sort at {} rows on every core, off the UI thread (ms)", count(rows));
    println!();
    println!("| sort | ms |");
    println!("|---|---:|");
    for column in [Column::Name, Column::Size] {
        for descending in [false, true] {
            let start = Instant::now();
            let o = rt.state.table.sorted(Sort { column, descending });
            let ms = start.elapsed().as_secs_f64() * 1e3;
            drop(o);
            println!("| {column:?} {} | {ms:.0} |", if descending { "descending" } else { "ascending" });
        }
    }
}
