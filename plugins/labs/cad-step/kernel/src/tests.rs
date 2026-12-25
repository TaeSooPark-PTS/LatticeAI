use std::f64::consts::PI;
use std::io::Write;

use cad_step::check::check;
use cad_step::solid::Model;
use cad_step::tree::{Built, Design};
use cad_step::{export, import};
use serde_json::{json, Value};

use super::{measure, Measured, Occt};

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn build(design: Value) -> Fallible<Built> {
    let design: Design = serde_json::from_value(design)?;
    Ok(design.build_with(&Occt)?)
}

fn volume(built: &Built) -> f64 {
    built.volumes.iter().flatten().sum()
}

fn near(own: f64, expected: f64) {
    let away = (own - expected).abs() / expected.abs().max(1.0);
    assert!(away < 1e-7, "{own} is not {expected}");
}

/// The model closes, comes back from its file as the same model, and the kernel reads the file
/// with the same measures.
fn sound(model: &Model) -> Fallible<Measured> {
    let (checks, _) = check(model);
    assert!(checks.sound(), "{checks:?}");
    let text = export::write(model);
    let (again, left) = import::read(text.as_bytes())?;
    assert!(left.is_empty(), "{left:?}");
    assert!(again == *model);
    let measured = measure(&text)?;
    assert!(measured.valid);
    Ok(measured)
}

fn block(name: &str, size: [f64; 3], more: Value) -> Value {
    let mut part = json!({
        "name": name,
        "features": [{
            "name": "block",
            "shape": { "rectangle": { "at": [0, 0], "size": [size[0], size[1]] } },
            "from": 0,
            "to": size[2]
        }]
    });
    if let (Some(part), Value::Object(more)) = (part.as_object_mut(), more) {
        part.extend(more);
    }
    part
}

#[test]
fn a_block_with_rounded_edges_has_the_volume_of_the_formula() -> Fallible {
    let [a, b, c, r] = [30.0, 20.0, 12.0, 2.5];
    let rounds = json!({ "rounds": [{ "name": "soft", "radius": "r" }] });
    let built = build(json!({
        "name": "Soft block",
        "parameters": [{ "name": "r", "value": r }],
        "parts": [block("body", [a, b, c], rounds)]
    }))?;
    let [x, y, z] = [a - 2.0 * r, b - 2.0 * r, c - 2.0 * r];
    let expected = x * y * z
        + 2.0 * r * (x * y + y * z + x * z)
        + PI * r * r * (x + y + z)
        + 4.0 / 3.0 * PI * r.powi(3);
    near(volume(&built), expected);
    let measured = sound(&built.model)?;
    near(measured.volume, expected);
    let names: Vec<&str> = built.model.faces().map(|face| &*face.name).collect();
    assert_eq!(names.len(), 26);
    assert_eq!(names.iter().filter(|name| **name == "block").count(), 6);
    assert_eq!(names.iter().filter(|name| **name == "soft").count(), 20);
    Ok(())
}

#[test]
fn chosen_edges_are_rounded_or_cut_off() -> Fallible {
    let [a, b, c, r] = [30.0, 20.0, 12.0, 2.0];
    let upright = 4.0 * (1.0 - PI / 4.0) * r * r * c;
    let one = (1.0 - PI / 4.0) * r * r * a;
    let bevel = |length: f64| r * r / 2.0 * length;
    let corners = 4.0 * r.powi(3) / 3.0;
    for (edges, kind, less) in [
        (json!("upright"), "round", upright),
        (json!({ "near": [[15, 0, 12]] }), "round", one),
        (
            json!("top"),
            "bevel",
            2.0 * bevel(a) + 2.0 * bevel(b) - corners,
        ),
    ] {
        let rounds =
            json!({ "rounds": [{ "name": "edge", "kind": kind, "radius": r, "edges": edges }] });
        let built = build(json!({ "name": "a", "parts": [block("body", [a, b, c], rounds)] }))?;
        near(volume(&built), a * b * c - less);
        sound(&built.model)?;
    }
    Ok(())
}

#[test]
fn a_boss_is_blended_into_its_plate() -> Fallible {
    let built = build(json!({
        "name": "a",
        "parts": [{
            "name": "body",
            "features": [
                { "name": "plate", "shape": { "rectangle": { "at": [-20, -20], "size": [40, 40] } }, "from": 0, "to": 5 },
                { "name": "boss", "shape": { "circle": { "at": [0, 0], "radius": 8 } }, "from": 5, "to": 20 }
            ],
            "rounds": [{ "name": "blend", "radius": 3, "edges": { "of": ["plate", "boss"] } }]
        }]
    }))?;
    let (r, own) = (3.0f64, 8.0f64);
    let area = r * r * (1.0 - PI / 4.0);
    let away = own + (r * r * r / 2.0 - PI * r * r / 4.0 * (r - 4.0 * r / (3.0 * PI))) / area;
    near(
        volume(&built),
        40.0 * 40.0 * 5.0 + PI * own * own * 15.0 + 2.0 * PI * away * area,
    );
    sound(&built.model)?;
    Ok(())
}

#[test]
fn a_part_takes_another_one_away() -> Fallible {
    let rod = |name: &str, facing: &str, at: [f64; 3]| {
        json!({
            "name": name, "tool": true, "facing": facing, "at": at,
            "features": [{ "name": "rod", "shape": { "circle": { "at": [0, 0], "radius": 4 } }, "from": -30, "to": 30 }]
        })
    };
    let built = build(json!({
        "name": "Cross drilled",
        "parts": [
            block("body", [20.0; 3], json!({ "minus": ["across", "along"] })),
            rod("across", "right", [10.0, 10.0, 10.0]),
            rod("along", "front", [10.0, 10.0, 10.0])
        ]
    }))?;
    let both = 16.0 / 3.0 * 4.0f64.powi(3);
    near(volume(&built), 8000.0 - 2.0 * PI * 16.0 * 20.0 + both);
    let measured = sound(&built.model)?;
    near(measured.volume, volume(&built));
    assert_eq!((built.model.bodies.len(), built.idle.len()), (1, 0));
    assert!(built.model.faces().any(|face| face.name == "across: rod"));
    Ok(())
}

#[test]
fn parts_stand_where_the_design_puts_them() -> Fallible {
    let built = build(json!({
        "name": "Table",
        "parameters": [{ "name": "high", "value": 70 }],
        "parts": [
            block("top", [120.0, 60.0, 4.0], json!({ "rounds": [{ "name": "soft", "radius": 1, "edges": "top" }] })),
            block("leg", [4.0, 4.0, 70.0], json!({}))
        ],
        "places": [
            { "part": "top", "at": [0, 0, "high"] },
            { "part": "leg", "name": "left front", "at": [2, 2, 0] },
            { "part": "leg", "at": [118, 2, 0], "turn": [0, 0, 90] },
            { "part": "leg", "at": [118, 58, 0], "turn": [0, 0, 180] },
            { "part": "leg", "at": [30, 58, 10], "turn": [30, 20, 10] }
        ]
    }))?;
    assert_eq!(
        (built.model.bodies.len(), built.model.products.len()),
        (2, 3)
    );
    let measured = sound(&built.model)?;
    let [top, leg] = [built.volumes[0][0], built.volumes[1][0]];
    assert_eq!(measured.bodies, 5);
    near(measured.volume, top + 4.0 * leg);
    let copies = built.model.copies()?;
    let mut middle = [0.0; 3];
    let alone = |index: usize| -> Fallible<Measured> {
        let mut own = built.model.clone();
        own.products.clear();
        own.bodies = vec![own.bodies[index].clone()];
        own.tidy();
        Ok(measure(&export::write(&own))?)
    };
    let own = [alone(0)?, alone(1)?];
    for copy in &copies {
        let part = own[copy.bodies[0]];
        let place = copy.motion.place(part.middle);
        for axis in 0..3 {
            middle[axis] += place[axis] * part.volume / measured.volume;
        }
    }
    for (own, expected) in measured.middle.into_iter().zip(middle) {
        near(own, expected);
    }
    assert_eq!(copies[1].name, "left front");
    Ok(())
}

#[test]
fn steps_that_cannot_be_done_say_why() -> Fallible {
    let soft = |radius: f64| json!({ "rounds": [{ "name": "soft", "radius": radius }] });
    for (parts, expected) in [
        (json!([block("body", [10.0; 3], soft(8.0))]), "body: soft: "),
        (
            json!([
                block("a", [9.0; 3], json!({ "minus": ["b"] })),
                block("b", [5.0; 3], json!({ "minus": ["a"] }))
            ]),
            "taken away from itself",
        ),
        (
            json!([block("a", [9.0; 3], json!({ "minus": ["c"] }))]),
            "there is no part “c”",
        ),
        (
            json!([
                block("a", [9.0; 3], json!({ "minus": ["b"] })),
                block("b", [9.0; 3], json!({}))
            ]),
            "nothing is left",
        ),
    ] {
        let error = build(json!({ "name": "a", "parts": parts }))
            .err()
            .ok_or("built")?
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
    Ok(())
}

/// Numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, low: f64, high: f64) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let own = low + (high - low) * ((self.0 >> 33) as f64 / f64::from(u32::MAX >> 1));
        (own * 100.0).round() / 100.0
    }
}

#[test]
fn files_of_many_designs_keep_their_volume() -> Fallible {
    let mut dice = Dice(7);
    let count = std::env::var("CAD_DESIGNS").map_or(Ok(24), |own| own.parse())?;
    let (mut built, mut refused, mut worst) = (0, 0, 0.0f64);
    let start = std::time::Instant::now();
    for index in 0..count {
        let [a, b, c] = [
            dice.roll(20.0, 60.0),
            dice.roll(20.0, 60.0),
            dice.roll(8.0, 30.0),
        ];
        let r = dice.roll(0.3, 1.5);
        let edges = ["all", "top", "upright", "bottom"][index % 4];
        let kind = ["round", "bevel"][index / 4 % 2];
        let facing = ["right", "front"][index / 2 % 2];
        let rod = dice.roll(1.0, 3.0);
        let design = json!({
            "name": "random",
            "parts": [
                block("body", [a, b, c], json!({
                    "minus": ["rod"],
                    "rounds": [{ "name": "soft", "kind": kind, "radius": r, "edges": edges }]
                })),
                {
                    "name": "rod", "facing": facing, "at": [a / 2.0, b / 2.0, c / 2.0],
                    "features": [{ "name": "rod", "shape": { "circle": { "at": [0, 0], "radius": rod } }, "from": -50, "to": 50 }]
                }
            ],
            "places": [
                { "part": "body" },
                { "part": "rod", "turn": [dice.roll(0.0, 360.0), dice.roll(0.0, 360.0), 0], "at": [dice.roll(0.0, 99.0), 0, 0] }
            ]
        });
        let Ok(own) = build(design) else {
            refused += 1;
            continue;
        };
        let measured = sound(&own.model)?;
        let away = (measured.volume - volume(&own)).abs() / volume(&own);
        worst = worst.max(away);
        built += 1;
    }
    let seconds = start.elapsed().as_secs_f64();
    let mut out = std::io::stderr();
    writeln!(
        out,
        "{built} designs, {refused} refused, worst volume {worst:e}, {seconds:.1} s"
    )?;
    assert!(built * 10 >= count * 9, "{refused} of {count}");
    assert!(worst < 1e-9, "{worst}");
    Ok(())
}
