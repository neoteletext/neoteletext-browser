//! Host-run animation (script-api.md section 3.9): the timing rounded to
//! ticks, the easing words of CSS Easing Functions Level 1, the keyframe
//! offsets Web Animations computes, the blends, and the one-writer rule.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, clippy::float_cmp, reason = "tests")]

use super::*;

fn parsed(text: &str) -> Value {
    json::parse("test", text.as_bytes()).unwrap()
}

fn timing(text: &str) -> Result<Timing, Reply> {
    Timing::read(&parsed(text), &Path::root("test"))
}

fn easing(word: &str) -> Result<Easing, Reply> {
    Easing::read(&Value::Text(word.to_owned()), &Path::root("test"))
}

/// One property's keyframes as `tracks` reads them: (offset, value).
fn keyframes(given: &[(Option<f64>, f64)]) -> Vec<Keyframe> {
    given.iter().map(|(offset, value)| Keyframe { offset: *offset, easing: Easing::Linear, values: vec![(Property::X, [*value, 0.0, 0.0])] }).collect()
}

fn offsets(track: &Track) -> Vec<f64> {
    track.points.iter().map(|point| point.offset).collect()
}

/// Milliseconds are whole ticks of the 60-tick clock, at least one; the
/// defaults are section 3.9's; Infinity, which JSON writes null, repeats.
#[test]
fn timing_is_rounded_to_ticks() {
    let one = timing(r#"{ "duration": 1000, "delay": 250 }"#).unwrap();
    assert_eq!((one.duration, one.delay, one.iterations, one.alternate, &one.easing), (60, 15, Some(1.0), false, &Easing::Linear));
    assert_eq!(timing(r#"{ "duration": 1 }"#).unwrap().duration, 1, "at least one tick");
    assert_eq!(timing(r#"{ "duration": 100, "iterations": null }"#).unwrap().iterations, None);
    assert!(timing(r#"{ "duration": 100, "direction": "alternate" }"#).unwrap().alternate);
    // The longest duration in milliseconds, MAX_TIMER_TICKS' ticks
    // (2^31 - 1 milliseconds taken up to whole ticks, REQ-7743 item 4),
    // is taken; one millisecond more is refused.
    let longest = MAX_ANIMATION_TICKS * 1_000 / TICKS_PER_SECOND;
    assert_eq!(timing(&format!(r#"{{ "duration": {longest} }}"#)).unwrap().duration, MAX_ANIMATION_TICKS);
    let past = format!(r#"{{ "duration": {} }}"#, longest + 1);
    for refused in [
        r#"{ "duration": 0 }"#,
        r#"{ "duration": -5 }"#,
        r#"{ "duration": 100, "iterations": 0 }"#,
        r#"{ "duration": 100, "delay": -1 }"#,
        &past,
        r#"{ "duration": 100, "direction": "reverse" }"#,
        r#"{ "duration": 100, "fill": "forwards" }"#,
        r#"{ "delay": 100 }"#,
    ] {
        assert!(timing(refused).is_err(), "{refused}");
    }
}

/// The easing words (CSS Easing Functions Level 1): linear is the
/// identity, steps(n) jumps at the end of each step, and the Bézier
/// curves run from 0 to 1 through their table.
#[test]
fn easing_words() {
    assert_eq!(easing("linear").unwrap().apply(0.3), 0.3);
    let steps = easing("steps(4)").unwrap();
    assert_eq!([0.0, 0.24, 0.25, 0.99, 1.0].map(|at| steps.apply(at)), [0.0, 0.0, 0.25, 0.75, 1.0]);
    for word in ["ease", "ease-in", "ease-out", "ease-in-out", "cubic-bezier(0.1, 0.7, 1.0, 0.1)"] {
        let curve = easing(word).unwrap();
        assert!(curve.apply(0.0).abs() < 1e-4 && (curve.apply(1.0) - 1.0).abs() < 1e-4, "{word}");
    }
    // ease-in starts slowly, ease-out quickly.
    assert!(easing("ease-in").unwrap().apply(0.25) < 0.25 && easing("ease-out").unwrap().apply(0.25) > 0.25);
    // ease-in-out is symmetric: half way is half way, within a Q15 step.
    assert!((easing("ease-in-out").unwrap().apply(0.5) - 0.5).abs() < 1e-3);
    for refused in ["bounce", "steps(0)", "steps(-1)", "steps(x)", "cubic-bezier(1.5, 0, 0, 1)", "cubic-bezier(0, 0, 1)", "cubic-bezier(a, 0, 0, 1)"] {
        assert!(easing(refused).is_err(), "{refused}");
    }
}

/// Section 3.9: progress is directed, eased, held through the delay and
/// after the end, and alternate runs each odd iteration backwards.
#[test]
fn progress_through_iterations() {
    let twice = timing(r#"{ "duration": 100, "delay": 50, "iterations": 2, "direction": "alternate" }"#).unwrap();
    // 6 ticks an iteration after 3 ticks of delay.
    assert_eq!(twice.progress(2), None, "no effect during the delay");
    assert_eq!(twice.progress(3), Some((0.0, false)));
    assert_eq!(twice.progress(6), Some((0.5, false)));
    assert_eq!(twice.progress(9), Some((1.0, false)), "the second iteration begins at its end");
    assert_eq!(twice.progress(12), Some((0.5, false)));
    assert_eq!(twice.progress(15), Some((0.0, true)), "ended where the second iteration ends");
    let half = timing(r#"{ "duration": 100, "iterations": 1.5 }"#).unwrap();
    assert_eq!(half.progress(9), Some((0.5, true)), "a part iteration ends part-way");
    let forever = timing(r#"{ "duration": 100, "iterations": null }"#).unwrap();
    assert_eq!(forever.progress(6_000_000), Some((0.0, false)));
}

/// Web Animations Level 1, section 5.3.1: offsets left out are 0 for the
/// first, 1 for the last, and spread evenly between those given; offsets
/// that fall are refused; a property with no keyframe at 0 or 1 takes
/// the thing's own value there, a colour its nearest keyframe's.
#[test]
fn keyframe_offsets_and_own_values() {
    let path = Path::root("test");
    let spread = tracks(keyframes(&[(None, 1.0), (None, 2.0), (Some(0.8), 3.0), (None, 4.0), (None, 5.0)]), &path, |_| Blend::Linear, |_| None).unwrap();
    let computed = offsets(&spread[0].1);
    assert_eq!(computed.len(), 5);
    for (got, want) in computed.iter().zip([0.0, 0.4, 0.8, 0.9, 1.0]) {
        assert!((got - want).abs() < 1e-12, "{computed:?}");
    }
    assert!(tracks(keyframes(&[(Some(0.6), 1.0), (Some(0.4), 2.0)]), &path, |_| Blend::Linear, |_| None).is_err());
    assert!(tracks(Vec::new(), &path, |_| Blend::Linear, |_| None).is_err());
    // One keyframe is the end value: the thing's own value is the start.
    let one = tracks(keyframes(&[(None, 60.0)]), &path, |_| Blend::Linear, |_| Some([10.0, 0.0, 0.0])).unwrap();
    assert_eq!(one[0].1.points.iter().map(|point| (point.offset, point.value[0])).collect::<Vec<_>>(), vec![(0.0, 10.0), (1.0, 60.0)]);
    assert_eq!(one[0].1.at(0.5)[0], 35.0);
    // With no own value, the nearest keyframe's stands.
    let held = tracks(keyframes(&[(Some(0.5), 7.0)]), &path, |_| Blend::Linear, |_| None).unwrap();
    assert_eq!([0.0, 0.5, 1.0].map(|at| held[0].1.at(at)[0]), [7.0; 3]);
}

/// The blends: a frame rounds, `shown` switches half way through its
/// interval, and a hue goes the shorter way round the circle.
#[test]
fn blends() {
    let track = |blend: Blend, from: [f64; 3], to: [f64; 3]| Track {
        blend,
        points: vec![Point { offset: 0.0, value: from, easing: Easing::Linear }, Point { offset: 1.0, value: to, easing: Easing::Linear }],
    };
    assert_eq!(track(Blend::Whole, [0.0; 3], [3.0, 0.0, 0.0]).at(0.4)[0], 1.0);
    let shown = track(Blend::Discrete, [0.0; 3], [1.0, 0.0, 0.0]);
    assert_eq!([shown.at(0.49)[0], shown.at(0.5)[0]], [0.0, 1.0]);
    let hue = track(Blend::Hue, [350.0, 20.0, 40.0], [10.0, 60.0, 80.0]);
    assert_eq!(hue.at(0.5), [0.0, 40.0, 60.0]);
    assert_eq!(hue.at(0.25), [355.0, 30.0, 50.0]);
    // An easing given on a keyframe eases its own interval only.
    let eased = Track {
        blend: Blend::Linear,
        points: vec![
            Point { offset: 0.0, value: [0.0; 3], easing: easing("steps(2)").unwrap() },
            Point { offset: 0.5, value: [10.0, 0.0, 0.0], easing: Easing::Linear },
            Point { offset: 1.0, value: [20.0, 0.0, 0.0], easing: Easing::Linear },
        ],
    };
    assert_eq!([0.2, 0.3, 0.75].map(|at| eased.at(at)[0]), [0.0, 5.0, 15.0]);
}

/// One writer a property (section 3.9): a later animation of a property
/// of the same thing ends the earlier one, not completed; one of other
/// properties, or of another thing, leaves it running. `cancel` ends one
/// of the context's own, and the ends wait to be told in order.
#[test]
fn one_writer_and_cancel() {
    let path = Path::root("test");
    let x = || tracks(keyframes(&[(None, 1.0)]), &path, |_| Blend::Linear, |_| None).unwrap();
    let shown = || vec![(Property::Shown, tracks(keyframes(&[(None, 1.0)]), &path, |_| Blend::Discrete, |_| None).unwrap().remove(0).1)];
    let thing = |number| Subject::RegisDrawing { id: Box::from("a"), number };
    let quick = timing(r#"{ "duration": 100 }"#).unwrap();
    let mut animations = Animations::default();
    let first = animations.start(ContextId::Page, thing(1), quick.clone(), x(), 0);
    let other = animations.start(ContextId::Page, thing(2), quick.clone(), x(), 0);
    let visibility = animations.start(ContextId::Page, thing(1), quick.clone(), shown(), 0);
    assert_eq!(animations.take_ended(ContextId::Page), Vec::new());
    let second = animations.start(ContextId::Page, thing(1), quick.clone(), x(), 0);
    assert_eq!(animations.take_ended(ContextId::Page), vec![Ended { context: ContextId::Page, id: first, completed: false }]);
    assert_eq!(animations.running.iter().map(|running| running.id).collect::<Vec<_>>(), vec![other, visibility, second]);
    // Another context's cancel names nothing of this one's.
    animations.cancel(ContextId::Channel, second);
    assert_eq!(animations.running.len(), 3);
    animations.cancel(ContextId::Page, second);
    animations.cancel(ContextId::Page, second);
    assert_eq!(animations.take_ended(ContextId::Page), vec![Ended { context: ContextId::Page, id: second, completed: false }]);
    // A context that closes takes its animations and its untold ends.
    animations.replaced(&thing(2), Property::X);
    animations.drop_context(ContextId::Page);
    assert!(animations.running.is_empty() && animations.take_ended(ContextId::Page).is_empty());
}

/// The tick a context next needs a step at: the start of a delayed
/// animation, the next tick while one runs or an end waits to be told.
#[test]
fn next_due() {
    let path = Path::root("test");
    let x = tracks(keyframes(&[(None, 1.0)]), &path, |_| Blend::Linear, |_| None).unwrap();
    let mut animations = Animations::default();
    assert_eq!(animations.next_due(ContextId::Page, 10), None);
    animations.start(ContextId::Page, Subject::RegisLocation(1), timing(r#"{ "duration": 100, "delay": 1000 }"#).unwrap(), x, 10);
    assert_eq!(animations.next_due(ContextId::Page, 10), Some(70));
    assert_eq!(animations.next_due(ContextId::Page, 70), Some(71));
    assert_eq!(animations.next_due(ContextId::Channel, 10), None);
    animations.end(0, true);
    assert_eq!(animations.next_due(ContextId::Page, 80), Some(81), "the end is still to be told");
}
