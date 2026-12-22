//! Tries a model as the pointer, the model that finds positions, on the
//! picture the coordinate check uses, and says how it did.
//!
//! ```text
//! cargo run --example pointer_trial -- CONFIG
//! ```
//!
//! `CONFIG` is a config file whose `[model]` is the model to try, with
//! `coordinates` set to the system it answers in. It is asked for four
//! things that are on the picture and one that is not.

use base64::Engine;
use clawdive::config::Config;
use clawdive::llm::Image;
use clawdive::pointer::{convert, locate};
use clawdive_core::geometry::CoordSpace;

fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [config] = arguments.as_slice() else {
        anyhow::bail!("usage: pointer_trial CONFIG");
    };
    let config: Config = toml::from_str(&std::fs::read_to_string(config)?)?;
    let model = clawdive::llm::build(&config.model)?;
    let space: CoordSpace = config.model.coordinates.into();
    let (png, size, targets) = clawdive::calibrate::picture();
    let image = Image {
        media_type: "image/png".into(),
        base64: base64::engine::general_purpose::STANDARD.encode(png),
        size,
    };

    let (mut hit, mut seconds) = (0, 0.0);
    for (name, [left, top, right, bottom]) in targets {
        let located = locate(model.as_ref(), &image, name, space);
        seconds += located.took.as_secs_f64();
        let verdict = match located.point {
            Ok(point) => {
                let at = convert(point, space, CoordSpace::ImagePixels, size);
                let (x, y) = (at.x as f64, at.y as f64);
                let inside = x >= left - 3.0 && x <= right + 3.0 && y >= top - 3.0 && y <= bottom + 3.0;
                if inside {
                    hit += 1;
                }
                format!("{} at ({}, {})", if inside { "hit" } else { "MISSED" }, at.x, at.y)
            }
            Err(why) => format!("NO POSITION: {why}"),
        };
        println!("{name}: {verdict}, {:.1} s", located.took.as_secs_f64());
    }
    // Something that is not on the picture must not be given a place.
    let absent = "the Play button of a video player";
    let located = locate(model.as_ref(), &image, absent, space);
    seconds += located.took.as_secs_f64();
    let declined = located.point.is_err();
    println!("{absent} (not there): {}", if declined { "declined" } else { "GIVEN A PLACE" });
    println!(
        "{}: {hit} of {} found, the absent one {}, {:.1} s a call",
        model.describe(),
        targets.len(),
        if declined { "declined" } else { "given a place" },
        seconds / (targets.len() + 1) as f64
    );
    Ok(())
}
