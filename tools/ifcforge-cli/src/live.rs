// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Live progress on standard error. A thread redraws the current step ten
//! times a second, so the line keeps moving even while a step gives no
//! news: a bar with percentage, amounts, speed and time left when the total
//! is known, an animated bar otherwise; always the elapsed time and what
//! is being done. Each finished step stays on screen with its time and
//! speed. When standard error is not a terminal (a log, CI), each step is
//! written when it starts and ends, and its progress every 5 seconds.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug)]
struct Step {
    label: String,
    unit: &'static str,
    done: u64,
    total: u64,
    detail: String,
    since: Instant,
    /// Shown inside the step below it (and not ended by it).
    nested: bool,
    /// Last line written when not on a terminal.
    logged: Instant,
    /// Time spent in the steps nested in this one (left out of its speed).
    paused: Duration,
}

#[derive(Debug, Default)]
struct State {
    /// The steps in progress, innermost last.
    steps: Vec<Step>,
    /// Lines to write above the live line.
    pending: Vec<String>,
    /// Whether the live line is on screen.
    drawn: bool,
}

#[derive(Debug)]
pub(crate) struct Live {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    tty: bool,
    enabled: bool,
}

fn ascii() -> bool {
    cfg!(windows) || std::env::var_os("IFCFORGE_ASCII").is_some()
}

pub(crate) fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GiB", b / (1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.1} MiB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.1} KiB", b / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// `1234567` as `1,234,567`.
fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn amount(unit: &str, n: u64) -> String {
    if unit == "bytes" {
        human(n)
    } else {
        grouped(n)
    }
}

fn seconds(d: f64) -> String {
    if d >= 3600.0 {
        format!("{}h{:02}m", (d / 3600.0) as u64, (d % 3600.0 / 60.0) as u64)
    } else if d >= 60.0 {
        format!("{}m{:02}s", (d / 60.0) as u64, (d % 60.0) as u64)
    } else {
        format!("{d:.1} s")
    }
}

/// Amounts, speed and time left of a step, without the bar.
fn figures(s: &Step, now: Instant) -> String {
    let elapsed = now.duration_since(s.since).as_secs_f64();
    let working = (now.duration_since(s.since).saturating_sub(s.paused)).as_secs_f64();
    let mut out = String::new();
    let unit = if s.unit == "bytes" { "" } else { s.unit };
    if s.total > 0 {
        let done = s.done.min(s.total);
        out.push_str(&format!(
            "{:5.1}%  {} / {} {unit}",
            done as f64 * 100.0 / s.total as f64,
            amount(s.unit, done),
            amount(s.unit, s.total)
        ));
    } else if s.done > 0 {
        out.push_str(&format!("{} {unit}", amount(s.unit, s.done)));
    }
    let out = out.trim_end().to_string();
    let mut out = if out.is_empty() { out } else { out + "  " };
    out.push_str(&seconds(elapsed));
    if working > 0.5 && s.done > 0 {
        let rate = s.done as f64 / working;
        if s.unit == "bytes" {
            out.push_str(&format!("  {}/s", human(rate as u64)));
        } else if !s.unit.is_empty() && s.unit != "steps" && s.unit != "rules" {
            out.push_str(&format!("  {}/s", grouped(rate as u64)));
        }
        if s.total > s.done && working > 1.0 {
            out.push_str(&format!(
                "  ~{} left",
                seconds((s.total - s.done) as f64 / rate)
            ));
        }
    }
    out
}

fn bar(s: &Step, tick: u64, width: usize) -> String {
    let (full, empty) = if ascii() { ('#', '-') } else { ('█', '░') };
    let mut cells = vec![empty; width];
    if s.total > 0 {
        let n = ((s.done.min(s.total) as f64 / s.total as f64) * width as f64).round() as usize;
        for c in cells.iter_mut().take(n) {
            *c = full;
        }
    } else {
        // Unknown total: a block going back and forth.
        let span = width.saturating_sub(4).max(1);
        let t = (tick as usize) % (2 * span);
        let at = if t < span { t } else { 2 * span - t };
        for c in cells.iter_mut().skip(at).take(4) {
            *c = full;
        }
    }
    cells.into_iter().collect()
}

fn width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .filter(|&c: &usize| c >= 40)
        .unwrap_or(110)
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

fn render(state: &State, tick: u64) -> Option<String> {
    let s = state.steps.last()?;
    let now = Instant::now();
    let frames: &[&str] = if ascii() {
        &["|", "/", "-", "\\"]
    } else {
        &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
    };
    let spin = frames[tick as usize % frames.len()];
    let outer: Vec<&str> = state.steps[..state.steps.len() - 1]
        .iter()
        .map(|o| o.label.as_str())
        .collect();
    let label = if outer.is_empty() {
        s.label.clone()
    } else {
        format!("{} > {}", outer.join(" > "), s.label)
    };
    let mut line = format!(
        "{spin} {label:<24} {}  {}",
        bar(s, tick, 20),
        figures(s, now)
    );
    if !s.detail.is_empty() {
        line.push_str("  ");
        line.push_str(&s.detail);
    }
    Some(clip(&line, width() - 1))
}

fn finished_line(s: &Step) -> String {
    let now = Instant::now();
    let elapsed = now.duration_since(s.since).as_secs_f64();
    let mark = if ascii() { "ok" } else { "✓" };
    let indent = if s.nested { "    " } else { "  " };
    let unit = if s.unit == "bytes" || s.unit == "steps" {
        ""
    } else {
        s.unit
    };
    let amount_done = if s.done > 0 && !s.unit.is_empty() && s.unit != "steps" {
        format!("{} {unit}", amount(s.unit, s.done.max(s.total)))
            .trim_end()
            .to_string()
            + " "
    } else {
        String::new()
    };
    let mut line = format!(
        "{indent}{mark} {:<24} {amount_done}in {}",
        s.label,
        seconds(elapsed)
    );
    if elapsed > 0.05 && s.done > 0 && s.unit == "bytes" {
        line.push_str(&format!(" ({}/s)", human((s.done as f64 / elapsed) as u64)));
    }
    line
}

impl Live {
    /// Live progress on standard error (`enabled` false: silent).
    pub(crate) fn start(tty: bool, enabled: bool) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = enabled.then(|| {
            let state = Arc::clone(&state);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut tick = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    if let Ok(mut st) = state.lock() {
                        Self::draw(&mut st, tty, tick);
                    }
                    tick += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
        });
        Self {
            state,
            stop,
            thread: Mutex::new(thread),
            tty,
            enabled,
        }
    }

    fn draw(st: &mut State, tty: bool, tick: u64) {
        let mut err = std::io::stderr().lock();
        if tty {
            if st.drawn || !st.pending.is_empty() {
                let _ = write!(err, "\r\x1b[2K");
                st.drawn = false;
            }
            for l in st.pending.drain(..) {
                let _ = writeln!(err, "{l}");
            }
            if let Some(line) = render(st, tick) {
                let _ = write!(err, "{line}");
                st.drawn = true;
            }
        } else {
            for l in st.pending.drain(..) {
                let _ = writeln!(err, "{l}");
            }
            let now = Instant::now();
            if let Some(s) = st.steps.last_mut() {
                if now.duration_since(s.logged) >= Duration::from_secs(5) {
                    s.logged = now;
                    let mut line = format!("    {}  {}", s.label, figures(s, now));
                    if !s.detail.is_empty() {
                        line.push_str("  ");
                        line.push_str(&s.detail);
                    }
                    let _ = writeln!(err, "{line}");
                }
            }
        }
        let _ = err.flush();
    }

    /// The current step: `label` with `done` of `total` (`total` 0: not
    /// known) `unit` (`bytes`, `instances`, ...), and what is being done.
    /// A new label ends the steps in progress, except the steps it is
    /// `nested` in.
    pub(crate) fn set(
        &self,
        label: &str,
        unit: &'static str,
        done: u64,
        total: u64,
        detail: &str,
        nested: bool,
    ) {
        if !self.enabled {
            return;
        }
        let Ok(mut st) = self.state.lock() else {
            return;
        };
        if let Some(i) = st.steps.iter().position(|s| s.label == label) {
            // Back to a step in progress: the ones inside it end.
            while st.steps.len() > i + 1 {
                let s = st.steps.pop().expect("a step");
                let l = finished_line(&s);
                st.pending.push(l);
                if s.nested {
                    if let Some(outer) = st.steps.last_mut() {
                        outer.paused += s.since.elapsed();
                    }
                }
            }
        } else {
            if !nested {
                while let Some(s) = st.steps.pop() {
                    let l = finished_line(&s);
                    st.pending.push(l);
                }
            }
            let now = Instant::now();
            if !self.tty {
                let what = if total > 0 && unit == "bytes" {
                    format!(" ({})", human(total))
                } else if total > 0 && !unit.is_empty() && unit != "steps" {
                    format!(" ({} {unit})", grouped(total))
                } else {
                    String::new()
                };
                let indent = if nested { "    " } else { "  " };
                let line = format!("{indent}> {label}{what}");
                st.pending.push(line);
            }
            st.steps.push(Step {
                label: label.to_string(),
                unit,
                done,
                total,
                detail: String::new(),
                since: now,
                nested,
                logged: now,
                paused: Duration::ZERO,
            });
        }
        if let Some(s) = st.steps.last_mut() {
            s.done = done;
            s.total = total;
            s.unit = unit;
            if !detail.is_empty() || s.detail.is_empty() {
                s.detail = detail.to_string();
            }
        }
    }

    /// Writes a line above the live one.
    pub(crate) fn say(&self, line: &str) {
        if !self.enabled {
            return;
        }
        if let Ok(mut st) = self.state.lock() {
            st.pending.push(line.to_string());
        }
    }

    /// Ends every step and the live line; later output goes below.
    pub(crate) fn finish(&self) {
        if let Ok(mut st) = self.state.lock() {
            while let Some(s) = st.steps.pop() {
                let l = finished_line(&s);
                st.pending.push(l);
            }
        }
        self.stop.store(true, Ordering::Relaxed);
        let thread = self.thread.lock().ok().and_then(|mut t| t.take());
        if let Some(t) = thread {
            let _ = t.join();
        }
        if self.enabled {
            if let Ok(mut st) = self.state.lock() {
                Self::draw(&mut st, self.tty, 0);
                if st.drawn {
                    eprint!("\r\x1b[2K");
                    st.drawn = false;
                }
            }
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let running = self.thread.lock().map(|t| t.is_some()).unwrap_or(false);
        if running {
            self.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_lines() {
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(12), "12");
        let s = Step {
            label: "reading".into(),
            unit: "bytes",
            done: 50,
            total: 100,
            detail: String::new(),
            since: Instant::now(),
            nested: false,
            logged: Instant::now(),
            paused: Duration::ZERO,
        };
        assert!(figures(&s, Instant::now()).starts_with(" 50.0%  50 B / 100 B"));
        assert_eq!(bar(&s, 0, 10).chars().count(), 10);
        let unknown = Step { total: 0, ..s };
        // The animated bar moves.
        assert_ne!(bar(&unknown, 0, 20), bar(&unknown, 5, 20));
        assert!(finished_line(&unknown).contains("reading"));
    }
}
