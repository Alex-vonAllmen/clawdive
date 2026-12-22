//! The pointer: a model whose one job is to say where something is on a
//! screenshot.
//!
//! The model that works the screen has two jobs at once: to decide what to
//! do next, and to say where on the picture to do it. Models differ a lot
//! in the second. Some reason well and click beside the button; small ones
//! made for pointing hit the button and cannot plan. With a pointer under
//! `[models.pointer]`, the first model names what it wants, "the Send
//! button", and the pointer turns that into a position on the same
//! screenshot.
//!
//! The pointer is sent the screenshot the screen model was sent, with the
//! same parts blanked, and one short description. It is sent nothing else:
//! not the task, not the conversation. Its answer is a position and is
//! treated as one: the action then passes the same gate and checks as an
//! action with a position from the screen model.
//!
//! What it costs is a call per target, which a small model answers fast.
//! What it cannot do is know better than the description: asked for "the
//! Send button" on a screen with two, it picks one.

use crate::llm::{pricing::CallUsage, Image, Model, Part, Request, Turn};
use clawdive_core::action::ModelPoint;
use clawdive_core::geometry::{CoordSpace, Size};
use std::time::{Duration, Instant};

/// The longest description passed on, in characters.
pub const MAX_TARGET: usize = 300;

/// What the pointer is told.
pub fn instructions(space: CoordSpace, image: Size) -> String {
    let positions = match space {
        CoordSpace::ImagePixels => format!(
            "x and y are in pixels of the screenshot, which is {} wide and {} high, counted from its top \
             left corner.",
            image.w, image.h
        ),
        CoordSpace::Normalized1000 => "x and y are on a grid that runs from 0 to 1000 across the screenshot \
                                       and from 0 to 1000 down it, counted from its top left corner."
            .to_string(),
    };
    format!(
        "You are shown a screenshot of a Mac and a description of one thing on it: a button, a link, a \
         field, a menu item, a place in a document. Say where to click to hit it: the middle of the thing \
         itself.\n\nReply with one JSON object and nothing else: {{\"x\": 123, \"y\": 456}}. {positions}\n\nIf \
         the thing is not on the screenshot, reply {{\"found\": false}}. Do not guess a place for something \
         you cannot see. Black rectangles cover what is kept private; nothing under them can be pointed at."
    )
}

/// A point in a reply: a JSON object with `x` and `y`, or, from a model
/// with a format of its own, the first two numbers in the text. `None` if
/// the reply says the thing is not there, or holds no two numbers.
pub fn point_in(reply: &str) -> Option<(f64, f64)> {
    let reply = reply.trim();
    // The object, wherever it stands in the reply.
    if let (Some(start), Some(end)) = (reply.find('{'), reply.rfind('}')) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&reply[start..=end]) {
            if value.get("found").and_then(serde_json::Value::as_bool) == Some(false) {
                return None;
            }
            let number = |key: &str| {
                value.get(key).and_then(|n| n.as_f64().or_else(|| n.as_str()?.trim().parse().ok()))
            };
            if let (Some(x), Some(y)) = (number("x"), number("y")) {
                return Some((x, y));
            }
        }
    }
    if reply.to_lowercase().contains("\"found\": false") || reply.to_lowercase().contains("not found") {
        return None;
    }
    // Another format: `(412, 87)`, `<point>412 87</point>`, `x=412 y=87`.
    let mut numbers = Vec::new();
    let mut current = String::new();
    for character in reply.chars().chain(std::iter::once(' ')) {
        if character.is_ascii_digit() || (character == '.' && !current.is_empty() && !current.contains('.')) {
            current.push(character);
        } else if !current.is_empty() {
            if let Ok(number) = current.trim_end_matches('.').parse::<f64>() {
                numbers.push(number);
            }
            current.clear();
        }
    }
    match numbers.as_slice() {
        [x, y, ..] => Some((*x, *y)),
        _ => None,
    }
}

/// Whether a point is on the picture, in the system it is given in.
fn is_on(space: CoordSpace, (x, y): (f64, f64), image: Size) -> bool {
    let (across, down) = match space {
        CoordSpace::ImagePixels => (f64::from(image.w), f64::from(image.h)),
        CoordSpace::Normalized1000 => (1000.0, 1000.0),
    };
    x.is_finite() && y.is_finite() && (0.0..=across).contains(&x) && (0.0..=down).contains(&y)
}

/// A point given in one system, in another, for a picture of size `image`.
pub fn convert(point: (f64, f64), from: CoordSpace, to: CoordSpace, image: Size) -> ModelPoint {
    let (width, height) = (f64::from(image.w.max(1)), f64::from(image.h.max(1)));
    let (x, y) = match (from, to) {
        (CoordSpace::ImagePixels, CoordSpace::Normalized1000) => {
            (point.0 * 1000.0 / width, point.1 * 1000.0 / height)
        }
        (CoordSpace::Normalized1000, CoordSpace::ImagePixels) => {
            (point.0 * width / 1000.0, point.1 * height / 1000.0)
        }
        _ => point,
    };
    ModelPoint { x: x.round() as i64, y: y.round() as i64 }
}

/// What a question to the pointer came to.
pub struct Located {
    /// Where the thing is, in the pointer's own system, or why no place
    /// can be given, in words for the model that asked.
    pub point: Result<(f64, f64), String>,
    /// What the call used, if the server said.
    pub usage: Option<CallUsage>,
    /// How long the call took.
    pub took: Duration,
}

/// Asks `model` where `target` is on `image`. `space` is the system the
/// pointer answers in.
pub fn locate(model: &dyn Model, image: &Image, target: &str, space: CoordSpace) -> Located {
    let target: String = target.trim().chars().take(MAX_TARGET).collect();
    let turns = [Turn::User(vec![Part::Text(format!("Point at: {target}")), Part::Image(image.clone())])];
    let system = instructions(space, image.size);
    let asked = Instant::now();
    let reply = model.complete(&Request { system: &system, turns: &turns, tools: &[] });
    let took = asked.elapsed();
    match reply {
        Ok(reply) => {
            let point = match point_in(&reply.text) {
                Some(point) if is_on(space, point, image.size) => Ok(point),
                Some(_) => Err(format!(
                    "The model that finds positions gave one outside the screenshot for {target:?}. Describe \
                     it another way, or give x and y yourself."
                )),
                None => Err(format!(
                    "The model that finds positions did not find {target:?} on the screenshot. Look again: \
                     describe it as it appears, with its label and where it is, or give x and y yourself."
                )),
            };
            Located { point, usage: reply.usage, took }
        }
        Err(error) => Located {
            point: Err(format!(
                "The model that finds positions could not be asked ({error}). Give x and y yourself."
            )),
            usage: None,
            took,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_is_read_from_json_and_from_other_formats() {
        assert_eq!(point_in("{\"x\": 412, \"y\": 87}"), Some((412.0, 87.0)));
        assert_eq!(point_in("Here: ```json\n{\"x\": 12.5, \"y\": \"30\"}\n```"), Some((12.5, 30.0)));
        assert_eq!(point_in("(412, 87)"), Some((412.0, 87.0)));
        assert_eq!(point_in("<point>412 87</point>"), Some((412.0, 87.0)));
        assert_eq!(point_in("click(x=0.5, y=10.)"), Some((0.5, 10.0)));
        // Not there, said in the form asked for or in words.
        assert_eq!(point_in("{\"found\": false}"), None);
        assert_eq!(point_in("{\"found\": false, \"x\": 1, \"y\": 2}"), None);
        assert_eq!(point_in("Not found on this screenshot."), None);
        assert_eq!(point_in("I see 1 button"), None);
        assert_eq!(point_in(""), None);
    }

    #[test]
    fn a_point_is_carried_from_one_system_to_the_other() {
        let image = Size { w: 1280, h: 800 };
        let (pixels, grid) = (CoordSpace::ImagePixels, CoordSpace::Normalized1000);
        assert_eq!(convert((640.0, 400.0), pixels, grid, image), ModelPoint { x: 500, y: 500 });
        assert_eq!(convert((500.0, 250.0), grid, pixels, image), ModelPoint { x: 640, y: 200 });
        assert_eq!(convert((33.4, 7.6), pixels, pixels, image), ModelPoint { x: 33, y: 8 });
        assert!(is_on(pixels, (1280.0, 0.0), image) && !is_on(pixels, (1281.0, 0.0), image));
        assert!(is_on(grid, (1000.0, 1000.0), image) && !is_on(grid, (1000.5, 3.0), image));
        assert!(!is_on(grid, (f64::NAN, 3.0), image));
        assert!(instructions(pixels, image).contains("1280 wide and 800 high"));
        assert!(instructions(grid, image).contains("0 to 1000"));
    }
}
