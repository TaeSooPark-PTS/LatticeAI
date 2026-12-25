//! Made-up writing whose signs are bars, and stand-ins for the models that know these bars.

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{
    Bytes, Content, ErrorCode, InferenceRequest, PackError, PackResult, Tensor, TensorElement,
};
use ocr_math_handwriting_pack::Ocr;
use serde_json::{json, Value};

const SIGNS: [&str; 8] = ["가", "나", "다", " ", "1", "+", "x", "="];
const FORMULA: [&str; 9] = ["<s>", "<pad>", "</s>", "\\frac", "{", "}", "a", "+", " b"];

/// Draws lines of signs. Each sign is 30 pixels wide: a top and a bottom bar, and three bits between.
fn drawn(lines: &[&[usize]], light_on_dark: bool) -> PackResult<Vec<u8>> {
    let width = lines.iter().map(|line| line.len()).max().unwrap_or(0) * 40 + 40;
    let height = lines.len() * 90 + 30;
    let (paper, ink) = if light_on_dark { (30, 240) } else { (235, 25) };
    let mut pixels = vec![paper; width * height];
    for (number, line) in lines.iter().enumerate() {
        for (place, sign) in line.iter().enumerate() {
            for band in 0..5 {
                if band == 0 || band == 4 || sign >> (band - 1) & 1 == 1 {
                    for y in 0..12 {
                        let start = (number * 90 + 30 + band * 12 + y) * width + place * 40 + 20;
                        pixels[start..start + 30].fill(ink);
                    }
                }
            }
        }
    }
    let mut bytes = Vec::new();
    let failed = |error: png::EncodingError| PackError::internal(error.to_string());
    let mut encoder = png::Encoder::new(&mut bytes, width as u32, height as u32);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(&pixels).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(bytes)
}

fn tensor(element: TensorElement, shape: &[usize], bytes: Vec<u8>) -> Vec<Tensor> {
    vec![Tensor {
        name: "out".into(),
        element,
        shape: shape.iter().map(|side| *side as u64).collect(),
        data: Content::Inline(Bytes(bytes)),
    }]
}

fn rows(chosen: &[usize], columns: usize, high: f32) -> Vec<Tensor> {
    let row = |chosen: &usize| {
        (0..columns)
            .map(|at| if at == *chosen { high } else { 0.0 })
            .collect::<Vec<f32>>()
    };
    let bytes = chosen
        .iter()
        .flat_map(row)
        .flat_map(f32::to_le_bytes)
        .collect();
    tensor(TensorElement::F32, &[1, chosen.len(), columns], bytes)
}

fn inline(tensor: &Tensor) -> &[u8] {
    match &tensor.data {
        Content::Inline(Bytes(bytes)) => bytes,
        Content::File(_) => &[],
    }
}

/// Reads the bars back from the pixels that the pack sent.
fn read_bars(input: &Tensor) -> Vec<Tensor> {
    let width = input.shape[3] as usize;
    assert_eq!(
        (input.name.as_str(), input.shape[1], input.shape[2]),
        ("x", 3, 48)
    );
    assert!([320, 640, 960, 1_280].contains(&width));
    let values: Vec<f32> = inline(input)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|value| f32::from_le_bytes(*value))
        .collect();
    assert_eq!(values.len(), 3 * 48 * width);
    let dark = |x: usize, y: usize| values[y * width + x] < 0.0;
    let chosen: Vec<usize> = (0..width / 4)
        .map(|step| step * 4 + 2)
        .map(|x| {
            if dark(x, 4) {
                1 + (0..3)
                    .map(|bit| usize::from(dark(x, 14 + bit * 10)) << bit)
                    .sum::<usize>()
            } else {
                0
            }
        })
        .collect();
    let bytes = chosen
        .iter()
        .flat_map(|chosen| [*chosen as f32, 0.97])
        .flat_map(f32::to_le_bytes)
        .collect();
    tensor(TensorElement::F32, &[1, chosen.len(), 2], bytes)
}

fn models(request: &InferenceRequest, formula: &[usize], sure: f32) -> PackResult<Vec<Tensor>> {
    Ok(match request.model.as_str() {
        "handwriting-vocabulary" => tensor(
            TensorElement::U8,
            &[1],
            (SIGNS.join("\n") + "\n").into_bytes(),
        ),
        "formula-vocabulary" => tensor(TensorElement::U8, &[1], FORMULA.join("\n").into_bytes()),
        "handwriting-recognition" => read_bars(&request.inputs[0]),
        "formula-encoder" => {
            assert_eq!(request.inputs[0].shape, [1, 3, 384, 384]);
            assert_eq!(inline(&request.inputs[0]).len(), 3 * 384 * 384 * 4);
            tensor(TensorElement::F32, &[1, 2, 1], vec![0; 8])
        }
        "formula-decoder" => {
            assert_eq!(request.inputs[1].name, "encoder_hidden_states");
            let ids: Vec<i64> = inline(&request.inputs[0])
                .as_chunks::<8>()
                .0
                .iter()
                .map(|id| i64::from_le_bytes(*id))
                .collect();
            assert_eq!(ids[0], 2);
            let next = |at: usize| formula.get(at).copied().unwrap_or(2);
            rows(
                &(0..ids.len()).map(next).collect::<Vec<_>>(),
                FORMULA.len(),
                sure,
            )
        }
        other => return Err(PackError::internal(format!("unknown model {other}"))),
    })
}

fn host(pictures: &[Vec<u8>]) -> PackResult<MemoryHost> {
    let mut host = MemoryHost::for_pack::<Ocr>()?;
    for picture in pictures {
        host = host.file("regions", "비밀 노트.png", "image/png", picture);
    }
    Ok(host)
}

fn region(kind: &str) -> Value {
    json!({"kind": kind, "page": 3, "bbox": {"x0": 100, "y0": 200, "x1": 300, "y1": 400}})
}

fn refused<T>(result: PackResult<T>) -> PackError {
    match result {
        Ok(_) => PackError::internal("it was accepted"),
        Err(error) => error,
    }
}

const WRITTEN: [usize; 7] = [0, 3, 1, 1, 3, 2, 5];
const FRACTION: [usize; 9] = [3, 4, 6, 7, 8, 5, 4, 6, 5];

#[test]
fn writing_is_read_at_every_width() -> PackResult<()> {
    let mut pairs = Vec::new();
    for length in [3, 8, 14, 20, 45, 90] {
        for board in [false, true] {
            let line: Vec<usize> = (0..length).map(|at| WRITTEN[at % 7]).collect();
            let found = host(&[drawn(&[&line, &WRITTEN], board)?])?
                .inference(|request| models(request, &[], 9.0))
                .run::<Ocr>("read", json!({"regions": [region("writing")]}))?
                .output;
            assert_eq!(found["blocks"].as_array().map(Vec::len), Some(2));
            assert!(!found.to_string().contains("비밀"));
            for (block, line) in [&line[..], &WRITTEN].into_iter().enumerate() {
                let reference: String = line.iter().map(|sign| SIGNS[*sign]).collect();
                pairs.push(json!({"kind": "writing", "reference": reference, "found": found["blocks"][block]["text"]}));
            }
        }
    }
    let score = MemoryHost::for_pack::<Ocr>()?
        .run::<Ocr>("score", json!({"pairs": pairs}))?
        .output;
    eprintln!("{score}");
    assert_eq!(score["character_error_rate"], 0.0);
    Ok(())
}

#[test]
fn formulas_and_their_places() -> PackResult<()> {
    let pictures = [
        drawn(&[&[1, 2]], false)?,
        drawn(&[&WRITTEN, &WRITTEN], false)?,
        drawn(&[&[]], false)?,
    ];
    let found = host(&pictures)?
        .inference(|request| models(request, &FRACTION, 9.0))
        .run::<Ocr>(
            "read",
            json!({"regions": [region("formula"), region("writing"), region("formula")]}),
        )?
        .output;
    assert_eq!(found["blocks"].as_array().map(Vec::len), Some(3));
    let math = &found["blocks"][0];
    assert_eq!(
        (&math["type"], &math["latex"]),
        (&json!("math"), &json!("\\frac{a+ b}{a}"))
    );
    assert_eq!(
        (&math["page"], &math["bbox"]),
        (
            &json!(3),
            &json!({"x0": 100.0, "y0": 200.0, "x1": 300.0, "y1": 400.0})
        )
    );
    let text = &found["blocks"][2];
    assert_eq!(
        (&text["region"], &text["needs_review"]),
        (&json!(1), &json!(false))
    );
    assert_eq!(
        text["bbox"],
        json!({"x0": 112.5, "y0": 228.57, "x1": 281.25, "y1": 285.71})
    );
    Ok(())
}

/// Broken, endless and unsure readings are marked and never mended in silence.
#[test]
fn doubtful_formulas_are_marked() -> PackResult<()> {
    let endless = [6; 300];
    for (formula, sure, problem) in [
        (&[4, 6][..], 9.0, "never closed"),
        (&FRACTION[..6], 9.0, "lacks a part"),
        (&endless[..], 9.0, "too long"),
        (&FRACTION[..], 1.0, "not sure"),
        (&[][..], 9.0, "empty"),
    ] {
        let formula = formula.to_vec();
        let found = host(&[drawn(&[&[1, 2]], false)?])?
            .inference(move |request| models(request, &formula, sure))
            .run::<Ocr>("read", json!({"regions": [region("formula")]}))?
            .output;
        assert_eq!(found["needs_review"], 1);
        let told = found["blocks"][0]["problem"].as_str().unwrap_or_default();
        assert!(told.contains(problem), "{told}");
    }
    Ok(())
}

#[test]
fn missing_and_odd_models_are_told() -> PackResult<()> {
    let picture = drawn(&[&[1, 2]], false)?;
    for kind in ["writing", "formula"] {
        let input = json!({"regions": [region(kind)]});
        let without = host(std::slice::from_ref(&picture))?;
        assert_eq!(
            refused(without.run::<Ocr>("read", input.clone())).code,
            ErrorCode::Unavailable
        );
        for broken in ["vocabulary", "recognition", "encoder", "decoder"] {
            if (kind == "writing") == (broken == "encoder" || broken == "decoder")
                && broken != "vocabulary"
            {
                continue;
            }
            for shape in [vec![], vec![1, u64::MAX, 2], vec![1, 0, 0], vec![1, 1, 1]] {
                let odd = host(std::slice::from_ref(&picture))?.inference(move |request| {
                    let mut answer = models(request, &FRACTION, 9.0)?;
                    if request.model.ends_with(broken) {
                        answer[0].shape = shape.clone();
                        answer[0].data = Content::Inline(Bytes(vec![0xff; 4]));
                    }
                    Ok(answer)
                });
                assert_eq!(
                    refused(odd.run::<Ocr>("read", input.clone())).code,
                    ErrorCode::Internal
                );
            }
        }
    }
    Ok(())
}

/// Only small pictures come in, each with its place.
#[test]
fn only_regions_are_taken() -> PackResult<()> {
    let picture = drawn(&[&[1, 2]], false)?;
    let two = json!({"regions": [region("writing"), region("writing")]});
    assert_eq!(
        refused(host(std::slice::from_ref(&picture))?.run::<Ocr>("read", two)).code,
        ErrorCode::InvalidInput
    );
    let mut empty = region("writing");
    empty["bbox"]["x1"] = json!(100);
    let empty = json!({"regions": [empty]});
    assert_eq!(
        refused(host(std::slice::from_ref(&picture))?.run::<Ocr>("read", empty)).code,
        ErrorCode::InvalidInput
    );
    let one = json!({"regions": [region("writing")]});
    let page = drawn(&vec![&[1_usize; 60][..]; 40], false)?;
    assert_eq!(
        refused(host(&[page])?.run::<Ocr>("read", one.clone())).code,
        ErrorCode::LimitExceeded
    );
    for cut in [0, 7, 30, picture.len() / 2] {
        let error = refused(host(&[picture[..cut].to_vec()])?.run::<Ocr>("read", one.clone()));
        assert_eq!(error.code, ErrorCode::InvalidInput);
    }
    Ok(())
}
