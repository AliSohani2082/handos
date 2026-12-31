//! Property values: an expression that is evaluated every frame, and the animation towards it.

use handos_model::{
    Id, Num, P2, Point, Rgba, SignalState, Snapshot, item::Easing, signal::NumNode,
    signal::PointNode,
};

use crate::geometry::{mix, place, within};

/// What evaluating needs, and whether anything evaluated will change by itself.
pub(crate) struct Eval<'a> {
    pub signals: &'a mut SignalState,
    pub world: &'a Snapshot,
    pub now_us: u64,
    /// An animation is running (springs and timers report through `signals`).
    pub busy: bool,
}

impl Eval<'_> {
    pub fn num(&mut self, num: &Num) -> Option<f32> {
        self.signals
            .num(num, self.world, self.now_us)
            .filter(|v| v.is_finite())
    }

    pub fn point(&mut self, point: &Point) -> Option<P2> {
        self.signals
            .point(point, self.world, self.now_us)
            .and_then(place)
    }
}

pub(crate) fn seconds(from_us: u64, to_us: u64) -> f32 {
    to_us.saturating_sub(from_us) as f32 * 1e-6
}

/// How far an animation has come from the value it started at.
#[derive(Clone, Copy, Debug)]
struct Tween<T> {
    from: T,
    start_us: u64,
    seconds: f32,
    easing: Easing,
}

impl<T: Copy> Tween<T> {
    /// `None` when there is nothing to animate.
    fn start(from: Option<T>, seconds: f32, easing: Easing, start_us: u64) -> Option<Self> {
        (seconds > 0.0 && seconds.is_finite()).then_some(())?;
        from.map(|from| Self {
            from,
            start_us,
            seconds,
            easing,
        })
    }

    /// The share of the way done, or `None` once it is over.
    fn progress(&self, now_us: u64) -> Option<f32> {
        let t = seconds(self.start_us, now_us) / self.seconds;
        (t < 1.0).then(|| self.easing.at(t))
    }
}

/// Steps `tween` and gives its value on the way to `to`; ends it when it is over.
fn step<T: Copy>(
    tween: &mut Option<Tween<T>>,
    to: T,
    eval: &mut Eval,
    blend: impl Fn(T, T, f32) -> T,
) -> T {
    let Some(running) = tween else { return to };
    if let Some(t) = running.progress(eval.now_us) {
        eval.busy = true;
        blend(running.from, to, t)
    } else {
        *tween = None;
        to
    }
}

#[derive(Clone, Debug)]
pub(crate) struct NumValue {
    to: Num,
    now: f32,
    tween: Option<Tween<f32>>,
}

impl NumValue {
    pub fn new(value: f32) -> Self {
        Self {
            to: Num::constant(value),
            now: value,
            tween: None,
        }
    }

    pub fn now(&self) -> f32 {
        self.now
    }

    pub fn set(&mut self, to: Num) {
        if let Some(value) = to.as_const().filter(|v| v.is_finite()) {
            self.now = value;
        }
        self.to = to;
        self.tween = None;
    }

    pub fn animate(&mut self, to: Num, seconds: f32, easing: Easing, eval: &mut Eval) {
        let from = self.eval(eval);
        self.to = to;
        self.tween = Tween::start(Some(from), seconds, easing, eval.now_us);
        self.eval(eval);
    }

    /// The value now; the last one while the expression has none.
    pub fn eval(&mut self, eval: &mut Eval) -> f32 {
        if let Some(to) = eval.num(&self.to) {
            // Even two finite endpoints may be more than f32::MAX apart.
            self.now = step(&mut self.tween, to, eval, |a, b, t| {
                if a.signum() != b.signum() {
                    a * (1.0 - t) + b * t
                } else {
                    a + (b - a) * t
                }
            });
        }
        self.now
    }

    /// Stops following anything: the value stays what it is.
    pub fn freeze(&mut self) {
        self.set(Num::constant(self.now));
    }
}

/// A colour, or none: the same colour, fully transparent, so that it can fade in and out.
#[derive(Clone, Debug)]
pub(crate) struct ColorValue {
    to: Rgba,
    now: Rgba,
    tween: Option<Tween<Rgba>>,
}

impl ColorValue {
    pub fn new(color: Option<Rgba>) -> Self {
        let mut value = Self {
            to: [0.0; 4],
            now: [0.0; 4],
            tween: None,
        };
        value.set(color);
        value
    }

    pub fn now(&self) -> Rgba {
        self.now
    }

    pub fn set(&mut self, color: Option<Rgba>) {
        self.to = self.target(color);
        self.now = self.to;
        self.tween = None;
    }

    pub fn animate(&mut self, color: Option<Rgba>, seconds: f32, easing: Easing, eval: &mut Eval) {
        let to = self.target(color);
        let mut from = self.eval(eval);
        if from[3] <= 0.0 {
            // Appears in its own colour instead of coming out of black.
            from = [to[0], to[1], to[2], 0.0];
        }
        self.to = to;
        self.tween = Tween::start(Some(from), seconds, easing, eval.now_us);
        self.eval(eval);
    }

    pub fn eval(&mut self, eval: &mut Eval) -> Rgba {
        self.now = step(&mut self.tween, self.to, eval, blend);
        self.now
    }

    fn target(&self, color: Option<Rgba>) -> Rgba {
        match color {
            Some(color) => drawable(color),
            None => [self.now[0], self.now[1], self.now[2], 0.0],
        }
    }
}

/// The colour with every channel in 0..=1.
pub(crate) fn drawable(color: Rgba) -> Rgba {
    color.map(|channel| within(channel, 0.0, 1.0))
}

pub(crate) fn blend(a: Rgba, b: Rgba, t: f32) -> Rgba {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// What an item is anchored to.
#[derive(Clone, Debug, Default)]
pub(crate) struct Anchor {
    to: Option<Point>,
    /// The last position it had.
    now: Option<P2>,
    tween: Option<Tween<P2>>,
}

impl Anchor {
    pub fn point(&self) -> Option<&Point> {
        self.to.as_ref()
    }

    pub fn now(&self) -> Option<P2> {
        self.now
    }

    pub fn set(&mut self, to: Point) {
        self.to = Some(to);
        self.tween = None;
    }

    pub fn animate(&mut self, to: Point, seconds: f32, easing: Easing, eval: &mut Eval) {
        let from = self.eval(eval).or(self.now);
        self.to = Some(to);
        self.tween = Tween::start(from, seconds, easing, eval.now_us);
        self.eval(eval);
    }

    /// `None` while it does not exist: its hand is gone.
    pub fn eval(&mut self, eval: &mut Eval) -> Option<P2> {
        let to = eval.point(self.to.as_ref()?)?;
        self.now = Some(step(&mut self.tween, to, eval, mix));
        self.now
    }
}

/// Item positions read by an expression, including a point hidden inside a number.
pub(crate) fn point_sources(p: &Point, visit: &mut impl FnMut(Id)) {
    match p.node() {
        PointNode::Item(id) => visit(*id),
        PointNode::Lerp(a, b, t) => {
            point_sources(a, visit);
            point_sources(b, visit);
            num_sources(t, visit);
        }
        PointNode::Offset(of, by) => {
            point_sources(of, visit);
            for n in by {
                num_sources(n, visit);
            }
        }
        PointNode::Smooth { of, .. } => point_sources(of, visit),
        _ => {}
    }
}

fn num_sources(n: &Num, visit: &mut impl FnMut(Id)) {
    match n.node() {
        NumNode::Distance(a, b) | NumNode::Angle(a, b) => {
            point_sources(a, visit);
            point_sources(b, visit);
        }
        NumNode::Axis(p, _) => point_sources(p, visit),
        NumNode::Scale(of, _)
        | NumNode::Remap(of, _)
        | NumNode::Clamp(of, ..)
        | NumNode::Spring { of, .. } => num_sources(of, visit),
        _ => {}
    }
}

impl NumValue {
    pub fn sources(&self, visit: &mut impl FnMut(Id)) {
        num_sources(&self.to, visit);
    }
}

/// Whether a point can never move by itself, however it is written.
pub(crate) fn is_fixed(point: &Point) -> bool {
    match point.node() {
        PointNode::Fixed(_) | PointNode::Output { .. } => true,
        PointNode::Offset(of, [x, y]) => {
            is_fixed(of) && x.as_const().is_some() && y.as_const().is_some()
        }
        PointNode::Smooth { of, .. } => is_fixed(of),
        PointNode::Lerp(a, b, t) => {
            is_fixed(a) && is_fixed(b) && matches!(t.node(), NumNode::Const(_))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use handos_model::{Role, signal::Cell};

    use super::*;

    fn at<T>(now_us: u64, run: impl FnOnce(&mut Eval) -> T) -> T {
        run(&mut Eval {
            signals: &mut SignalState::default(),
            world: &Snapshot::default(),
            now_us,
            busy: false,
        })
    }

    #[test]
    fn an_animation_runs_from_the_current_value_to_a_target_that_may_move() {
        let mut value = NumValue::new(10.0);
        let cell = Cell::new(20.0);
        let target = Num::new(NumNode::Cell(cell.clone()));
        at(0, |e| value.animate(target, 1.0, Easing::Linear, e));
        assert_eq!(value.now(), 10.0);
        assert_eq!(at(500_000, |e| value.eval(e)), 15.0);
        cell.set(110.0);
        assert_eq!(at(500_000, |e| value.eval(e)), 60.0);
        assert_eq!(at(1_000_000, |e| value.eval(e)), 110.0);
        // An animation that starts in the middle of another one does not jump back.
        at(1_000_000, |e| {
            value.animate(0.0.into(), 1.0, Easing::Linear, e)
        });
        at(1_500_000, |e| {
            value.animate(0.0.into(), 1.0, Easing::Linear, e)
        });
        assert_eq!(value.now(), 55.0);
    }

    #[test]
    fn setting_ends_an_animation_and_no_duration_means_at_once() {
        let mut value = NumValue::new(0.0);
        at(0, |e| value.animate(8.0.into(), 1.0, Easing::Out, e));
        value.set(3.0.into());
        assert_eq!(at(100_000, |e| value.eval(e)), 3.0);
        for seconds in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            at(0, |e| value.animate(5.0.into(), seconds, Easing::Out, e));
            assert_eq!(value.now(), 5.0, "{seconds}");
            value.set(3.0.into());
        }
    }

    #[test]
    fn a_value_that_does_not_exist_or_is_not_a_number_keeps_the_last_one() {
        let mut value = NumValue::new(4.0);
        value.set(Num::new(NumNode::Roll(Role::Left)));
        assert_eq!(at(0, |e| value.eval(e)), 4.0);
        value.set(f32::NAN.into());
        assert_eq!(at(0, |e| value.eval(e)), 4.0);
    }

    #[test]
    fn a_colour_fades_in_from_itself_and_out_to_itself() {
        let red = [1.0, 0.0, 0.0, 1.0];
        let mut value = ColorValue::new(None);
        at(0, |e| value.animate(Some(red), 1.0, Easing::Linear, e));
        assert_eq!(at(500_000, |e| value.eval(e)), [1.0, 0.0, 0.0, 0.5]);
        value.set(Some(red));
        value.set(None);
        assert_eq!(value.now(), [1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn points_that_never_move_are_fixed() {
        let fixed = Point::fixed([1.0, 2.0]);
        let palm = Point::new(PointNode::Palm(Role::Left));
        assert!(is_fixed(
            &fixed.offset([1.0.into(), 2.0.into()]).smooth(0.1)
        ));
        assert!(is_fixed(&Point::lerp(&fixed, &fixed, 0.5.into())));
        assert!(!is_fixed(&palm));
        assert!(!is_fixed(&Point::lerp(&fixed, &palm, 0.5.into())));
        let level = Num::new(NumNode::Cell(Cell::new(1.0)));
        assert!(!is_fixed(&fixed.offset([level, 0.0.into()])));
    }
}
