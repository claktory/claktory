//! An errand's agent drives the browser at a person's pace (#530,
//! agent-browser-r11.md R11.4): a mouse that travels, hovers and holds, keys
//! typed one at a time at a typist's rate, a wheel turned in bouts, and time
//! to read what's new before the next change. The numbers are R11.4's
//! engineering defaults, not a measured person: synthetic, the same for
//! every errand's model, never learnt from anyone's input. A person's rates
//! are drawn once per errand, each act varies around them.

use std::time::Duration;

/// A small, fast random source (SplitMix64): seeded from the system for an
/// errand, or fixed for a test.
#[derive(Clone, Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn seeded(seed: u64) -> Rng {
        Rng(seed)
    }

    pub(crate) fn fresh() -> Rng {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).expect("the system's random source");
        Rng(u64::from_le_bytes(bytes))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in (0, 1).
    pub(crate) fn unit(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    pub(crate) fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.unit()
    }

    /// A whole number from `low` to `high`, both included.
    pub(crate) fn whole(&mut self, low: u32, high: u32) -> u32 {
        low + (self.next() % u64::from(high - low + 1)) as u32
    }

    /// Standard normal (Box-Muller).
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.unit(), self.unit());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }

    /// TN(mean, sd; low, high): drawn again when out of bounds, clamped
    /// after a few tries.
    pub(crate) fn truncated(&mut self, mean: f64, sd: f64, low: f64, high: f64) -> f64 {
        for _ in 0..16 {
            let x = mean + sd * self.normal();
            if (low..=high).contains(&x) {
                return x;
            }
        }
        mean.clamp(low, high)
    }

    /// LNmed(median, s): a log-normal with this median and log-space sd.
    pub(crate) fn log_normal(&mut self, median: f64, s: f64) -> f64 {
        median * (s * self.normal()).exp()
    }
}

fn ms(value: f64) -> Duration {
    Duration::from_micros((value.max(0.0) * 1000.0) as u64)
}

/// The person an errand's agent drives as: rates drawn once per errand.
#[derive(Clone, Debug)]
pub(crate) struct Person {
    /// Typing, words a minute (five characters a word).
    pub typing_wpm: f64,
    /// Reading, English-equivalent words a minute.
    pub reading_wpm: f64,
}

impl Person {
    pub(crate) fn drawn(rng: &mut Rng) -> Person {
        Person { typing_wpm: rng.truncated(50.0, 10.0, 30.0, 75.0), reading_wpm: rng.truncated(238.0, 35.0, 175.0, 300.0) }
    }
}

/// A point in the page's viewport, CSS pixels.
pub(crate) type Point = (f64, f64);

/// How long the mouse takes to reach a target `width` wide `distance`
/// away (Fitts's shape): across a screen to a button in about 400 ms, as
/// a person's hand goes.
pub(crate) fn travel(rng: &mut Rng, distance: f64, width: f64) -> Duration {
    let width = width.max(8.0);
    let t = (90.0 + 65.0 * (1.0 + distance / width).log2()) * rng.log_normal(1.0, 0.2);
    ms(t.clamp(120.0, 900.0))
}

/// How the mouse's place reaches a page, as the system the browser runs
/// on reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pointer {
    /// Linux: in whole pixels, as X reports a mouse at a device pixel
    /// ratio of 1.
    Pixels,
    /// macOS: in points with a fraction, as the system's accelerated
    /// pointer is, so most moves land between pixels and the smallest
    /// move less than one (a page's movementX then reads 0).
    Points,
}

impl Pointer {
    pub(crate) const HERE: Pointer = if cfg!(target_os = "macos") { Pointer::Points } else { Pointer::Pixels };
}

/// Where a mouse at `point` reports itself, inside the `viewport`.
pub(crate) fn place(pointer: Pointer, point: Point, viewport: Point) -> Point {
    match pointer {
        Pointer::Pixels => {
            (point.0.round().clamp(0.0, (viewport.0 - 1.0).floor().max(0.0)), point.1.round().clamp(0.0, (viewport.1 - 1.0).floor().max(0.0)))
        }
        Pointer::Points => {
            let fit = |v: f64, most: f64| (v.clamp(0.0, (most - LEAST_MOVE).max(0.0)) * SUBPIXELS).floor() / SUBPIXELS;
            (fit(point.0, viewport.0), fit(point.1, viewport.1))
        }
    }
}

/// A point between pixels is a whole number of these parts of one: a page
/// works out the mouse's place on the screen and in its window apart, in
/// single precision, and a fraction single precision holds exactly keeps
/// the two the window's distance apart, as a person's are, never a hair
/// off now and then.
const SUBPIXELS: f64 = 256.0;

/// A move of the mouse shorter than this, in CSS pixels, isn't reported.
const LEAST_MOVE: f64 = 0.02;

/// Whether a mouse at `from` reports a move to `to`.
fn moved(pointer: Pointer, from: Point, to: Point) -> bool {
    match pointer {
        Pointer::Pixels => from != to,
        Pointer::Points => (to.0 - from.0).hypot(to.1 - from.1) >= LEAST_MOVE,
    }
}

/// A point given in the screenshot's pixels (`point`), where the hand
/// lands on it: that pixel, or a place inside it (a pixel at x spans x up
/// to x + 1).
pub(crate) fn on_pixel(rng: &mut Rng, pointer: Pointer, point: Point, viewport: Point) -> Point {
    let point = place(Pointer::Pixels, (point.0.floor(), point.1.floor()), viewport);
    match pointer {
        Pointer::Pixels => point,
        Pointer::Points => place(pointer, (point.0 + rng.between(0.05, 0.95), point.1 + rng.between(0.05, 0.95)), viewport),
    }
}

/// The share of a sub-movement's way covered when it falls short, as a
/// primary sub-movement does (Meyer et al.'s stochastic optimized
/// sub-movements).
const PRIMARY_COVERS: (f64, f64) = (0.92, 0.98);
/// How far past the target an overshoot carries, as a share of the way.
const OVERSHOOT_COVERS: (f64, f64) = (1.03, 1.08);
/// Overshoots happen only on ways longer than this, in CSS pixels.
const OVERSHOOT_PAST: f64 = 500.0;
/// How often an overshoot happens on such a way.
const OVERSHOOT_CHANCE: (f64, f64) = (0.15, 0.25);
/// The scatter where a primary sub-movement ends: its standard deviation
/// as a share of the way, at most half the target's width.
const SCATTER: f64 = 0.05;
/// An end farther than this share of the target's width from the point
/// aimed at missed it, and a correction follows.
const ON_TARGET: f64 = 0.3;
/// A sub-movement's log-normal speed: the log-time spread σ, whose range
/// puts the speed's peak 30–40% into it (Plamondon's kinematic theory).
const SIGMA: (f64, f64) = (0.12, 0.24);
/// The sub-movement spans σ times this either side of its log-time middle.
const SPAN: f64 = 2.5;
/// The share of the time a primary sub-movement takes when corrections
/// follow it.
const PRIMARY_TAKES: (f64, f64) = (0.62, 0.78);
/// The hand's tremor while it moves 100 px or more, CSS pixels; less on
/// a shorter way, though never under half of it.
const TREMOR: (f64, f64) = (0.3, 0.6);
/// How far a primary sub-movement bows to one side: its standard
/// deviation as a share of the way. A hand's way to a target is seldom a
/// straight line: a person's paths mostly cover 0.75 to 0.96 of their
/// length in a straight line, and only a few short ones more.
const BEND: f64 = 0.22;

/// One sub-movement of the mouse: from `from` to `end`, `took` ms from
/// `begins` into the way, its speed a log-normal bump (a fast rise and a
/// long tail), bent `bend` px to one side at most.
#[derive(Clone, Debug, PartialEq)]
struct Stroke {
    from: Point,
    end: Point,
    begins: f64,
    took: f64,
    sigma: f64,
    bend: f64,
}

impl Stroke {
    /// How far along it is, 0 to 1, `t` ms into it.
    fn along(&self, t: f64) -> f64 {
        let r = (t / self.took).clamp(0.0, 1.0);
        let (low, high) = ((-SPAN * self.sigma).exp(), (SPAN * self.sigma).exp());
        let z = (low + r * (high - low)).ln() / self.sigma;
        ((normal_below(z) - normal_below(-SPAN)) / (normal_below(SPAN) - normal_below(-SPAN))).clamp(0.0, 1.0)
    }

    /// Where it is `t` ms into it, and how far along.
    fn at(&self, t: f64) -> (Point, f64) {
        let p = self.along(t);
        let (dx, dy) = (self.end.0 - self.from.0, self.end.1 - self.from.1);
        let length = dx.hypot(dy).max(1e-9);
        let side = self.bend * 6.75 * p * (1.0 - p) * (1.0 - p);
        ((self.from.0 + dx * p - dy / length * side, self.from.1 + dy * p + dx / length * side), p)
    }
}

/// The standard normal's cumulative distribution (Abramowitz and Stegun
/// 7.1.26, within 1.5e-7).
fn normal_below(z: f64) -> f64 {
    let x = z.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let poly = t * (0.254_829_592 + t * (-0.284_496_736 + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let erf = 1.0 - poly * (-x * x).exp();
    0.5 * (1.0 + if z < 0.0 { -erf } else { erf })
}

/// The sub-movements that take the mouse from `from` to `to`, a target
/// `width` wide, in `took` ms: a primary one that falls short (or, on a
/// long way, now and then overshoots) with some scatter; when that misses
/// the target, one or two short corrections, the last ending at `to`.
fn strokes(rng: &mut Rng, from: Point, to: Point, width: f64, took: f64) -> Vec<Stroke> {
    let width = width.max(8.0);
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let distance = dx.hypot(dy);
    let bound = (0.4 * distance).min(160.0);
    let bend = rng.truncated(0.0, BEND * distance, -bound, bound);
    let sigma = |rng: &mut Rng| rng.between(SIGMA.0, SIGMA.1);
    let overshoots = distance > OVERSHOOT_PAST && rng.unit() < rng.between(OVERSHOOT_CHANCE.0, OVERSHOOT_CHANCE.1);
    let covers = if overshoots { rng.between(OVERSHOOT_COVERS.0, OVERSHOOT_COVERS.1) } else { rng.between(PRIMARY_COVERS.0, PRIMARY_COVERS.1) };
    let scatter = (SCATTER * distance).min(width / 2.0);
    let end = (from.0 + dx * covers + scatter * rng.normal(), from.1 + dy * covers + scatter * rng.normal());
    let missed = (end.0 - to.0).hypot(end.1 - to.1);
    if missed <= ON_TARGET * width {
        return vec![Stroke { from, end: to, begins: 0.0, took, sigma: sigma(rng), bend }];
    }
    let primary = took * rng.between(PRIMARY_TAKES.0, PRIMARY_TAKES.1);
    let mut strokes = vec![Stroke { from, end, begins: 0.0, took: primary, sigma: sigma(rng), bend }];
    let mut ends = Vec::new();
    if missed > width && rng.unit() < 0.5 {
        let off = 0.15 * missed;
        ends.push((to.0 + off * rng.normal(), to.1 + off * rng.normal()));
    }
    ends.push(to);
    let left = took - primary;
    let each = left / ends.len() as f64;
    for end in ends {
        let last = strokes.last().expect("the primary");
        let rest = (each * rng.between(0.2, 0.35)).min(110.0);
        let begins = last.begins + last.took + rest;
        let takes = (each - rest).min(took - begins).max(1.0);
        strokes.push(Stroke { from: last.end, end, begins, took: takes, sigma: sigma(rng), bend: 0.0 });
    }
    strokes
}

/// The mouse's way from `from` to `to`, a target `width` wide, taking
/// `took`: the places it reports (as the `pointer` does), each with the
/// wait before it, about every 8 ms as a USB mouse polled at 125 Hz, none
/// repeated, inside the `viewport` (width, height); the last is `to`. Its
/// sub-movements (see `strokes`) each speed up fast and slow down long,
/// bent a little, with a hand's tremor. None when the mouse is there
/// already.
pub(crate) fn path(rng: &mut Rng, pointer: Pointer, from: Point, to: Point, width: f64, viewport: Point, took: Duration) -> Vec<(Point, Duration)> {
    let (from, to) = (place(pointer, from, viewport), place(pointer, to, viewport));
    if (to.0 - from.0).hypot(to.1 - from.1) < 1.0 {
        return Vec::new();
    }
    let total = took.as_secs_f64() * 1000.0;
    let strokes = strokes(rng, from, to, width, total);
    let tremor = rng.between(TREMOR.0, TREMOR.1) * ((to.0 - from.0).hypot(to.1 - from.1) / 100.0).clamp(0.5, 1.0);
    let mut shake = (0.0, 0.0);
    let mut points: Vec<(Point, Duration)> = Vec::new();
    let (mut elapsed, mut waited, mut at) = (0.0, 0.0, from);
    while elapsed < total {
        let gap = rng.truncated(8.0, 1.0, 6.0, 10.0).min(total - elapsed).max(1.0);
        elapsed += gap;
        waited += gap;
        shake = (0.85 * shake.0 + 0.53 * tremor * rng.normal(), 0.85 * shake.1 + 0.53 * tremor * rng.normal());
        let point = if elapsed >= total {
            to
        } else {
            let stroke = strokes.iter().rev().find(|stroke| stroke.begins <= elapsed).expect("the primary begins at 0");
            let (spot, p) = stroke.at(elapsed - stroke.begins);
            let moving = (std::f64::consts::PI * p).sin();
            place(pointer, (spot.0 + shake.0 * moving, spot.1 + shake.1 * moving), viewport)
        };
        if moved(pointer, at, point) {
            points.push((point, ms(waited)));
            (waited, at) = (0.0, point);
        }
    }
    match points.last_mut() {
        Some(last) if last.0 == to => last.1 += ms(waited),
        _ => points.push((to, ms(waited))),
    }
    points
}

/// The hand moving the mouse with no target: `after` into a pause, its
/// legs one after another without a stop long enough to end the stroke.
#[derive(Clone, Debug)]
pub(crate) struct Drift {
    pub after: Duration,
    pub legs: Vec<Leg>,
}

/// One leg of a drift: `rest` after the leg before (or the drift's
/// start), `by` (x, y) CSS pixels from where the mouse is, taking `took`.
#[derive(Clone, Debug)]
pub(crate) struct Leg {
    pub rest: Duration,
    pub by: Point,
    pub took: Duration,
}

impl Drift {
    /// From its start to its end.
    pub(crate) fn lasts(&self) -> Duration {
        self.legs.iter().map(|leg| leg.rest + leg.took).sum()
    }
}

/// Whether, in a reading pause with `left` still to go, the hand moves
/// the mouse: in about one pause of eight longer than 2.5 s it flicks it
/// (`flick`); else in 30–50% of pauses longer than 4 s it drifts once,
/// 20–120 px, slowly, and in about half of those it wanders on, mostly
/// back the way it came, pausing under 150 ms, so its whole way is seldom
/// straight.
pub(crate) fn drift(rng: &mut Rng, left: Duration) -> Option<Drift> {
    let left_ms = left.as_secs_f64() * 1000.0;
    if left > Duration::from_millis(2500) && rng.unit() < 0.125 {
        let mut flicked = Drift { after: Duration::ZERO, legs: flick(rng) };
        let lasts = flicked.lasts().as_secs_f64() * 1000.0;
        if lasts < left_ms {
            flicked.after = ms(rng.between(0.1, 0.6) * (left_ms - lasts));
            return Some(flicked);
        }
    }
    if left <= Duration::from_secs(4) || rng.unit() >= rng.between(0.3, 0.5) {
        return None;
    }
    let took = rng.between(400.0, 900.0);
    let (reach, angle) = (rng.between(20.0, 120.0), rng.between(0.0, std::f64::consts::TAU));
    let mut legs = vec![Leg { rest: Duration::ZERO, by: (reach * angle.cos(), reach * angle.sin()), took: ms(took) }];
    if rng.unit() < 0.5 {
        let (on, turn) = (reach * rng.between(0.3, 1.0), angle + std::f64::consts::PI + rng.between(-1.2, 1.2));
        legs.push(Leg { rest: ms(rng.between(30.0, 150.0)), by: (on * turn.cos(), on * turn.sin()), took: ms(rng.between(250.0, 700.0)) });
    }
    let mut drift = Drift { after: Duration::ZERO, legs };
    drift.after = ms(rng.between(0.15, 0.6) * (left_ms - drift.lasts().as_secs_f64() * 1000.0));
    Some(drift)
}

/// The hand flicking the mouse to and fro with no aim, as an idle hand
/// does now and then: two to four fast legs of 80–700 px (most a few
/// hundred), each turning back near the way it came about as far, 4–9 px a ms on
/// average, with at most 40 ms between them.
pub(crate) fn flick(rng: &mut Rng) -> Vec<Leg> {
    let (mut angle, mut reach) = (rng.between(0.0, std::f64::consts::TAU), rng.log_normal(250.0, 0.5).clamp(80.0, 700.0));
    (0..rng.whole(2, 4))
        .map(|leg| {
            if leg > 0 {
                angle += std::f64::consts::PI + rng.between(-0.7, 0.7);
                reach = (reach * rng.between(0.7, 1.3)).clamp(80.0, 700.0);
            }
            let took = (reach / rng.between(4.0, 9.0)).clamp(30.0, 200.0);
            let rest = if leg == 0 { 0.0 } else { rng.between(0.0, 40.0) };
            Leg { rest: ms(rest), by: (reach * angle.cos(), reach * angle.sin()), took: ms(took) }
        })
        .collect()
}

/// `by` from `from`, turned back on an axis where it would leave the
/// `viewport` (a pixel from its edges), and cut where both ways would.
pub(crate) fn fit(from: Point, by: Point, viewport: Point) -> Point {
    let one = |at: f64, by: f64, size: f64| {
        let high = (size - 1.0).max(1.0);
        let inside = |to: f64| (1.0..=high).contains(&to);
        if inside(at + by) {
            by
        } else if inside(at - by) {
            -by
        } else {
            (at + by).clamp(1.0, high) - at
        }
    };
    (one(from.0, by.0, viewport.0), one(from.1, by.1, viewport.1))
}

/// Where in a target (left, top, width, height) the click lands: a place
/// the `pointer` reports near its middle, within its central 60% and 2 px
/// from its edges, of the part inside the `viewport`.
pub(crate) fn aim(rng: &mut Rng, pointer: Pointer, rect: (f64, f64, f64, f64), viewport: Point) -> Point {
    let (left, top) = (rect.0.max(0.0), rect.1.max(0.0));
    let (right, bottom) = ((rect.0 + rect.2).min(viewport.0), (rect.1 + rect.3).min(viewport.1));
    let (width, height) = ((right - left).max(0.0), (bottom - top).max(0.0));
    let (cx, cy) = (left + width / 2.0, top + height / 2.0);
    let one = |rng: &mut Rng, middle: f64, size: f64| {
        let reach = (0.3 * size).min((size / 2.0 - 2.0).max(0.0));
        let at = rng.truncated(middle, 0.12 * size, middle - reach, middle + reach);
        match pointer {
            Pointer::Points => at,
            Pointer::Pixels => {
                let (low, high) = ((middle - reach).ceil(), (middle + reach).floor());
                if low <= high { at.round().clamp(low, high) } else { at.round() }
            }
        }
    };
    place(pointer, (one(rng, cx, width), one(rng, cy, height)), viewport)
}

/// Resting over something before acting on it (a key, the next thing
/// after a click).
pub(crate) fn hover(rng: &mut Rng) -> Duration {
    ms(rng.log_normal(180.0, 0.4).clamp(80.0, 600.0))
}

/// From the mouse reaching its target to pressing it: a hand that aimed
/// presses as it arrives, mostly within a few tens of ms, now and then
/// after a longer look.
pub(crate) fn poise(rng: &mut Rng) -> Duration {
    ms(rng.log_normal(10.0, 1.1).min(150.0))
}

/// The button held down: mostly 60–130 ms, with a tail to about 300.
pub(crate) fn hold(rng: &mut Rng) -> Duration {
    ms(rng.log_normal(92.0, 0.4).clamp(40.0, 300.0))
}

/// How far the hand may move while the button is down, on either axis,
/// in CSS pixels: a page starts dragging a link or an image past 4.
const DRAG_SLACK: f64 = 3.5;

/// What the hand does while the button is down for `held` after pressing
/// at `at`: in about three presses of four it moves a little, a path of
/// 1–15 px (mostly a few) in two to six moves a mouse reports 5–12 ms
/// apart, some way into the press, never more than `DRAG_SLACK` from
/// where it pressed on either axis, and a pixel inside the edges of
/// `within` (the target's box, left, top, width, height) and the
/// `viewport`. Each move's place as the `pointer` reports it, with its
/// wait after the one before (the first's after the press). None when the
/// hand stays still.
pub(crate) fn wiggle(
    rng: &mut Rng,
    pointer: Pointer,
    held: Duration,
    at: Point,
    within: (f64, f64, f64, f64),
    viewport: Point,
) -> Vec<(Duration, Point)> {
    if rng.unit() >= 0.75 {
        return Vec::new();
    }
    let bounds = |at: f64, low: f64, size: f64, view: f64| {
        let (low, high) = ((at - DRAG_SLACK).max(low.max(0.0) + 1.0), (at + DRAG_SLACK).min((low + size).min(view) - 1.0));
        (low.min(at), high.max(at))
    };
    let (xs, ys) = (bounds(at.0, within.0, within.2, viewport.0), bounds(at.1, within.1, within.3, viewport.1));
    let held = held.as_secs_f64() * 1000.0;
    let steps = rng.whole(2, 6);
    let step = rng.log_normal(5.0, 0.7).clamp(1.0, 15.0) / f64::from(steps);
    let (mut angle, mut t, mut since) = (rng.between(0.0, std::f64::consts::TAU), held * rng.between(0.1, 0.4), 0.0);
    let (mut here, mut moves) = (at, Vec::new());
    for _ in 0..steps {
        if t > held - 4.0 {
            break;
        }
        angle += 0.9 * rng.normal();
        let (x, y) = (here.0 + step * angle.cos(), here.1 + step * angle.sin());
        if !(xs.0..=xs.1).contains(&x) || !(ys.0..=ys.1).contains(&y) {
            angle += std::f64::consts::PI;
        }
        let next = place(pointer, (x.clamp(xs.0, xs.1), y.clamp(ys.0, ys.1)), viewport);
        if moved(pointer, here, next) {
            moves.push((ms(t - since), next));
            (here, since) = (next, t);
        }
        t += rng.truncated(8.0, 1.5, 5.0, 12.0);
    }
    moves
}

/// From clicking into a field to its first key: a person looks at what
/// to type, mostly a second or two, now and then four.
pub(crate) fn to_keys(rng: &mut Rng) -> Duration {
    ms(rng.log_normal(1500.0, 0.55).clamp(600.0, 4500.0))
}

/// After a click, before the next thing.
pub(crate) fn settle(rng: &mut Rng) -> Duration {
    ms(rng.log_normal(650.0, 0.4).clamp(300.0, 1800.0))
}

/// A key held down: log-normal around the person's own hold, which is
/// longer the slower they type, from about 130 ms at 30 wpm to 100 ms at
/// 75. Typists hold a key 116 ms on average (SD 24), and even fast ones
/// rarely under 80; a hold much shorter than the typing speed suggests
/// reads as a machine's.
///
/// Now and then a key stays down longer, as a finger rests on it, though
/// never as long as the system's key repeat takes to start.
pub(crate) fn key_hold(rng: &mut Rng, person: &Person) -> Duration {
    if rng.unit() < 0.04 {
        return ms(rng.log_normal(230.0, 0.3).clamp(160.0, LONGEST_KEY_HOLD));
    }
    let slow = ((75.0 - person.typing_wpm) / 45.0).clamp(0.0, 1.0);
    ms(rng.log_normal(100.0 + 30.0 * slow, 0.2).clamp(55.0, 240.0))
}

const LONGEST_KEY_HOLD: f64 = 450.0;

/// The typist of one fill: when each key goes down after the one before.
pub(crate) struct Typist {
    mean: f64,
    until_pause: u32,
}

impl Typist {
    pub(crate) fn new(person: &Person, rng: &mut Rng) -> Typist {
        Typist { mean: 60_000.0 / (5.0 * person.typing_wpm), until_pause: rng.whole(6, 15) }
    }

    /// From one key's going down to the next's, after typing `typed`, whose
    /// key was held `held`, before typing `next`: with a pause to plan now
    /// and then, and a longer one after punctuation, never sooner than 8 ms
    /// after its release, unless the two roll over, the next key going
    /// down before the last comes up, as a typist's fingers do on letters
    /// they type together often.
    pub(crate) fn gap(&mut self, rng: &mut Rng, typed: &str, next: Option<&str>, held: Duration) -> Duration {
        let sigma: f64 = 0.35;
        let mu = self.mean.ln() - sigma * sigma / 2.0;
        let mut gap = (mu + sigma * rng.normal()).exp().clamp(80.0, 650.0);
        let mut paused = false;
        self.until_pause = self.until_pause.saturating_sub(1);
        if self.until_pause == 0 {
            gap += rng.truncated(250.0, 90.0, 100.0, 600.0);
            self.until_pause = rng.whole(6, 15);
            paused = true;
        }
        if typed.chars().any(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?')) {
            gap += rng.truncated(450.0, 140.0, 180.0, 900.0);
            paused = true;
        }
        if let Some(next) = next.filter(|_| !paused)
            && rng.unit() < roll_chance(typed, next)
        {
            let rolled = held.as_secs_f64() * 1000.0 - rng.truncated(28.0, 14.0, 6.0, 60.0);
            if rolled >= LEAST_ROLLED_GAP {
                return ms(rolled);
            }
        }
        ms(gap).max(held + Duration::from_millis(8))
    }
}

const LEAST_ROLLED_GAP: f64 = 40.0;

/// How often a typist's next key goes down before the last comes up:
/// most on the pairs English types most, often across hands, seldom with
/// one hand, never on one key twice, and only between keys that need no
/// Shift (which would change what the held key types).
fn roll_chance(typed: &str, next: &str) -> f64 {
    let plain = |s: &str| {
        let mut chars = s.chars();
        matches!((chars.next(), chars.next()), (Some(c), None) if c.is_ascii_lowercase() || c.is_ascii_digit() || c == ' ')
    };
    if !plain(typed) || !plain(next) || typed == next {
        return 0.0;
    }
    if FREQUENT_PAIRS.iter().any(|pair| pair.starts_with(typed) && pair.ends_with(next)) {
        return 0.55;
    }
    if hand(typed) != hand(next) {
        0.3
    } else {
        0.1
    }
}

const FREQUENT_PAIRS: [&str; 30] = [
    "th", "he", "in", "er", "an", "re", "on", "at", "en", "nd", "ti", "es", "or", "te", "of", "ed", "is", "it", "al", "ar", "st", "to", "nt", "ng", "se", "ha", "ou", "le", "e ", "s ",
];

#[derive(PartialEq)]
enum Hand {
    Left,
    Right,
    Thumb,
}

fn hand(key: &str) -> Hand {
    match key {
        " " => Hand::Thumb,
        _ if key.chars().all(|c| "qwertasdfgzxcvb12345".contains(c)) => Hand::Left,
        _ => Hand::Right,
    }
}

/// A key the agent's typing presses.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Press {
    /// A character, by its key (or as text when no key types it).
    Char(String),
    Backspace,
}

/// One key of a fill: when it goes down after the key before it went down
/// (zero for the first), and how long it's held.
#[derive(Clone, Debug)]
pub(crate) struct Keystroke {
    pub(crate) press: Press,
    pub(crate) gap: Duration,
    pub(crate) held: Duration,
}

/// The keys that type `text`, as `typist` types it. In `prose` (words
/// someone writes, never a value that must be exact) a key now and then
/// lands on its neighbour and is taken back with Backspace, at once or
/// after one more letter, before the right one: what's typed in the end
/// is always `text`.
pub(crate) fn keystrokes(rng: &mut Rng, person: &Person, typist: &mut Typist, text: &str, prose: bool) -> Vec<Keystroke> {
    use unicode_segmentation::UnicodeSegmentation;
    let graphemes: Vec<&str> = text.graphemes(true).collect();
    let mut planned: Vec<Press> = Vec::with_capacity(graphemes.len());
    let mut since_slip = 0;
    let mut at = 0;
    while at < graphemes.len() {
        since_slip += 1;
        let within_word = at > 0 && is_letter(graphemes[at - 1]);
        let slip = if prose && within_word && since_slip > SLIPS_APART && rng.unit() < SLIP_CHANCE { neighbour(rng, graphemes[at]) } else { None };
        let Some(wrong) = slip else {
            planned.push(Press::Char(graphemes[at].to_owned()));
            at += 1;
            continue;
        };
        since_slip = 0;
        planned.push(Press::Char(wrong.to_owned()));
        let on = graphemes.get(at + 1).copied().filter(|next| is_letter(next) && rng.unit() < 0.3);
        if let Some(on) = on {
            planned.push(Press::Char(on.to_owned()));
            planned.extend([Press::Backspace, Press::Backspace]);
            planned.extend([graphemes[at], on].map(|g| Press::Char(g.to_owned())));
            at += 2;
        } else {
            planned.push(Press::Backspace);
            planned.push(Press::Char(graphemes[at].to_owned()));
            at += 1;
        }
    }
    let mut strokes: Vec<Keystroke> = Vec::with_capacity(planned.len());
    let mut gap = Duration::ZERO;
    for (index, press) in planned.iter().enumerate() {
        let held = key_hold(rng, person);
        strokes.push(Keystroke { press: press.clone(), gap, held });
        let typed = match press {
            Press::Char(c) => c.as_str(),
            Press::Backspace => "\u{8}",
        };
        let next = match planned.get(index + 1) {
            Some(Press::Char(c)) => Some(c.as_str()),
            _ => None,
        };
        gap = typist.gap(rng, typed, next, held);
        let noticed = matches!(planned.get(index + 1), Some(Press::Backspace)) && !matches!(press, Press::Backspace);
        if noticed {
            gap += ms(rng.log_normal(380.0, 0.35).clamp(180.0, 1000.0));
        }
    }
    strokes
}

const SLIP_CHANCE: f64 = 0.015;
const SLIPS_APART: usize = 25;

fn is_letter(grapheme: &str) -> bool {
    grapheme.len() == 1 && grapheme.as_bytes()[0].is_ascii_lowercase()
}

/// A key beside `grapheme`'s on its row of a QWERTY keyboard, for a
/// lowercase letter.
fn neighbour(rng: &mut Rng, grapheme: &str) -> Option<&'static str> {
    const ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
    if !is_letter(grapheme) {
        return None;
    }
    let row = ROWS.iter().find(|row| row.contains(grapheme))?;
    let at = row.find(grapheme)?;
    let left = at.checked_sub(1);
    let right = (at + 1 < row.len()).then_some(at + 1);
    let side = match (left, right) {
        (Some(left), Some(right)) => {
            if rng.unit() < 0.5 {
                left
            } else {
                right
            }
        }
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => return None,
    };
    Some(&row[side..=side])
}

/// Whether `text` reads as words someone writes (a message, a post, a
/// search), where a slip taken back is natural, rather than a value that
/// must be exact (an address, a code, a number, a name of something).
pub(crate) fn reads_as_prose(text: &str) -> bool {
    let chars = text.chars().count();
    let wordish = text.chars().filter(|c| c.is_alphabetic() || c.is_whitespace()).count();
    text.split_whitespace().count() >= 3 && wordish * 100 >= chars * 85 && !text.contains('@') && !text.contains("://")
}

/// About how long typing `text` takes `person`: what a fill is planned
/// to take, before it starts.
pub(crate) fn typing_time(person: &Person, text: &str) -> Duration {
    let count = text.chars().count() as f64;
    let punctuation = text.chars().filter(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?')).count() as f64;
    ms(count * 60_000.0 / (5.0 * person.typing_wpm) + count / 10.5 * 250.0 + punctuation * 450.0)
}

/// The CSS pixels one notch of a mouse's wheel scrolls in Chrome on Linux
/// (`MouseWheelEvent::kWheelDelta` there), as each wheel event sent says.
pub(crate) const NOTCH: f64 = 120.0;

/// A scroll nearer than half a notch to where it should end is near enough.
pub(crate) const NEAR_ENOUGH: f64 = NOTCH / 2.0;

/// How a notch of the wheel reaches a page, as the system the browser runs
/// on reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Wheel {
    /// Linux: every notch the same `NOTCH`.
    Notches,
    /// macOS: a notch is a tenth of a line, 40 CSS pixels a line in Chrome,
    /// accelerated the faster the wheel spins (up to 64 times), in the
    /// system's 16.16 fixed point; so the first notch of a bout scrolls
    /// 4 px and a fast spin's grow through 14, 72 and 160 to about 256.
    Accelerated,
}

impl Wheel {
    pub(crate) const HERE: Wheel = if cfg!(target_os = "macos") { Wheel::Accelerated } else { Wheel::Notches };
}

/// The macOS system's lines for one notch before acceleration.
const TENTH: f64 = 0.1;
/// Chrome's CSS pixels for a line of a Mac's wheel (`kScrollbarPixelsPerCocoaTick`).
const MAC_LINE: f64 = 40.0;
/// The most the hand's spin multiplies a Mac's notch by: just under 1.5
/// lines, the most Chrome on a Mac still counts as one notch to a page
/// (wheelDeltaY 120, then 240 past it). The browser's own input says one
/// notch for every wheel event, so a faster spin, whose events a page
/// would count as several notches, isn't one the agent's hand makes.
const MOST_GAIN: f64 = 14.99;
/// The most a notch's gap raises the acceleration by, as a power of how
/// much shorter than `STEADY_GAP` it is.
const MOST_GROWTH: f64 = 1.45;
/// Notches this far apart, in ms, keep the acceleration as it is; closer
/// ones raise it, farther ones let it fall.
const STEADY_GAP: f64 = 90.0;

/// One turn of the wheel by a notch: the wait before it, the CSS pixels
/// its wheel event says it scrolls, and how far (x, y) the hand moves the
/// mouse in that wait, if it does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Notch {
    pub wait: Duration,
    pub by: f64,
    pub nudge: Option<Point>,
}

/// A hand spinning the wheel: what each notch scrolls after the one before.
#[derive(Clone)]
struct Spin {
    wheel: Wheel,
    gain: f64,
}

impl Spin {
    fn new(wheel: Wheel) -> Spin {
        Spin { wheel, gain: 1.0 }
    }

    /// The notch `wait` after the last (the first of a bout waits none).
    fn turn(&mut self, rng: &mut Rng, wait: Duration) -> Notch {
        let by = match self.wheel {
            Wheel::Notches => NOTCH,
            Wheel::Accelerated => {
                let gap = wait.as_secs_f64() * 1000.0;
                self.gain = if gap == 0.0 {
                    1.0
                } else {
                    let growth = (STEADY_GAP / gap).powf(rng.between(1.15, MOST_GROWTH));
                    (self.gain * growth).clamp(1.0, MOST_GAIN)
                };
                ((TENTH * self.gain * 65536.0).round() / 65536.0) * MAC_LINE
            }
        };
        Notch { wait, by, nudge: None }
    }

    /// The wait before the next notch of a spin: on Linux 25–90 ms; on a
    /// Mac 12–250, never so short that the next notch would pass
    /// `MOST_GAIN`.
    fn wait(&self, rng: &mut Rng) -> Duration {
        match self.wheel {
            Wheel::Notches => ms(rng.log_normal(45.0, 0.35).clamp(25.0, 90.0)),
            Wheel::Accelerated => {
                for _ in 0..8 {
                    let gap = rng.log_normal(55.0, 0.5).clamp(12.0, 250.0);
                    if self.gain * (STEADY_GAP / gap).powf(MOST_GROWTH) < MOST_GAIN {
                        return ms(gap);
                    }
                }
                ms(STEADY_GAP * (self.gain / MOST_GAIN).powf(1.0 / MOST_GROWTH) * rng.between(1.05, 1.5))
            }
        }
    }
}

/// The hand moving the mouse a little while it turns the wheel, in about
/// half the `bout`s: 1–10 px in all (most a few), in one to three of its
/// notches' waits after the first.
fn stir(rng: &mut Rng, bout: &mut [Notch]) {
    if bout.len() < 2 || rng.unit() >= 0.5 {
        return;
    }
    let (total, angle) = (rng.log_normal(3.0, 0.6).clamp(1.0, 10.0), rng.between(0.0, std::f64::consts::TAU));
    let moves = rng.whole(1, 3.min(bout.len() as u32 - 1));
    for _ in 0..moves {
        let turn = angle + 0.5 * rng.normal();
        let step = total / f64::from(moves);
        let notch = &mut bout[rng.whole(1, bout.len() as u32 - 1) as usize];
        let (x, y) = notch.nudge.unwrap_or((0.0, 0.0));
        notch.nudge = Some((x + step * turn.cos(), y + step * turn.sin()));
    }
}

/// The bouts that turn the `wheel` `pages` screens of `height` px: a bout
/// 2–8 notches (on a Mac, whose notches are smaller, 2–10) as `Spin::wait`
/// spaces them, the first waiting none, the mouse moved a little in about
/// half of them (`stir`), until the notches come nearest to the screens
/// asked for (on Linux, the whole notches nearest them; on a Mac, until
/// they reach them), 256 notches at most.
pub(crate) fn bouts(rng: &mut Rng, wheel: Wheel, height: f64, pages: u8) -> Vec<Vec<Notch>> {
    let far = height * f64::from(pages);
    let mut left = match wheel {
        Wheel::Notches => ((far / NOTCH).round() as u32).clamp(1, 256),
        Wheel::Accelerated => 256,
    };
    let (mut bouts, mut gone) = (Vec::new(), 0.0);
    while left > 0 && (wheel == Wheel::Notches || gone < far || bouts.is_empty()) {
        let mut spin = Spin::new(wheel);
        let mut bout = Vec::new();
        let most = if wheel == Wheel::Accelerated { 10 } else { 8 };
        for i in 0..rng.whole(2, most).min(left) {
            let wait = if i == 0 { Duration::ZERO } else { spin.wait(rng) };
            let notch = spin.turn(rng, wait);
            bout.push(notch);
            gone += notch.by;
            left -= 1;
            if wheel == Wheel::Accelerated && gone >= far {
                break;
            }
        }
        stir(rng, &mut bout);
        bouts.push(bout);
    }
    bouts
}

/// The notches that scroll about `far` px in one go, to bring something
/// into view, each while it brings the scroll nearer: on Linux the whole
/// notches nearest it; on a Mac a spin that slows as it nears, as a hand
/// does, so the acceleration falls. 128 notches at most.
pub(crate) fn spin_to(rng: &mut Rng, wheel: Wheel, far: f64) -> Vec<Notch> {
    let mut spin = Spin::new(wheel);
    let (mut notches, mut gone) = (Vec::new(), 0.0);
    while notches.len() < 128 {
        let left = far - gone;
        let slowly = |rng: &mut Rng| ms(rng.between(110.0, 220.0));
        let wait = if notches.is_empty() {
            Duration::ZERO
        } else if wheel == Wheel::Accelerated && spin.gain * TENTH * MAC_LINE * 2.5 > left {
            slowly(rng)
        } else {
            spin.wait(rng)
        };
        let mut next = spin.clone();
        let mut notch = next.turn(rng, wait);
        if (left - notch.by).abs() >= left && wheel == Wheel::Accelerated && !notches.is_empty() {
            let wait = slowly(rng);
            next = spin.clone();
            notch = next.turn(rng, wait);
        }
        if (left - notch.by).abs() >= left {
            break;
        }
        (spin, gone) = (next, gone + notch.by);
        notches.push(notch);
    }
    notches
}

/// A pause between two bouts of the wheel, and what the hand on the
/// mouse does in it. In about a third it drifts on as its owner reads,
/// 20–500 px (most under 200), the pause as long as that takes; else
/// mostly it shifts a little, as a finger lifting off and finding the
/// wheel again does, 1–20 px (most under 6) over 100–300 ms within the
/// pause; now and then it stays still.
pub(crate) fn between_bouts(rng: &mut Rng) -> (Duration, Option<Drift>) {
    let pause = rng.between(250.0, 700.0);
    let roll = rng.unit();
    let angle = rng.between(0.0, std::f64::consts::TAU);
    if roll < 1.0 / 3.0 {
        let reach = rng.log_normal(110.0, 1.0).clamp(20.0, 500.0);
        let (after, took) = (rng.between(50.0, 250.0), rng.between(200.0, 400.0) + 0.6 * reach);
        let pause = pause.max(after + took + rng.between(100.0, 300.0));
        let legs = vec![Leg { rest: Duration::ZERO, by: (reach * angle.cos(), reach * angle.sin()), took: ms(took) }];
        return (ms(pause), Some(Drift { after: ms(after), legs }));
    }
    if roll > 1.0 - 0.12 {
        return (ms(pause), None);
    }
    let reach = rng.log_normal(5.0, 0.8).clamp(1.0, 20.0);
    let took = rng.between(100.0, 300.0).min(pause);
    let after = rng.unit() * (pause - took);
    let legs = vec![Leg { rest: Duration::ZERO, by: (reach * angle.cos(), reach * angle.sin()), took: ms(took) }];
    (ms(pause), Some(Drift { after: ms(after), legs }))
}

/// The most words of a page's new text read before its next change: an
/// agent reads all of what it's given, a person about to click glances at
/// the few labels around what they click, which Claktory can't tell apart.
/// So a page's change waits at most about 5 s after a read (10 words at the
/// slowest reading rate, and the longest look), most of which the model's
/// own time already takes, never the minute a whole page would.
pub(crate) const READ_AT_MOST: usize = 10;

/// The time a person takes to look over `words` new words of a page.
pub(crate) fn reading(rng: &mut Rng, person: &Person, words: usize) -> Duration {
    let orientation = rng.truncated(1.0, 0.25, 0.5, 1.5);
    Duration::from_secs_f64(orientation + 60.0 * words.min(READ_AT_MOST) as f64 / person.reading_wpm)
}

/// The words in `text`.
pub(crate) fn words(text: &str) -> usize {
    text.split_whitespace().filter(|word| word.chars().any(char::is_alphanumeric)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_draw_stays_in_its_bounds() {
        let mut rng = Rng::seeded(7);
        for _ in 0..2000 {
            let person = Person::drawn(&mut rng);
            assert!((30.0..=75.0).contains(&person.typing_wpm) && (175.0..=300.0).contains(&person.reading_wpm));
            let d = rng.between(0.0, 2000.0);
            let w = rng.between(1.0, 400.0);
            let t = travel(&mut rng, d, w);
            assert!((Duration::from_millis(120)..=Duration::from_millis(900)).contains(&t), "{t:?}");
            assert!((Duration::from_millis(600)..=Duration::from_millis(4500)).contains(&to_keys(&mut rng)));
            assert!((Duration::from_millis(80)..=Duration::from_millis(600)).contains(&hover(&mut rng)));
            assert!((Duration::from_millis(40)..=Duration::from_millis(300)).contains(&hold(&mut rng)));
            assert!(poise(&mut rng) <= Duration::from_millis(150));
            assert!((Duration::from_millis(300)..=Duration::from_millis(1800)).contains(&settle(&mut rng)));
            for pointer in [Pointer::Pixels, Pointer::Points] {
                let (x, y) = aim(&mut rng, pointer, (100.0, 50.0, 80.0, 30.0), (1280.0, 720.0));
                assert!((100.0 + 80.0 * 0.2..=100.0 + 80.0 * 0.8).contains(&x) && (52.0..=78.0).contains(&y), "{x},{y}");
                assert!(pointer == Pointer::Points || (x.fract() == 0.0 && y.fract() == 0.0), "{x},{y}");
            }
        }
    }

    #[test]
    fn a_farther_smaller_target_takes_longer_on_average() {
        let mut rng = Rng::seeded(1);
        let mean = |rng: &mut Rng, d: f64, w: f64| (0..500).map(|_| travel(rng, d, w).as_secs_f64()).sum::<f64>() / 500.0;
        assert!(mean(&mut rng, 900.0, 20.0) > mean(&mut rng, 100.0, 200.0));
        let across = mean(&mut rng, 900.0, 40.0);
        assert!((0.3..=0.5).contains(&across), "across a screen to a button in {across} s");
    }

    #[test]
    fn the_mouse_arrives_inside_the_viewport_over_its_time_at_a_usb_mouses_rate() {
        for pointer in [Pointer::Pixels, Pointer::Points] {
            let mut rng = Rng::seeded(3);
            let took = Duration::from_millis(600);
            let to = (1200.25, 20.5);
            let points = path(&mut rng, pointer, (10.0, 700.0), to, 40.0, (1280.0, 720.0), took);
            assert_eq!(points.last().unwrap().0, place(pointer, to, (1280.0, 720.0)));
            assert!(points.len() >= 50, "{}", points.len());
            let total: Duration = points.iter().map(|(_, gap)| *gap).sum();
            assert!(total.abs_diff(took) < Duration::from_millis(1), "{total:?}");
            assert!(points.iter().all(|((x, y), _)| (0.0..1280.0).contains(x) && (0.0..720.0).contains(y)));
            assert!(points.windows(2).all(|pair| moved(pointer, pair[0].0, pair[1].0)), "no report without a move");
            let fractional = points.iter().filter(|((x, y), _)| x.fract() != 0.0 || y.fract() != 0.0).count();
            match pointer {
                Pointer::Pixels => assert_eq!(fractional, 0, "whole pixels"),
                Pointer::Points => assert!(fractional * 10 >= points.len() * 9, "between pixels: {fractional} of {}", points.len()),
            }
            let fast = points.iter().filter(|(_, gap)| *gap <= Duration::from_millis(10)).count();
            assert!(fast * 10 >= points.len() * 7, "mostly 125 Hz: {fast} of {}", points.len());
            assert!(path(&mut rng, pointer, (5.0, 5.0), (5.2, 5.0), 40.0, (100.0, 100.0), took).is_empty(), "no trip in place");
            let short = path(&mut rng, pointer, (5.0, 5.0), (8.4, 5.0), 40.0, (100.0, 100.0), took);
            assert_eq!(short.last().unwrap().0, place(pointer, (8.4, 5.0), (100.0, 100.0)));
            assert!(short.len() <= 3 || pointer == Pointer::Points, "{short:?}");
            let again = |seed| path(&mut Rng::seeded(seed), pointer, (10.0, 700.0), (1200.0, 20.0), 12.0, (1280.0, 720.0), took);
            assert_eq!(again(4), again(4), "the same seed, the same way");
        }
    }

    #[test]
    fn a_movement_speeds_up_fast_and_slows_down_long() {
        let mut rng = Rng::seeded(8);
        let mut peaks = Vec::new();
        for _ in 0..300 {
            let took = Duration::from_millis(700);
            let points = path(&mut rng, Pointer::Pixels, (100.0, 400.0), (550.0, 380.0), 400.0, (1280.0, 720.0), took);
            let (mut t, mut at, mut speeds) = (0.0, (100.0, 400.0), Vec::new());
            for ((x, y), gap) in &points {
                let gap = gap.as_secs_f64() * 1000.0;
                t += gap;
                speeds.push((t, (x - at.0).hypot(y - at.1) / gap));
                at = (*x, *y);
            }
            let smooth: Vec<(f64, f64)> =
                speeds.windows(5).map(|five| (five[2].0, five.iter().map(|(_, speed)| speed).sum::<f64>() / 5.0)).collect();
            let peak = smooth.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
            peaks.push(peak / 700.0);
        }
        let mean = peaks.iter().sum::<f64>() / peaks.len() as f64;
        assert!((0.28..=0.45).contains(&mean), "the speed peaks {mean} of the way through");
        assert!(peaks.iter().filter(|peak| **peak < 0.5).count() >= 270, "{peaks:?}");
    }

    #[test]
    fn corrections_follow_only_a_miss_and_end_on_the_target() {
        let mut rng = Rng::seeded(12);
        let (from, to) = ((50.0, 50.0), (850.0, 450.0));
        let (mut corrected, mut overshot) = (0, 0);
        for _ in 0..2000 {
            let wide = strokes(&mut rng, from, (350.0, 250.0), 400.0, 600.0);
            assert_eq!(wide.len(), 1, "a wide, near target is never missed: {wide:?}");
            let small = strokes(&mut rng, from, to, 10.0, 800.0);
            assert_eq!(small.last().unwrap().end, to);
            let last = small.last().unwrap();
            assert!((last.begins + last.took - 800.0).abs() < 1e-6, "{small:?}");
            if small.len() > 1 {
                corrected += 1;
                let end = small[0].end;
                assert!((end.0 - to.0).hypot(end.1 - to.1) > ON_TARGET * 10.0, "{small:?}");
                assert!(small.len() <= 3);
                assert!(small.windows(2).all(|pair| pair[1].begins >= pair[0].begins + pair[0].took && pair[1].from == pair[0].end));
                if (end.0 - from.0).hypot(end.1 - from.1) > (to.0 - from.0).hypot(to.1 - from.1) {
                    overshot += 1;
                }
            }
        }
        assert!(corrected > 1500, "a small far target is mostly missed first: {corrected}");
        assert!((200..=500).contains(&overshot), "now and then past it: {overshot}");
    }

    #[test]
    fn ways_bend_as_a_hands_do_and_few_are_straight() {
        let mut rng = Rng::seeded(17);
        let straightness = |points: &[(Point, Duration)], from: Point| {
            let (mut at, mut length) = (from, 0.0);
            for (point, _) in points {
                length += (point.0 - at.0).hypot(point.1 - at.1);
                at = *point;
            }
            (at.0 - from.0).hypot(at.1 - from.1) / length
        };
        let mut all = Vec::new();
        for distance in [12.0, 40.0, 100.0, 240.0, 600.0] {
            let mut scores: Vec<f64> = (0..400)
                .map(|_| {
                    let from = (200.0, 300.0);
                    let took = travel(&mut rng, distance, 40.0);
                    let points = path(&mut rng, Pointer::Points, from, (200.0 + distance, 300.0), 40.0, (1280.0, 720.0), took);
                    straightness(&points, from)
                })
                .collect();
            scores.sort_by(f64::total_cmp);
            let median = scores[200];
            assert!((0.8..0.975).contains(&median), "a {distance} px way: median {median}");
            all.extend(scores);
        }
        // A person's: about one way in five nearly straight, most bowed a
        // little, a few hooked.
        let straight = all.iter().filter(|score| **score > 0.97).count();
        assert!(straight * 3 <= all.len() && straight * 12 >= all.len(), "{straight} of {} over 0.97", all.len());
        let hooked = all.iter().filter(|score| **score < 0.5).count();
        assert!(hooked * 20 <= all.len(), "{hooked} of {} under 0.5", all.len());
    }

    #[test]
    fn a_point_between_pixels_keeps_the_screen_and_the_window_exactly_apart() {
        let mut rng = Rng::seeded(31);
        for _ in 0..2000 {
            let point = place(Pointer::Points, (rng.between(0.0, 1920.0), rng.between(0.0, 1080.0)), (1920.0, 1080.0));
            let target = (rng.between(0.0, 1800.0), rng.between(0.0, 1000.0), 90.0, 30.0);
            let aimed = aim(&mut rng, Pointer::Points, target, (1920.0, 1080.0));
            for v in [point.0, point.1, aimed.0, aimed.1] {
                assert_eq!((v * SUBPIXELS).fract(), 0.0, "{v}");
                let screen = v as f32 + 173.0_f32;
                assert_eq!(f64::from(screen) - 173.0, v, "{v}");
            }
        }
    }

    #[test]
    fn the_hand_moves_a_little_while_the_button_is_down_but_never_far_enough_to_drag() {
        let mut rng = Rng::seeded(19);
        let (at, target, view) = ((400.5, 300.25), (380.0, 290.0, 60.0, 20.0), (1280.0, 720.0));
        let (mut still, mut paths) = (0, Vec::new());
        for _ in 0..2000 {
            let held = hold(&mut rng);
            let moves = wiggle(&mut rng, Pointer::Points, held, at, target, view);
            if moves.is_empty() {
                still += 1;
                continue;
            }
            let (mut here, mut length, mut after) = (at, 0.0, Duration::ZERO);
            for (wait, point) in &moves {
                after += *wait;
                length += (point.0 - here.0).hypot(point.1 - here.1);
                here = *point;
                assert!((point.0 - at.0).abs() <= DRAG_SLACK && (point.1 - at.1).abs() <= DRAG_SLACK, "{moves:?}");
                assert!((381.0..=439.0).contains(&point.0) && (291.0..=309.0).contains(&point.1), "inside the target: {moves:?}");
            }
            assert!(after < held, "{moves:?} in {held:?}");
            assert!(moves[1..].iter().all(|(wait, _)| *wait >= Duration::from_millis(5)), "as a mouse reports: {moves:?}");
            paths.push(length);
        }
        assert!((350..=650).contains(&still), "about one press in four stays still: {still}");
        paths.sort_by(f64::total_cmp);
        let median = paths[paths.len() / 2];
        assert!((2.0..=8.0).contains(&median) && paths[paths.len() - 1] <= 15.0, "{median} {:?}", paths.last());
        let edge = wiggle(&mut Rng::seeded(1), Pointer::Pixels, Duration::from_millis(200), (0.0, 0.0), (-10.0, -10.0, 20.0, 20.0), view);
        assert!(edge.iter().all(|(_, (x, y))| *x >= 0.0 && *y >= 0.0 && x.fract() == 0.0), "{edge:?}");
    }

    #[test]
    fn between_bouts_of_the_wheel_the_hand_mostly_shifts_a_little_and_now_and_then_drifts_far() {
        let mut rng = Rng::seeded(3);
        let mut reaches = Vec::new();
        for _ in 0..3000 {
            let (pause, drift) = between_bouts(&mut rng);
            assert!(pause >= Duration::from_millis(250), "{pause:?}");
            let Some(drift) = drift else {
                reaches.push(0.0);
                continue;
            };
            assert_eq!(drift.legs.len(), 1);
            assert!(drift.after + drift.lasts() <= pause + Duration::from_millis(1), "{drift:?} in {pause:?}");
            let leg = &drift.legs[0];
            reaches.push(leg.by.0.hypot(leg.by.1));
            assert!(leg.took >= Duration::from_millis(100) && leg.by.0.hypot(leg.by.1) <= 500.0 + 1e-6, "{drift:?}");
        }
        let share = |low: f64, high: f64| reaches.iter().filter(|r| (low..high).contains(*r)).count() as f64 / reaches.len() as f64;
        let (still, small, some, far, farther) = (share(0.0, 0.5), share(0.5, 6.0), share(6.0, 20.0), share(20.0, 100.0), share(100.0, 501.0));
        assert!((0.06..0.16).contains(&still) && (0.25..0.45).contains(&small) && (0.15..0.3).contains(&some), "{still} {small} {some}");
        assert!((0.1..0.25).contains(&far) && (0.12..0.3).contains(&farther), "{far} {farther}");
    }

    #[test]
    fn the_mouse_drifts_in_some_long_reading_pauses_only() {
        let mut rng = Rng::seeded(21);
        assert!((0..500).all(|_| drift(&mut rng, Duration::from_millis(2500)).is_none()));
        let left = Duration::from_secs(12);
        let moved: Vec<Drift> = (0..2000).filter_map(|_| drift(&mut rng, left)).collect();
        let (flicks, drifts): (Vec<Drift>, Vec<Drift>) = moved.into_iter().partition(|drift| drift.legs[0].took < Duration::from_millis(400));
        assert!((150..=350).contains(&flicks.len()) && (450..=950).contains(&drifts.len()), "{} {}", flicks.len(), drifts.len());
        for drift in flicks.iter().chain(&drifts) {
            assert!(drift.after + drift.lasts() < left, "{drift:?}");
        }
        for drift in &drifts {
            let first = &drift.legs[0];
            assert!((20.0..=120.0).contains(&first.by.0.hypot(first.by.1)), "{drift:?}");
            assert!((Duration::from_millis(400)..=Duration::from_millis(900)).contains(&first.took), "{drift:?}");
        }
        // Half wander on without stopping long enough to start a new
        // stroke, so a reader's whole way spreads from straight to doubled
        // back, as a hand's does.
        let wandering: Vec<&Drift> = drifts.iter().filter(|drift| drift.legs.len() == 2).collect();
        assert!(wandering.len() * 10 > drifts.len() * 4 && wandering.len() * 10 < drifts.len() * 6, "{} of {}", wandering.len(), drifts.len());
        let straightness = |legs: &[Leg]| {
            let net = (legs.iter().map(|leg| leg.by.0).sum::<f64>()).hypot(legs.iter().map(|leg| leg.by.1).sum::<f64>());
            net / legs.iter().map(|leg| leg.by.0.hypot(leg.by.1)).sum::<f64>()
        };
        let mut straight: Vec<f64> = wandering
            .iter()
            .map(|drift| {
                assert!(drift.legs[1].rest < Duration::from_millis(300), "{drift:?}");
                straightness(&drift.legs)
            })
            .collect();
        straight.sort_by(f64::total_cmp);
        let share_below = |at: f64| straight.iter().filter(|s| **s < at).count() as f64 / straight.len() as f64;
        assert!(share_below(0.2) > 0.08 && (0.55..0.85).contains(&share_below(0.5)) && share_below(0.75) == 1.0, "{straight:?}");
        // A flick goes far and fast, and mostly back.
        for flick in &flicks {
            let path: f64 = flick.legs.iter().map(|leg| leg.by.0.hypot(leg.by.1)).sum();
            let took: f64 = flick.legs.iter().map(|leg| leg.took.as_secs_f64() * 1000.0).sum();
            assert!((2..=4).contains(&flick.legs.len()) && path >= 160.0 && path / took >= 2.0, "{flick:?}");
            assert!(straightness(&flick.legs) < 0.8, "{flick:?}");
        }
    }

    #[test]
    fn a_move_that_would_leave_the_viewport_turns_back_or_stops_at_its_edge() {
        let view = (1000.0, 600.0);
        assert_eq!(fit((500.0, 300.0), (200.0, -100.0), view), (200.0, -100.0));
        assert_eq!(fit((900.0, 50.0), (200.0, -100.0), view), (-200.0, 100.0));
        assert_eq!(fit((500.0, 300.0), (800.0, 0.0), view), (499.0, 0.0));
    }

    #[test]
    fn typing_runs_at_the_typists_rate_with_pauses() {
        let mut rng = Rng::seeded(11);
        let person = Person { typing_wpm: 50.0, reading_wpm: 238.0 };
        let mut typist = Typist::new(&person, &mut rng);
        let text = "Copium Labs makes tools for people who build things, and ships them weekly";
        let mut total = Duration::ZERO;
        for c in text.chars() {
            let held = key_hold(&mut rng, &person);
            let gap = typist.gap(&mut rng, &c.to_string(), None, held);
            assert!(gap >= held + Duration::from_millis(8));
            total += gap;
        }
        // 75 characters at 50 wpm is 18 s before pauses; with them, a little more.
        assert!((Duration::from_secs(14)..Duration::from_secs(40)).contains(&total), "{total:?}");
    }

    #[test]
    fn keys_are_held_as_long_as_a_typists_and_longer_by_a_slower_one() {
        let mut rng = Rng::seeded(13);
        let median = |rng: &mut Rng, wpm: f64| {
            let person = Person { typing_wpm: wpm, reading_wpm: 238.0 };
            let mut holds: Vec<f64> = (0..2001).map(|_| key_hold(rng, &person).as_secs_f64() * 1000.0).collect();
            holds.sort_by(f64::total_cmp);
            assert!(holds[0] >= 55.0 && holds[2000] <= 450.0, "{} {}", holds[0], holds[2000]);
            // A long tail: now and then a key rests down well past the rest.
            let long = holds.iter().filter(|hold| **hold > 240.0).count();
            assert!((10..=120).contains(&long), "{long} of 2001 over 240 ms at {wpm} wpm");
            let below_80 = holds.iter().filter(|hold| **hold < 80.0).count();
            assert!(below_80 * 100 < 2001 * 15, "{below_80} of 2001 under 80 ms at {wpm} wpm");
            holds[1000]
        };
        let (slow, usual, fast) = (median(&mut rng, 30.0), median(&mut rng, 50.0), median(&mut rng, 75.0));
        assert!((95.0..=130.0).contains(&usual), "{usual}");
        assert!(slow > usual && usual > fast && fast >= 90.0, "{slow} {usual} {fast}");
    }

    /// What the keys of a fill leave in the field.
    fn typed(strokes: &[Keystroke]) -> String {
        let mut field = String::new();
        for stroke in strokes {
            match &stroke.press {
                Press::Char(c) => field.push_str(c),
                Press::Backspace => drop(field.pop()),
            }
        }
        field
    }

    #[test]
    fn a_typist_rolls_over_the_keys_english_types_together() {
        let mut rng = Rng::seeded(17);
        let person = Person { typing_wpm: 60.0, reading_wpm: 238.0 };
        let text = "there is nothing in the north that the rest of them want to see on the island at the end";
        let (mut rolled, mut pairs) = (0, 0);
        for _ in 0..40 {
            let mut typist = Typist::new(&person, &mut rng);
            let strokes = keystrokes(&mut rng, &person, &mut typist, text, false);
            assert_eq!(typed(&strokes), text);
            for pair in strokes.windows(2) {
                pairs += 1;
                if pair[1].gap < pair[0].held {
                    rolled += 1;
                    assert!(pair[1].gap >= Duration::from_millis(40), "{pair:?}");
                    assert_ne!(pair[0].press, pair[1].press, "never one key twice");
                }
            }
        }
        // Matt's own typing rolled over 30 of 93 keys.
        assert!((pairs * 18..=pairs * 40).contains(&(rolled * 100)), "{rolled} of {pairs}");
    }

    #[test]
    fn a_key_with_shift_or_after_a_pause_is_never_rolled_into() {
        let mut rng = Rng::seeded(19);
        let person = Person { typing_wpm: 75.0, reading_wpm: 238.0 };
        let text = "Then, A Big One. Then THE END! ok; on: it, at? an";
        for _ in 0..200 {
            let mut typist = Typist::new(&person, &mut rng);
            let strokes = keystrokes(&mut rng, &person, &mut typist, text, false);
            for pair in strokes.windows(2) {
                let (Press::Char(last), Press::Char(next)) = (&pair[0].press, &pair[1].press) else { continue };
                let plain = |s: &str| s.chars().all(|c| c.is_ascii_lowercase() || c == ' ');
                if !plain(last) || !plain(next) {
                    assert!(pair[1].gap >= pair[0].held + Duration::from_millis(8), "{pair:?}");
                }
            }
        }
    }

    #[test]
    fn a_slip_in_prose_is_a_neighbours_key_taken_back_and_values_never_slip() {
        let mut rng = Rng::seeded(23);
        let person = Person { typing_wpm: 60.0, reading_wpm: 238.0 };
        let text = "thanks for the quick reply, we would love to meet you next week and talk about the plan";
        let mut slips = 0;
        for _ in 0..100 {
            let mut typist = Typist::new(&person, &mut rng);
            let strokes = keystrokes(&mut rng, &person, &mut typist, text, true);
            assert_eq!(typed(&strokes), text);
            let backs = strokes.iter().filter(|stroke| stroke.press == Press::Backspace).count();
            assert!(backs <= 2 * (text.len() / SLIPS_APART), "{backs}");
            slips += usize::from(backs > 0);
            for (at, stroke) in strokes.iter().enumerate() {
                if stroke.press == Press::Backspace && strokes[at - 1].press != Press::Backspace {
                    // The slip noticed a moment before it's taken back.
                    assert!(stroke.gap >= Duration::from_millis(180) + strokes[at - 1].held, "{stroke:?}");
                }
            }
            let mut typist = Typist::new(&person, &mut rng);
            let exact = keystrokes(&mut rng, &person, &mut typist, text, false);
            assert!(exact.iter().all(|stroke| stroke.press != Press::Backspace));
        }
        assert!((10..=80).contains(&slips), "{slips} of 100 fills slipped");
    }

    #[test]
    fn a_neighbour_is_beside_the_key_on_its_row() {
        let mut rng = Rng::seeded(29);
        for _ in 0..50 {
            assert!(["w"].contains(&neighbour(&mut rng, "q").unwrap()));
            assert!(["f", "h"].contains(&neighbour(&mut rng, "g").unwrap()));
            assert!(["n"].contains(&neighbour(&mut rng, "m").unwrap()));
        }
        assert_eq!(neighbour(&mut rng, "1"), None);
        assert_eq!(neighbour(&mut rng, "A"), None);
    }

    #[test]
    fn only_words_someone_writes_read_as_prose() {
        for prose in ["thanks for the quick reply", "best coffee near the station", "We met last week, and it went well."] {
            assert!(reads_as_prose(prose), "{prose}");
        }
        for value in ["ana@example.com", "https://example.com/a b c", "221B Baker Street 4021", "one two", "ACME-42 / 7731 / 88", "SW1A 1AA"] {
            assert!(!reads_as_prose(value), "{value}");
        }
    }

    #[test]
    fn the_wheel_turns_in_whole_notches_near_the_screens_asked_for() {
        let mut rng = Rng::seeded(5);
        for pages in 1..=3u8 {
            let bouts = bouts(&mut rng, Wheel::Notches, 1000.0, pages);
            let notches = bouts.iter().flatten().count();
            assert_eq!(notches, [8, 17, 25][usize::from(pages) - 1]);
            for bout in &bouts {
                assert!((1..=8).contains(&bout.len()), "{bout:?}");
                assert_eq!(bout[0].wait, Duration::ZERO);
                assert!(bout[1..].iter().all(|notch| (Duration::from_millis(25)..=Duration::from_millis(90)).contains(&notch.wait)), "{bout:?}");
                assert!(bout.iter().all(|notch| notch.by == NOTCH), "{bout:?}");
            }
            assert!(bouts[..bouts.len() - 1].iter().all(|bout| bout.len() >= 2), "only the last bout is cut short");
        }
        assert_eq!(bouts(&mut rng, Wheel::Notches, 30.0, 1).concat().len(), 1, "a short screen still turns one notch");
    }

    #[test]
    fn the_hand_moves_the_mouse_a_little_in_about_half_the_bouts() {
        let mut rng = Rng::seeded(31);
        let all: Vec<Vec<Notch>> = (0..300).flat_map(|_| bouts(&mut rng, Wheel::Notches, 1000.0, 3)).filter(|bout| bout.len() >= 2).collect();
        let stirred: Vec<&Vec<Notch>> = all.iter().filter(|bout| bout.iter().any(|notch| notch.nudge.is_some())).collect();
        assert!(stirred.len() * 10 > all.len() * 4 && stirred.len() * 10 < all.len() * 6, "{} of {}", stirred.len(), all.len());
        for bout in stirred {
            assert!(bout[0].nudge.is_none(), "{bout:?}");
            let (x, y) = bout.iter().filter_map(|notch| notch.nudge).fold((0.0, 0.0), |sum, by| (sum.0 + by.0, sum.1 + by.1));
            let path: f64 = bout.iter().filter_map(|notch| notch.nudge).map(|by| by.0.hypot(by.1)).sum();
            assert!(path <= 10.5 && x.hypot(y) > 0.3, "{bout:?}");
        }
    }

    const FIRST_MAC_NOTCH: f64 = 6554.0 / 65536.0 * 40.0;

    fn in_fixed_point(by: f64) -> bool {
        let units = by / 40.0 * 65536.0;
        (units - units.round()).abs() < 1e-6
    }

    #[test]
    fn a_macs_wheel_starts_each_bout_small_and_speeds_up_as_it_spins() {
        let mut rng = Rng::seeded(23);
        let (mut biggest, mut fractional, mut sizes) = (0.0f64, 0, std::collections::BTreeSet::new());
        for pages in [1u8, 2, 3].repeat(100) {
            let far = 900.0 * f64::from(pages);
            let bouts = bouts(&mut rng, Wheel::Accelerated, 900.0, pages);
            let all: Vec<Notch> = bouts.concat();
            let gone: f64 = all.iter().map(|notch| notch.by).sum();
            assert!(gone >= far && gone - all.last().unwrap().by < far, "stops once it reaches {far}: {gone}");
            for bout in &bouts {
                assert!((1..=10).contains(&bout.len()), "{bout:?}");
                assert_eq!((bout[0].wait, bout[0].by, bout[0].nudge), (Duration::ZERO, FIRST_MAC_NOTCH, None), "a bout's first notch is a tenth of a line");
                for pair in bout.windows(2) {
                    let gap = pair[1].wait.as_secs_f64() * 1000.0;
                    assert!((12.0..=250.0).contains(&gap), "{bout:?}");
                    assert!(gap > STEADY_GAP || pair[1].by >= pair[0].by, "a quicker notch speeds it up: {bout:?}");
                    assert!(gap < STEADY_GAP || pair[1].by <= pair[0].by, "a slower one slows it: {bout:?}");
                }
            }
            assert!(bouts[..bouts.len() - 1].iter().all(|bout| bout.len() >= 2), "only the last bout is cut short");
            for notch in &all {
                assert!(in_fixed_point(notch.by) && notch.by < 60.0, "a page counts every notch as one: {notch:?}");
                biggest = biggest.max(notch.by);
                fractional += usize::from(notch.by.fract() != 0.0);
                sizes.insert((notch.by * 100.0).round() as u64);
            }
        }
        assert!(biggest > 45.0, "a quicker spin scrolls farther a notch: {biggest}");
        assert!(sizes.len() > 500 && fractional > 1000, "{} sizes, {fractional} fractional", sizes.len());
    }

    #[test]
    fn the_wheel_slows_as_what_it_brings_into_view_nears() {
        let mut rng = Rng::seeded(29);
        assert_eq!(spin_to(&mut rng, Wheel::Notches, 700.0).len(), 6);
        assert!(spin_to(&mut rng, Wheel::Notches, 50.0).is_empty());
        for far in [80.0, 300.0, 700.0, 2500.0].repeat(50) {
            let notches = spin_to(&mut rng, Wheel::Accelerated, far);
            let gone: f64 = notches.iter().map(|notch| notch.by).sum();
            assert_eq!(notches[0].by, FIRST_MAC_NOTCH);
            assert!(notches.iter().all(|notch| in_fixed_point(notch.by) && notch.by < 60.0 && notch.nudge.is_none()));
            let last = notches.last().unwrap();
            assert!((gone - far).abs() <= last.by.max(far * 0.1), "{far}: {gone} in {notches:?}");
            assert!(notches.len() <= 100, "{far}: {} notches", notches.len());
        }
    }

    #[test]
    fn reading_takes_a_persons_time_up_to_its_cap() {
        let mut rng = Rng::seeded(9);
        let person = Person { typing_wpm: 50.0, reading_wpm: 238.0 };
        let some = reading(&mut rng, &person, 8);
        assert!((Duration::from_millis(2_016 + 500)..=Duration::from_millis(2_018 + 1500)).contains(&some), "{some:?}");
        let slowest = Person { typing_wpm: 50.0, reading_wpm: 175.0 };
        for words in [10, 150, 5000] {
            let capped = reading(&mut rng, &slowest, words);
            assert!(capped <= Duration::from_millis(3_429 + 1500), "a page's worth waits about 5 s at most: {capped:?}");
        }
        assert_eq!(words("Sign up — it's free! 123"), 5);
    }
}
