//! Frame timing, printed when `FLICK_DEBUG_FRAMES` is set: for every second of
//! dragging, the frames shown, the time to paint one and the gaps between them.
use gtk::gdk;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

#[derive(Default)]
struct Stats {
    began: Cell<Option<Instant>>,
    last: Cell<Option<Instant>>,
    since: Cell<Option<Instant>>,
    paints: RefCell<Vec<f64>>,
    gaps: RefCell<Vec<f64>>,
}

pub fn enabled() -> bool {
    std::env::var_os("FLICK_DEBUG_FRAMES").is_some()
}

/// Counts the frames of `clock` while `active` holds.
pub fn watch(clock: &gdk::FrameClock, name: String, active: impl Fn() -> bool + 'static) {
    let s = Rc::new(Stats::default());
    let t = s.clone();
    clock.connect_before_paint(move |_| t.began.set(Some(Instant::now())));
    clock.connect_after_paint(move |_| {
        let now = Instant::now();
        if !active() {
            s.last.set(None);
            s.since.set(None);
            s.paints.borrow_mut().clear();
            s.gaps.borrow_mut().clear();
            return;
        }
        let ms = |a: Instant| (now - a).as_secs_f64() * 1000.0;
        if let Some(b) = s.began.get() {
            s.paints.borrow_mut().push(ms(b));
        }
        if let Some(l) = s.last.replace(Some(now)) {
            s.gaps.borrow_mut().push(ms(l));
        }
        let since = *s.since.get().get_or_insert(now);
        s.since.set(Some(since));
        if (now - since).as_secs_f64() >= 1.0 {
            let (paints, gaps) = (s.paints.take(), s.gaps.take());
            eprintln!(
                "flick frames {name}: {} fps, paint mean {:.2} p95 {:.2} max {:.2} ms, gap p95 {:.1} max {:.1} ms",
                gaps.len(),
                mean(&paints),
                pct(&paints, 0.95),
                pct(&paints, 1.0),
                pct(&gaps, 0.95),
                pct(&gaps, 1.0),
            );
            s.since.set(Some(now));
        }
    });
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f64>() / v.len() as f64
    }
}

fn pct(v: &[f64], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    let i = ((v.len() as f64 * p).ceil() as usize).clamp(1, v.len().max(1)) - 1;
    v.get(i).copied().unwrap_or(0.0)
}
