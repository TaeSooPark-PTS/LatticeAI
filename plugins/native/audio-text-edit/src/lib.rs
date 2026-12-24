//! Edits recorded speech through its transcript.
//!
//! The recording is only ever read. An edit is a list of places in it ([`edl::Edl`]), and
//! [`render`] plays that list into a new file.
//!
//! [`work`], [`source`], [`pcm`], [`resample`] and [`wav`] know nothing about transcripts. The
//! other audio packs read and write sound through them.

pub mod edl;
pub mod pcm;
pub mod plan;
pub mod render;
pub mod resample;
pub mod source;
pub mod text;
pub mod transcript;
pub mod wav;
pub mod work;
