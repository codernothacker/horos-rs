//! From inputs and frames to numbers. All times are in milliseconds after the start.

use serde::Serialize;

/// Something that the user did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Input {
    /// When it was to happen. A program that is busy then takes it later, and that counts.
    pub due: f64,
    /// It asked for another picture. The first steps of a drag and those after the last image
    /// do not.
    pub counts: bool,
}

/// A frame of the window.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Frame {
    /// When the work on it began.
    pub began: f64,
    /// When the adapter had finished it.
    pub done: f64,
    /// It shows the result of so many of the inputs.
    pub holds: usize,
    /// Something in it is not as in the frame before.
    pub new: bool,
    /// The number of the image, for series that play.
    pub image: usize,
    /// Pixels of the screen for each one that was computed, in one direction. 1 is all of them.
    pub step: f64,
    /// Distance between the samples through the volume, 1 as in the final picture.
    pub gap: f64,
    /// Values beside a drawing are not there yet.
    pub waits: bool,
    /// The longest pieces of work since the frame before, as in `flow.json`.
    pub parts: Vec<(&'static str, f64)>,
}

/// One time that something was done.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Repeat {
    /// Between two new pictures, from the first one after an input to the one with the last.
    pub present_ms: Vec<f64>,
    /// From each input to the first picture that contains it.
    pub latency_ms: Vec<f64>,
    /// Inputs that no picture showed before the next one came.
    pub left_out: usize,
    /// From the last input to the last new picture.
    pub settle_ms: Option<f64>,
    pub quality: Quality,
    pub inputs: usize,
    /// Inputs that did not ask for another picture.
    pub without_effect: usize,
    pub new_pictures: usize,
    /// All frames of the window, also those that showed nothing new.
    pub frames: usize,
}

/// See [`Frame::step`].
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Quality {
    /// Median, and the coarsest one, of the pictures during the movement.
    pub moving_step: f64,
    pub coarsest_step: f64,
    pub final_step: f64,
    /// The same for the distance between samples.
    pub moving_gap: f64,
    pub final_gap: f64,
    /// Pictures that waited for a value beside a drawing.
    pub without_values: usize,
}

pub fn evaluate(inputs: &[Input], frames: &[Frame]) -> Repeat {
    let counting: Vec<usize> = (0..inputs.len()).filter(|i| inputs[*i].counts).collect();
    let mut repeat = Repeat {
        inputs: inputs.len(),
        without_effect: inputs.len() - counting.len(),
        new_pictures: frames.iter().filter(|f| f.new).count(),
        frames: frames.len(),
        ..Default::default()
    };
    // The newest of the counting inputs that a frame shows.
    let newest = |f: &Frame| counting.iter().rev().find(|i| **i < f.holds).copied();
    let mut shown = vec![false; inputs.len()];
    for i in frames.iter().filter_map(newest) {
        shown[i] = true;
    }
    for i in &counting {
        let first = frames.iter().find(|f| f.holds > *i);
        repeat
            .latency_ms
            .extend(first.map(|f| f.done - inputs[*i].due));
        repeat.left_out += usize::from(!shown[*i]);
    }
    let last = counting.last().copied();
    let from = frames.iter().position(|f| newest(f).is_some());
    let to = last.and_then(|last| frames.iter().position(|f| f.holds > last));
    if let (Some(from), Some(to), Some(last)) = (from, to, last) {
        let moving = &frames[from..=to];
        repeat.present_ms = between(moving);
        repeat.quality = quality(moving, frames);
        let end = frames[to..].iter().rev().find(|f| f.new);
        let end = end.unwrap_or(&frames[to]);
        repeat.settle_ms = Some(end.done - inputs[last].due);
    }
    repeat
}

/// Of a series of `count` images that plays without inputs. `wanted` are its images in a second.
pub fn evaluate_playing(frames: &[Frame], count: usize) -> Repeat {
    let new: Vec<&Frame> = frames.iter().filter(|f| f.new).collect();
    let skipped = |w: &[&Frame]| (w[1].image + count - w[0].image).saturating_sub(1) % count;
    Repeat {
        present_ms: between(frames),
        left_out: new.windows(2).map(skipped).sum(),
        quality: quality(frames, frames),
        new_pictures: new.len(),
        frames: frames.len(),
        ..Default::default()
    }
}

fn between(frames: &[Frame]) -> Vec<f64> {
    let times: Vec<f64> = frames.iter().filter(|f| f.new).map(|f| f.done).collect();
    times.windows(2).map(|w| w[1] - w[0]).collect()
}

fn quality(moving: &[Frame], all: &[Frame]) -> Quality {
    let new = moving.iter().filter(|f| f.new);
    let sorted = |of: fn(&Frame) -> f64| {
        let mut all: Vec<f64> = new.clone().map(of).collect();
        all.sort_by(f64::total_cmp);
        all
    };
    let (steps, gaps) = (sorted(|f| f.step), sorted(|f| f.gap));
    Quality {
        moving_step: steps.get(steps.len() / 2).copied().unwrap_or(1.0),
        coarsest_step: steps.last().copied().unwrap_or(1.0),
        final_step: all.last().map_or(1.0, |f| f.step),
        moving_gap: gaps.get(gaps.len() / 2).copied().unwrap_or(1.0),
        final_gap: all.last().map_or(1.0, |f| f.gap),
        without_values: new.filter(|f| f.waits).count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(count: usize) -> Vec<Input> {
        let input = |i| Input {
            due: 10.0 * i as f64,
            counts: true,
        };
        (0..count).map(input).collect()
    }

    fn frame(done: f64, holds: usize) -> Frame {
        Frame {
            began: done - 2.0,
            done,
            holds,
            new: true,
            step: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn a_picture_for_every_input() {
        let frames: Vec<_> = (0..5)
            .map(|i| frame(10.0 * f64::from(i) + 4.0, i as usize + 1))
            .collect();
        let r = evaluate(&inputs(5), &frames);
        assert_eq!(r.latency_ms, [4.0; 5]);
        assert_eq!(r.present_ms, [10.0; 4]);
        assert_eq!((r.left_out, r.settle_ms), (0, Some(4.0)));
    }

    #[test]
    fn a_slow_frame_leaves_inputs_out() {
        // The second one takes 25 ms, so that the third and the fourth input wait.
        let frames = [
            frame(4.0, 1),
            frame(35.0, 2),
            frame(39.0, 4),
            frame(44.0, 5),
        ];
        let r = evaluate(&inputs(5), &frames);
        assert_eq!(r.latency_ms, [4.0, 25.0, 19.0, 9.0, 4.0]);
        assert_eq!(r.present_ms, [31.0, 4.0, 5.0]);
        assert_eq!(r.left_out, 1);
    }

    #[test]
    fn frames_with_the_same_picture_do_not_count() {
        let same = |done, holds| Frame {
            new: false,
            ..frame(done, holds)
        };
        let frames = [
            same(1.0, 0),
            frame(4.0, 1),
            same(6.0, 1),
            frame(14.0, 2),
            same(20.0, 2),
        ];
        let r = evaluate(&inputs(2), &frames);
        assert_eq!((r.present_ms, r.new_pictures), (vec![10.0], 2));
        assert_eq!(r.frames, 5);
        assert_eq!(r.settle_ms, Some(4.0));
    }

    #[test]
    fn the_full_picture_belongs_to_the_end() {
        let coarse = |done, holds| Frame {
            step: 3.0,
            ..frame(done, holds)
        };
        let frames = [coarse(4.0, 1), coarse(14.0, 2), frame(200.0, 2)];
        let r = evaluate(&inputs(2), &frames);
        assert_eq!((r.present_ms, r.settle_ms), (vec![10.0], Some(190.0)));
        let q = r.quality;
        assert_eq!((q.moving_step, q.final_step), (3.0, 1.0));
    }

    #[test]
    fn inputs_without_effect_are_no_delay() {
        let mut inputs = inputs(3);
        inputs[0].counts = false;
        let frames = [frame(12.0, 2), frame(22.0, 3)];
        let r = evaluate(&inputs, &frames);
        assert_eq!((r.latency_ms, r.without_effect), (vec![2.0, 2.0], 1));
        assert_eq!(r.left_out, 0);
        // Nothing was shown at all.
        let r = evaluate(&inputs, &[]);
        assert_eq!((r.left_out, r.latency_ms.len(), r.settle_ms), (2, 0, None));
    }

    #[test]
    fn images_that_were_skipped() {
        let image = |done, image| Frame {
            image,
            ..frame(done, 0)
        };
        let frames = [image(0.0, 3), image(33.0, 4), image(100.0, 1)];
        // After 4 of 5 come 0 and 1.
        let r = evaluate_playing(&frames, 5);
        assert_eq!((r.left_out, r.present_ms), (1, vec![33.0, 67.0]));
    }
}
