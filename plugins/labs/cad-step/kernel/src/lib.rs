//! The solid kernel: OpenCASCADE behind a few calls that take and give STEP text.
//!
//! Bodies cross the border as text, so that no memory of the kernel is ever seen by the rest.

use std::ffi::{c_char, c_int};
use std::sync::{Mutex, PoisonError};

use cad_step::carve::{Edging, Kernel, Worked};
use cad_step::solid::{Model, Point, Units};
use cad_step::{export, import};

#[cfg(test)]
mod tests;

#[repr(C)]
struct CadAnswer {
    _private: [u8; 0],
}

extern "C" {
    fn cad_carve(
        base: *const c_char,
        length: usize,
        tool: *const c_char,
        more: usize,
    ) -> *mut CadAnswer;
    fn cad_round(
        base: *const c_char,
        length: usize,
        places: *const f64,
        count: usize,
        radius: f64,
        bevel: c_int,
    ) -> *mut CadAnswer;
    fn cad_measure(text: *const c_char, length: usize) -> *mut CadAnswer;
    fn cad_good(answer: *const CadAnswer) -> c_int;
    fn cad_text(answer: *const CadAnswer, length: *mut usize) -> *const c_char;
    fn cad_numbers(answer: *const CadAnswer, count: *mut usize) -> *const f64;
    fn cad_free(answer: *mut CadAnswer);
}

/// The kernel keeps its settings for the whole process, so one call runs at a time.
static ONE: Mutex<()> = Mutex::new(());

fn ask(call: impl FnOnce() -> *mut CadAnswer) -> Result<(String, Vec<f64>), String> {
    let _held = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let answer = call();
    if answer.is_null() {
        return Err("the kernel gave no answer".to_owned());
    }
    let (mut length, mut count) = (0, 0);
    // SAFETY: the answer is not null and lives until `cad_free`, which is called once and last; text and numbers are copied before that, with the lengths that the kernel gives.
    unsafe {
        let text = cad_text(answer, &raw mut length).cast::<u8>();
        let text = if text.is_null() {
            String::new()
        } else {
            String::from_utf8_lossy(std::slice::from_raw_parts(text, length)).into_owned()
        };
        let numbers = cad_numbers(answer, &raw mut count);
        let numbers = if numbers.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(numbers, count).to_vec()
        };
        let good = cad_good(answer) != 0;
        cad_free(answer);
        if good {
            Ok((text, numbers))
        } else {
            Err(text)
        }
    }
}

/// What the kernel measures in a file that it reads by itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    pub bodies: usize,
    pub volume: f64,
    pub area: f64,
    pub middle: Point,
    pub valid: bool,
}

/// Reads a STEP file with the kernel alone and measures the bodies in it, in millimetres.
pub fn measure(text: &str) -> Result<Measured, String> {
    // SAFETY: pointer and length belong to `text`, which outlives the call.
    let (_, numbers) = ask(|| unsafe { cad_measure(text.as_ptr().cast(), text.len()) })?;
    match numbers.as_slice() {
        [bodies, volume, area, x, y, z, valid] => Ok(Measured {
            bodies: *bodies as usize,
            volume: *volume,
            area: *area,
            middle: [*x, *y, *z],
            valid: *valid > 0.0,
        }),
        _ => Err("the kernel gave no measures".to_owned()),
    }
}

/// The bodies as text whose faces carry numbers instead of names, from `first` on.
fn sent(model: &Model, first: usize) -> String {
    let mut own = model.clone();
    for (index, face) in own.faces_mut().enumerate() {
        face.name = (first + index).to_string();
    }
    own.products.clear();
    own.name = "model".to_owned();
    own.units = Units::default();
    export::write(&own)
}

/// Reads what the kernel wrote, and gives the faces their names again.
fn taken(
    (text, volumes): (String, Vec<f64>),
    base: &Model,
    names: &[&str],
    fresh: &str,
) -> Result<Worked, String> {
    if volumes.is_empty() {
        return Ok(Worked::default());
    }
    let (mut model, _) = import::read(text.as_bytes())?;
    if model.bodies.len() != volumes.len() {
        return Err("the kernel lost a body".to_owned());
    }
    for face in model.faces_mut() {
        let name = face.name.parse().ok().and_then(|own: usize| names.get(own));
        face.name = name.copied().unwrap_or(fresh).to_owned();
    }
    model.products.clear();
    model.name.clone_from(&base.name);
    model.units = Units {
        near: model.units.near.max(base.units.near),
        ..base.units
    };
    Ok(Worked { model, volumes })
}

fn names(model: &Model) -> Vec<&str> {
    model.faces().map(|face| face.name.as_str()).collect()
}

/// OpenCASCADE.
#[derive(Debug, Default, Clone, Copy)]
pub struct Occt;

impl Kernel for Occt {
    fn carve(&self, base: &Model, tool: &Model) -> Result<Worked, String> {
        let mut known = names(base);
        let (one, two) = (sent(base, 0), sent(tool, known.len()));
        known.extend(names(tool));
        // SAFETY: both pairs of pointer and length belong to texts that outlive the call.
        let answer = ask(|| unsafe {
            cad_carve(
                one.as_ptr().cast(),
                one.len(),
                two.as_ptr().cast(),
                two.len(),
            )
        })?;
        taken(answer, base, &known, "")
    }

    fn round(
        &self,
        base: &Model,
        edges: &[usize],
        radius: f64,
        kind: Edging,
        name: &str,
    ) -> Result<Worked, String> {
        let text = sent(base, 0);
        let places: Vec<f64> = edges
            .iter()
            .filter_map(|edge| {
                let trace = base.trace(&base.edges[*edge], 48);
                match trace.as_slice() {
                    [from, to] => Some([0, 1, 2].map(|axis| (from[axis] + to[axis]) / 2.0)),
                    more => more.get(more.len() / 2).copied(),
                }
            })
            .flatten()
            .collect();
        // SAFETY: text and places outlive the call, and each place has three numbers.
        let answer = ask(|| unsafe {
            cad_round(
                text.as_ptr().cast(),
                text.len(),
                places.as_ptr(),
                places.len() / 3,
                radius,
                c_int::from(kind == Edging::Bevel),
            )
        })?;
        taken(answer, base, &names(base), name)
    }
}
