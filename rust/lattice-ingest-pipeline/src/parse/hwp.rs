use std::io::Read;

use flate2::read::DeflateDecoder;
use lattice_knowledge::archive_limits::MAX_DOC_EXPANDED_BYTES;

use super::tables::{hwp::SectionTables, TableSink};
use super::{ParseError, TextOutput};

const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const HWP_SIGNATURE: &[u8] = b"HWP Document File";
const HWPTAG_PARA_TEXT: u16 = 67;
const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FREESECT: u32 = 0xFFFF_FFFF;
const NOSTREAM: u32 = 0xFFFF_FFFF;
const MAX_CHAIN_STEPS: usize = 131_072;

#[derive(Debug, Clone, Default)]
pub struct HwpOutcome {
    pub sections: usize,
    pub paragraphs: usize,
    pub expanded_bytes: u64,
    pub damaged_sections: usize,
}

#[derive(Debug, Clone)]
struct DirEntry {
    name: String,
    obj_type: u8,
    left: u32,
    right: u32,
    child: u32,
    start_sector: u32,
    stream_size: u64,
}

struct Cfb<'a> {
    bytes: &'a [u8],
    sector_size: usize,
    mini_sector_size: usize,
    mini_cutoff: u64,
    fat: Vec<u32>,
    mini_fat: Vec<u32>,
    mini_stream: Vec<u8>,
    entries: Vec<DirEntry>,
}

impl<'a> Cfb<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, ParseError> {
        if bytes.len() < 512 || bytes[..8] != OLE_MAGIC {
            return Err(ParseError::Part("HWP OLE2 header".into()));
        }
        let major_version = le_u16(bytes, 26)?;
        let sector_shift = le_u16(bytes, 30)?;
        let mini_shift = le_u16(bytes, 32)?;
        let sector_size = match sector_shift {
            9 => 512usize,
            12 => 4096usize,
            _ => return Err(ParseError::Part("HWP sector shift".into())),
        };
        if mini_shift != 6 {
            return Err(ParseError::Part("HWP mini sector shift".into()));
        }
        let mini_sector_size = 64usize;
        let first_dir_sector = le_u32(bytes, 48)?;
        let mini_cutoff = u64::from(le_u32(bytes, 56)?);
        let first_mini_fat_sector = le_u32(bytes, 60)?;
        let num_mini_fat_sectors = le_u32(bytes, 64)? as usize;
        let first_difat_sector = le_u32(bytes, 68)?;
        let num_difat_sectors = le_u32(bytes, 72)? as usize;

        let mut fat_sectors = Vec::new();
        for idx in 0..109 {
            let sid = le_u32(bytes, 76 + idx * 4)?;
            if sid != FREESECT && sid != ENDOFCHAIN {
                fat_sectors.push(sid);
            }
        }
        let mut difat_sid = first_difat_sector;
        let entries_per_sector = sector_size / 4;
        for _ in 0..num_difat_sectors.min(1024) {
            if difat_sid == ENDOFCHAIN || difat_sid == FREESECT {
                break;
            }
            let slice = sector_slice(bytes, sector_size, difat_sid)?;
            for idx in 0..entries_per_sector.saturating_sub(1) {
                let sid = le_u32(slice, idx * 4)?;
                if sid != FREESECT && sid != ENDOFCHAIN {
                    fat_sectors.push(sid);
                }
            }
            difat_sid = le_u32(slice, (entries_per_sector - 1) * 4)?;
        }

        let mut fat = Vec::with_capacity(fat_sectors.len().saturating_mul(entries_per_sector));
        for sid in fat_sectors {
            let slice = sector_slice(bytes, sector_size, sid)?;
            for idx in 0..entries_per_sector {
                fat.push(le_u32(slice, idx * 4)?);
            }
        }

        let dir_bytes = read_chain(
            bytes,
            sector_size,
            &fat,
            first_dir_sector,
            MAX_DOC_EXPANDED_BYTES,
        )?;
        let mut entries = Vec::new();
        for chunk in dir_bytes.as_chunks::<128>().0 {
            let name_bytes_len = (le_u16(chunk, 64)? as usize).min(64);
            let name = if name_bytes_len >= 2 {
                decode_utf16le(&chunk[..name_bytes_len.saturating_sub(2)])
            } else {
                String::new()
            };
            let obj_type = chunk[66];
            let left = le_u32(chunk, 68)?;
            let right = le_u32(chunk, 72)?;
            let child = le_u32(chunk, 76)?;
            let start_sector = le_u32(chunk, 116)?;
            let stream_size = if major_version >= 4 {
                le_u64(chunk, 120)?
            } else {
                u64::from(le_u32(chunk, 120)?)
            };
            entries.push(DirEntry {
                name,
                obj_type,
                left,
                right,
                child,
                start_sector,
                stream_size,
            });
        }

        let mut mini_fat = Vec::new();
        if first_mini_fat_sector != ENDOFCHAIN
            && first_mini_fat_sector != FREESECT
            && num_mini_fat_sectors > 0
        {
            let mini_fat_bytes = read_chain(
                bytes,
                sector_size,
                &fat,
                first_mini_fat_sector,
                MAX_DOC_EXPANDED_BYTES,
            )?;
            for chunk in mini_fat_bytes.as_chunks::<4>().0 {
                mini_fat.push(u32::from_le_bytes(*chunk));
            }
        }

        let mini_stream = match entries.first() {
            Some(root)
                if root.start_sector != ENDOFCHAIN
                    && root.start_sector != FREESECT
                    && root.stream_size > 0 =>
            {
                let mut stream = read_chain(
                    bytes,
                    sector_size,
                    &fat,
                    root.start_sector,
                    MAX_DOC_EXPANDED_BYTES,
                )?;
                let len = (root.stream_size as usize).min(stream.len());
                stream.truncate(len);
                stream
            }
            _ => Vec::new(),
        };

        Ok(Self {
            bytes,
            sector_size,
            mini_sector_size,
            mini_cutoff,
            fat,
            mini_fat,
            mini_stream,
            entries,
        })
    }

    fn children_of(&self, storage_idx: usize) -> Vec<usize> {
        let Some(storage) = self.entries.get(storage_idx) else {
            return Vec::new();
        };
        if storage.child == NOSTREAM {
            return Vec::new();
        }
        let mut visited = Vec::new();
        let mut stack = vec![storage.child as usize];
        let mut seen = std::collections::HashSet::new();
        while let Some(idx) = stack.pop() {
            if idx >= self.entries.len() || !seen.insert(idx) {
                continue;
            }
            visited.push(idx);
            let entry = &self.entries[idx];
            if entry.left != NOSTREAM {
                stack.push(entry.left as usize);
            }
            if entry.right != NOSTREAM {
                stack.push(entry.right as usize);
            }
        }
        visited
    }

    fn read_stream(&self, entry: &DirEntry) -> Result<Vec<u8>, ParseError> {
        if entry.stream_size > MAX_DOC_EXPANDED_BYTES {
            return Err(ParseError::Limit);
        }
        if entry.stream_size == 0 {
            return Ok(Vec::new());
        }
        let mut data = if entry.stream_size < self.mini_cutoff && !self.mini_stream.is_empty() {
            read_mini_chain(
                &self.mini_stream,
                self.mini_sector_size,
                &self.mini_fat,
                entry.start_sector,
                entry.stream_size,
            )?
        } else {
            read_chain(
                self.bytes,
                self.sector_size,
                &self.fat,
                entry.start_sector,
                entry.stream_size.max(self.sector_size as u64),
            )?
        };
        let target = entry.stream_size as usize;
        if data.len() > target {
            data.truncate(target);
        }
        Ok(data)
    }
}

pub(super) fn read(
    bytes: &[u8],
    output: &mut TextOutput,
    mut tables: Option<&mut TableSink>,
) -> Result<HwpOutcome, ParseError> {
    let cfb = Cfb::open(bytes)?;
    let root_children = cfb.children_of(0);

    let header_entry = root_children
        .iter()
        .filter_map(|&idx| cfb.entries.get(idx))
        .find(|entry| entry.obj_type == 2 && entry.name.eq_ignore_ascii_case("FileHeader"))
        .ok_or_else(|| ParseError::Part("FileHeader".into()))?;
    let header_bytes = cfb.read_stream(header_entry)?;
    if header_bytes.len() < 40 || !header_bytes.starts_with(HWP_SIGNATURE) {
        return Err(ParseError::Part("HWP FileHeader signature".into()));
    }
    let flags = le_u32(&header_bytes, 36)?;
    let compressed = (flags & 0x01) != 0;
    let encrypted = (flags & 0x02) != 0;
    let distribution = (flags & 0x04) != 0;
    if encrypted {
        return Err(ParseError::Unsupported(
            "password-protected HWP document".into(),
        ));
    }
    if distribution {
        return Err(ParseError::Unsupported(
            "distribution-only HWP document".into(),
        ));
    }

    let body_idx = root_children
        .iter()
        .copied()
        .find(|&idx| {
            cfb.entries.get(idx).is_some_and(|entry| {
                entry.obj_type == 1 && entry.name.eq_ignore_ascii_case("BodyText")
            })
        })
        .ok_or_else(|| ParseError::Part("BodyText".into()))?;

    let mut sections: Vec<(u32, &DirEntry)> = cfb
        .children_of(body_idx)
        .into_iter()
        .filter_map(|idx| {
            let entry = cfb.entries.get(idx)?;
            if entry.obj_type != 2 {
                return None;
            }
            let order = section_number(&entry.name)?;
            Some((order, entry))
        })
        .collect();
    sections.sort_by_key(|(order, _)| *order);
    if sections.is_empty() {
        return Err(ParseError::Part("BodyText/Section0".into()));
    }

    let mut outcome = HwpOutcome {
        sections: sections.len(),
        ..HwpOutcome::default()
    };

    for (number, entry) in sections {
        let raw = cfb.read_stream(entry)?;
        let remaining = MAX_DOC_EXPANDED_BYTES.saturating_sub(outcome.expanded_bytes);
        let decoded = if compressed {
            inflate_bounded(&raw, remaining)?
        } else if raw.len() as u64 > remaining {
            return Err(ParseError::Limit);
        } else {
            raw
        };
        outcome.expanded_bytes += decoded.len() as u64;
        let mut found = tables.is_some().then(|| SectionTables::new(number));
        if !extract_section_records(&decoded, output, &mut outcome, found.as_mut()) {
            outcome.damaged_sections += 1;
        }
        if let (Some(sink), Some(found)) = (tables.as_deref_mut(), found) {
            found.finish(sink);
        }
    }

    Ok(outcome)
}

fn section_number(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let digits = lower.strip_prefix("section")?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

fn inflate_bounded(raw: &[u8], limit: u64) -> Result<Vec<u8>, ParseError> {
    let mut decoder = DeflateDecoder::new(raw);
    let mut out = Vec::new();
    let mut limited = (&mut decoder).take(limit.saturating_add(1));
    limited
        .read_to_end(&mut out)
        .map_err(|_| ParseError::Part("HWP compressed section".into()))?;
    if out.len() as u64 > limit {
        return Err(ParseError::Limit);
    }
    Ok(out)
}

fn extract_section_records(
    data: &[u8],
    output: &mut TextOutput,
    outcome: &mut HwpOutcome,
    mut tables: Option<&mut SectionTables>,
) -> bool {
    let mut pos = 0usize;
    while pos + 4 <= data.len() {
        let header = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        pos += 4;
        let tag_id = (header & 0x3FF) as u16;
        let level = ((header >> 10) & 0x3FF) as u16;
        let mut size = ((header >> 20) & 0xFFF) as usize;
        if size == 0xFFF {
            if pos + 4 > data.len() {
                return false;
            }
            size = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                as usize;
            pos += 4;
        }
        let Some(end) = pos.checked_add(size) else {
            return false;
        };
        if end > data.len() {
            return false;
        }
        let payload = &data[pos..end];
        let text = (tag_id == HWPTAG_PARA_TEXT).then(|| decode_hwp_para_text(payload));
        if let Some(tables) = tables.as_deref_mut() {
            tables.record(tag_id, level, payload, text.as_deref());
        }
        if let Some(text) = text {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                if outcome.paragraphs != 0 {
                    output.push("\n\n");
                }
                output.push(trimmed);
                outcome.paragraphs += 1;
            }
        }
        pos = end;
    }
    pos == data.len()
}

fn decode_hwp_para_text(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    let mut idx = 0usize;
    while idx + 1 < bytes.len() {
        let code = u16::from_le_bytes([bytes[idx], bytes[idx + 1]]);
        idx += 2;
        // WHY: tabs and field ends take eight units and repeat their code in the last one.
        if matches!(code, 4..=9 | 19..=20)
            && bytes.get(idx + 12..idx + 14) == Some(&code.to_le_bytes())
        {
            idx += 14;
        }
        match code {
            0 => {}
            1..=3 | 11..=12 | 14..=18 | 21..=23 => {
                idx = idx.saturating_add(14);
            }
            9 => units.push(u16::from(b'\t')),
            10 | 13 => units.push(u16::from(b'\n')),
            24 => units.push(u16::from(b'-')),
            30 | 31 => units.push(u16::from(b' ')),
            4..=8 | 19..=20 | 25..=29 => {}
            _ => units.push(code),
        }
    }
    String::from_utf16_lossy(&units)
}

fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn sector_slice(bytes: &[u8], sector_size: usize, sid: u32) -> Result<&[u8], ParseError> {
    let offset = (sid as usize + 1)
        .checked_mul(sector_size)
        .ok_or(ParseError::Limit)?;
    let end = offset.checked_add(sector_size).ok_or(ParseError::Limit)?;
    bytes
        .get(offset..end)
        .ok_or_else(|| ParseError::Part("HWP sector bounds".into()))
}

fn read_chain(
    bytes: &[u8],
    sector_size: usize,
    fat: &[u32],
    start: u32,
    max_bytes: u64,
) -> Result<Vec<u8>, ParseError> {
    let mut out = Vec::new();
    let mut sid = start;
    let mut steps = 0usize;
    while sid != ENDOFCHAIN && sid != FREESECT {
        if steps >= MAX_CHAIN_STEPS {
            return Err(ParseError::Limit);
        }
        steps += 1;
        let slice = sector_slice(bytes, sector_size, sid)?;
        if (out.len() as u64).saturating_add(slice.len() as u64)
            > max_bytes.saturating_add(sector_size as u64)
        {
            return Err(ParseError::Limit);
        }
        out.extend_from_slice(slice);
        sid = *fat
            .get(sid as usize)
            .ok_or_else(|| ParseError::Part("HWP FAT chain".into()))?;
    }
    Ok(out)
}

fn read_mini_chain(
    mini_stream: &[u8],
    mini_sector_size: usize,
    mini_fat: &[u32],
    start: u32,
    max_bytes: u64,
) -> Result<Vec<u8>, ParseError> {
    let mut out = Vec::new();
    let mut sid = start;
    let mut steps = 0usize;
    while sid != ENDOFCHAIN && sid != FREESECT {
        if steps >= MAX_CHAIN_STEPS {
            return Err(ParseError::Limit);
        }
        steps += 1;
        let offset = (sid as usize)
            .checked_mul(mini_sector_size)
            .ok_or(ParseError::Limit)?;
        let end = offset
            .checked_add(mini_sector_size)
            .ok_or(ParseError::Limit)?;
        let slice = mini_stream
            .get(offset..end)
            .ok_or_else(|| ParseError::Part("HWP mini stream bounds".into()))?;
        if (out.len() as u64).saturating_add(slice.len() as u64)
            > max_bytes.saturating_add(mini_sector_size as u64)
        {
            return Err(ParseError::Limit);
        }
        out.extend_from_slice(slice);
        sid = *mini_fat
            .get(sid as usize)
            .ok_or_else(|| ParseError::Part("HWP mini FAT chain".into()))?;
    }
    Ok(out)
}

fn le_u16(bytes: &[u8], offset: usize) -> Result<u16, ParseError> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| ParseError::Part("HWP u16 bounds".into()))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn le_u32(bytes: &[u8], offset: usize) -> Result<u32, ParseError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| ParseError::Part("HWP u32 bounds".into()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn le_u64(bytes: &[u8], offset: usize) -> Result<u64, ParseError> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| ParseError::Part("HWP u64 bounds".into()))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}
