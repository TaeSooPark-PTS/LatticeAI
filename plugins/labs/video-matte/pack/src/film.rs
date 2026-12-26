//! Many small pictures of one size in one work file, so that memory stays small.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

use audio_text_edit::work::{failed, Scratch};
use lattice_pack_sdk::PackResult;

pub struct Film {
    file: File,
    length: usize,
    _scratch: Scratch,
}

impl Film {
    /// `length` is the number of bytes of one picture.
    pub fn create(length: usize) -> PackResult<Self> {
        let (scratch, file) = Scratch::create("film")?;
        Ok(Self {
            file,
            length,
            _scratch: scratch,
        })
    }

    fn seek(&mut self, number: u64) -> PackResult<()> {
        self.file
            .seek(SeekFrom::Start(number * self.length as u64))
            .map(drop)
            .map_err(|error| failed(&error))
    }

    pub fn put(&mut self, number: u64, picture: &[u8]) -> PackResult<()> {
        self.seek(number)?;
        self.file.write_all(picture).map_err(|error| failed(&error))
    }

    pub fn get(&mut self, number: u64) -> PackResult<Vec<u8>> {
        self.seek(number)?;
        let mut picture = vec![0; self.length];
        self.file
            .read_exact(&mut picture)
            .map_err(|error| failed(&error))?;
        Ok(picture)
    }
}
