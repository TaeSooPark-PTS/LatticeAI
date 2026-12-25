//! One video, whatever its format: the same questions with the same exact answers.

use std::ops::Range;
use std::path::{Path, PathBuf};

use audio_text_edit::pcm::Pcm;
use audio_text_edit::source::{decode, decode_file, open};
use audio_text_edit::work::{checkpoint, Scratch};
use lattice_pack_sdk::{Blob, Host, PackError, PackResult, Request};

use crate::clock::Frames;
use crate::coded::{Coded, Shape};
use crate::picture::{fitted, shrink, Picture, SMALL};
use crate::tools::{Args, Check};
use crate::y4m::{recognized, Y4m};

pub enum Kind {
    Plain(Box<Y4m>),
    Coded(Box<Coded>),
}

/// An open video. The file is only read.
pub struct Video {
    pub name: String,
    pub sha256: String,
    pub frames: Frames,
    pub width: usize,
    pub height: usize,
    pub kind: Kind,
    path: PathBuf,
    _copy: Option<Scratch>,
}

impl Video {
    pub fn open(host: &dyn Host, request: &Request) -> PackResult<Self> {
        let blob = request
            .blob("video")
            .ok_or_else(|| PackError::invalid("a video is required").at("/inputs/video"))?;
        Self::of(host, blob).map_err(|error| match error.field {
            None => error.at("/inputs/video"),
            Some(_) => error,
        })
    }

    /// Opens one file of a request.
    pub fn of(host: &dyn Host, blob: &Blob) -> PackResult<Self> {
        let (mut file, copy) = open(host, blob)?;
        let path = blob
            .path
            .as_ref()
            .map(PathBuf::from)
            .or_else(|| copy.as_ref().map(|copy| copy.path().to_path_buf()))
            .ok_or_else(|| PackError::internal("the video has no place"))?
            .canonicalize()
            .map_err(|error| PackError::internal(format!("`{}`: {error}", blob.name)))?;
        let (kind, frames, width, height) = if recognized(&mut file)? {
            let (video, frames) = Y4m::open(host, file)?;
            let (width, height) = (video.width, video.height);
            (Kind::Plain(Box::new(video)), frames, width, height)
        } else {
            let (video, frames) = Coded::open(host, &path)?;
            let (width, height) = (video.width, video.height);
            (Kind::Coded(Box::new(video)), frames, width, height)
        };
        Ok(Self {
            name: blob.name.clone(),
            sha256: blob.sha256.clone(),
            frames,
            width,
            height,
            kind,
            path,
            _copy: copy,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How frames are decoded here.
    pub fn decoder(&self) -> &'static str {
        match &self.kind {
            Kind::Plain(_) => "none",
            Kind::Coded(coded) => coded.decoder(),
        }
    }

    pub fn codec(&self) -> &str {
        match &self.kind {
            Kind::Plain(_) => "rawvideo",
            Kind::Coded(coded) => &coded.codec,
        }
    }

    /// Small gray pictures of all frames in order.
    pub fn grays(
        &mut self,
        host: &dyn Host,
        mut each: impl FnMut(u64, &[u8]) -> PackResult<()>,
    ) -> PackResult<()> {
        let count = self.frames.count();
        match &mut self.kind {
            Kind::Plain(video) => {
                for number in 0..count {
                    checkpoint(host)?;
                    let gray = video.gray(number)?;
                    each(
                        number,
                        &shrink(&gray, (video.width, video.height), SMALL, 1),
                    )?;
                }
                Ok(())
            }
            Kind::Coded(video) => video.decode(
                &|| checkpoint(host),
                &self.path,
                &self.frames,
                0..count,
                Shape::Gray,
                |number, gray| each(number, gray).map(|()| true),
            ),
        }
    }

    /// Exactly one frame, at most `most` wide.
    pub fn picture(&mut self, host: &dyn Host, number: u64, most: usize) -> PackResult<Picture> {
        match &mut self.kind {
            Kind::Plain(video) => plain_picture(video, number, most),
            Kind::Coded(video) => video.picture(host, &self.path, &self.frames, number, most),
        }
    }

    /// Frames in order and in color, until `each` answers false.
    pub fn play(
        &mut self,
        check: Check<'_>,
        range: Range<u64>,
        most: usize,
        mut each: impl FnMut(u64, Picture) -> PackResult<bool>,
    ) -> PackResult<()> {
        let size = fitted(self.width, self.height, most);
        match &mut self.kind {
            Kind::Plain(video) => {
                for number in range {
                    check()?;
                    if !each(number, plain_picture(video, number, most)?)? {
                        break;
                    }
                }
                Ok(())
            }
            Kind::Coded(video) => video.decode(
                check,
                &self.path,
                &self.frames,
                range,
                Shape::Color(most),
                |number, data| {
                    each(
                        number,
                        Picture {
                            width: size.0,
                            height: size.1,
                            data: data.to_vec(),
                        },
                    )
                },
            ),
        }
    }

    /// The sound that belongs to the video: a recording of its own, or the track in the file.
    /// Its first sample lies at the beginning of the file.
    pub fn sound(&self, host: &dyn Host, request: &Request) -> PackResult<Option<Pcm>> {
        if let Some(blob) = request.blob("sound") {
            return decode(host, blob)
                .map(Some)
                .map_err(|error| error.at("/inputs/sound"));
        }
        let Kind::Coded(video) = &self.kind else {
            return Ok(None);
        };
        if !video.has_sound {
            return Ok(None);
        }
        let (scratch, file) = Scratch::create("wav")?;
        let args = Args::of(&["-nostdin", "-hide_banner", "-v", "error", "-y"])
            .and(&["-protocol_whitelist", "file,pipe", "-i"])
            .path(&self.path)
            .and(&["-map", "0:a:0", "-vn"])
            .and(&["-af", "aresample=async=1:min_hard_comp=0.01:first_pts=0"])
            .and(&["-c:a", "pcm_f32le", "-f", "wav"])
            .path(scratch.path());
        video.tools.convert(host, args, &self.path)?;
        decode_file(host, "sound.wav", file).map(Some)
    }
}

fn plain_picture(video: &mut Y4m, number: u64, most: usize) -> PackResult<Picture> {
    let picture = video.picture(number)?;
    let from = (picture.width, picture.height);
    let to = fitted(from.0, from.1, most);
    if to == from {
        return Ok(picture);
    }
    Ok(Picture {
        width: to.0,
        height: to.1,
        data: shrink(&picture.data, from, to, 3),
    })
}
