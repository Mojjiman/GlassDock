//! Animations that DWM runs by itself, from wherever the visual is now.

use crate::scene::at;
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::TimeSpan;
use windows::UI::Composition::*;
use windows::core::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Ease {
    /// Fast, then slow.
    Out,
    In,
}

fn span(ms: u32) -> TimeSpan {
    TimeSpan {
        Duration: ms as i64 * 10_000,
    }
}

/// The cubic curves.
fn easing(compositor: &Compositor, ease: Ease) -> Result<CubicBezierEasingFunction> {
    let (a, b) = match ease {
        Ease::Out => ((0.215, 0.61), (0.355, 1.0)),
        Ease::In => ((0.55, 0.055), (0.675, 0.19)),
    };
    let point = |(x, y)| Vector2 { X: x, Y: y };
    compositor.CreateCubicBezierEasingFunction(point(a), point(b))
}

/// Changes the opacity evenly; at once when `ms` is 0.
pub fn fade(visual: &impl Interface, to: f32, ms: u32) -> Result<()> {
    let visual: Visual = visual.cast()?;
    let property = h!("Opacity");
    if ms == 0 {
        visual.StopAnimation(property)?;
        return visual.SetOpacity(to);
    }
    let compositor = visual.Compositor()?;
    let animation = compositor.CreateScalarKeyFrameAnimation()?;
    let linear = compositor.CreateLinearEasingFunction()?;
    animation.InsertKeyFrameWithEasingFunction(1.0, to, &linear)?;
    animation.SetDuration(span(ms))?;
    visual.StartAnimation(property, &animation)
}

fn vector(
    visual: &impl Interface,
    property: &HSTRING,
    to: Vector3,
    ms: u32,
    ease: Ease,
) -> Result<()> {
    let visual: Visual = visual.cast()?;
    let compositor = visual.Compositor()?;
    let animation = compositor.CreateVector3KeyFrameAnimation()?;
    animation.InsertKeyFrameWithEasingFunction(1.0, to, &easing(&compositor, ease)?)?;
    animation.SetDuration(span(ms.max(1)))?;
    visual.StartAnimation(property, &animation)
}

pub fn slide(visual: &impl Interface, to: Vector3, ms: u32, ease: Ease) -> Result<()> {
    vector(visual, h!("Offset"), to, ms, ease)
}

pub fn grow(visual: &impl Interface, to: f32, ms: u32) -> Result<()> {
    let to = Vector3 {
        X: to,
        Y: to,
        Z: 1.0,
    };
    vector(visual, h!("Scale"), to, ms, Ease::Out)
}

/// From this stretched or squeezed shape to its own.
pub fn stretch(visual: &impl Interface, from: (f32, f32), ms: u32) -> Result<()> {
    let visual: Visual = visual.cast()?;
    let compositor = visual.Compositor()?;
    let animation = compositor.CreateVector3KeyFrameAnimation()?;
    let shape = |(x, y)| Vector3 { X: x, Y: y, Z: 1.0 };
    animation.InsertKeyFrame(0.0, shape(from))?;
    let ease = easing(&compositor, Ease::Out)?;
    animation.InsertKeyFrameWithEasingFunction(1.0, shape((1.0, 1.0)), &ease)?;
    animation.SetDuration(span(ms))?;
    visual.StartAnimation(h!("Scale"), &animation)
}

/// Puts the visual there, ending any slide.
pub fn place(visual: &impl Interface, to: Vector3) -> Result<()> {
    let visual: Visual = visual.cast()?;
    visual.StopAnimation(h!("Offset"))?;
    visual.SetOffset(to)
}

/// To `top` and back for as long as it is not stopped, with a small second hop and a rest.
pub fn bounce(visual: &impl Interface, top: Vector3, ms: u32) -> Result<()> {
    let visual: Visual = visual.cast()?;
    let compositor = visual.Compositor()?;
    let up = easing(&compositor, Ease::Out)?;
    let down = easing(&compositor, Ease::In)?;
    let animation = compositor.CreateVector3KeyFrameAnimation()?;
    let part = |share: f32| at(top.X * share, top.Y * share);
    animation.InsertKeyFrame(0.0, part(0.0))?;
    animation.InsertKeyFrameWithEasingFunction(0.25, part(1.0), &up)?;
    animation.InsertKeyFrameWithEasingFunction(0.36, part(0.0), &down)?;
    animation.InsertKeyFrameWithEasingFunction(0.43, part(0.25), &up)?;
    animation.InsertKeyFrameWithEasingFunction(0.5, part(0.0), &down)?;
    animation.InsertKeyFrame(1.0, part(0.0))?;
    animation.SetDuration(span(ms))?;
    animation.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
    visual.StartAnimation(h!("Offset"), &animation)
}
