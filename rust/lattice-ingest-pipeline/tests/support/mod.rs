use std::io::{Cursor, Write};

use flate2::write::DeflateEncoder;
use flate2::Compression;
use zip::write::SimpleFileOptions;

const SECTOR: usize = 512;
const PER_FAT: usize = SECTOR / 4;
const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FREESECT: u32 = 0xFFFF_FFFF;
const FATSECT: u32 = 0xFFFF_FFFD;
const NOSTREAM: u32 = 0xFFFF_FFFF;

pub const FLAG_COMPRESSED: u32 = 0x01;
pub const FLAG_ENCRYPTED: u32 = 0x02;
pub const FLAG_DISTRIBUTION: u32 = 0x04;

pub fn para_record(text: &str) -> Vec<u8> {
    let payload: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    record(67, &payload)
}

pub fn record(tag: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    if payload.len() >= 0xFFF {
        let header = u32::from(tag) | (0xFFF << 20);
        out.extend_from_slice(&header.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    } else {
        let header = u32::from(tag) | ((payload.len() as u32) << 20);
        out.extend_from_slice(&header.to_le_bytes());
    }
    out.extend_from_slice(payload);
    out
}

/// A record nested `level` deep.
pub fn record_at(level: u32, tag: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = record(tag, payload);
    let header = u32::from_le_bytes([out[0], out[1], out[2], out[3]]) | (level << 10);
    out[..4].copy_from_slice(&header.to_le_bytes());
    out
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// The place of a cell as `(row, col, row_span, col_span, text)`.
pub type HwpCell<'a> = (u16, u16, u16, u16, &'a str);

/// A table control at `level`. `inside` holds more records for the last cell.
pub fn hwp_table(level: u32, caption: &str, cells: &[HwpCell<'_>], inside: &[u8]) -> Vec<u8> {
    let mut out = record_at(level, 71, b" lbt\0\0\0\0");
    if !caption.is_empty() {
        out.extend(record_at(level + 1, 72, &[1, 0, 0, 0, 0, 0, 0, 0]));
        out.extend(record_at(level + 1, 66, &[0; 22]));
        out.extend(record_at(level + 2, 67, &utf16(caption)));
    }
    out.extend(record_at(level + 1, 77, &[0; 18]));
    for (row, col, rows, cols, text) in cells {
        let mut list = vec![1, 0, 0, 0, 0, 0, 0, 0];
        for value in [col, row, cols, rows] {
            list.extend(value.to_le_bytes());
        }
        list.resize(47, 0);
        out.extend(record_at(level + 1, 72, &list));
        out.extend(record_at(level + 1, 66, &[0; 22]));
        out.extend(record_at(level + 2, 67, &utf16(text)));
    }
    out.extend(inside);
    out
}

pub fn section(paragraphs: &[&str]) -> Vec<u8> {
    paragraphs
        .iter()
        .flat_map(|text| para_record(text))
        .collect()
}

pub fn deflate(raw: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(raw).expect("deflate");
    encoder.finish().expect("deflate finish")
}

struct Entry {
    name: String,
    obj_type: u8,
    left: u32,
    right: u32,
    child: u32,
    start: u32,
    size: u32,
}

fn dir_entry(entry: &Entry) -> Vec<u8> {
    let mut out = vec![0u8; 128];
    let utf16: Vec<u16> = entry
        .name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    for (index, unit) in utf16.iter().enumerate() {
        out[index * 2..index * 2 + 2].copy_from_slice(&unit.to_le_bytes());
    }
    out[64..66].copy_from_slice(&((utf16.len() * 2) as u16).to_le_bytes());
    out[66] = entry.obj_type;
    out[68..72].copy_from_slice(&entry.left.to_le_bytes());
    out[72..76].copy_from_slice(&entry.right.to_le_bytes());
    out[76..80].copy_from_slice(&entry.child.to_le_bytes());
    out[116..120].copy_from_slice(&entry.start.to_le_bytes());
    out[120..124].copy_from_slice(&entry.size.to_le_bytes());
    out
}

fn sectors_for(len: usize) -> usize {
    len.div_ceil(SECTOR).max(1)
}

pub fn hwp(flags: u32, sections: &[Vec<u8>]) -> Vec<u8> {
    let mut header = vec![0u8; 256];
    header[..17].copy_from_slice(b"HWP Document File");
    header[32..36].copy_from_slice(&0x0500_0000u32.to_le_bytes());
    header[36..40].copy_from_slice(&flags.to_le_bytes());
    let bodies: Vec<Vec<u8>> = sections
        .iter()
        .map(|raw| {
            if flags & FLAG_COMPRESSED != 0 {
                deflate(raw)
            } else {
                raw.clone()
            }
        })
        .collect();
    let mut streams: Vec<(String, Vec<u8>)> = vec![("FileHeader".into(), header)];
    for (index, body) in bodies.into_iter().enumerate() {
        streams.push((format!("Section{index}"), body));
    }
    let entry_count = 3 + sections.len();
    let dir_len = entry_count * 128;
    let data_sectors: usize = sectors_for(dir_len)
        + streams
            .iter()
            .map(|(_, data)| sectors_for(data.len()))
            .sum::<usize>();
    let mut fat_sectors = 1usize;
    while fat_sectors * PER_FAT < fat_sectors + data_sectors {
        fat_sectors += 1;
    }
    assert!(
        fat_sectors <= 109,
        "synthetic corpus exceeds the header DIFAT"
    );
    let mut fat = vec![FREESECT; fat_sectors * PER_FAT];
    for slot in fat.iter_mut().take(fat_sectors) {
        *slot = FATSECT;
    }
    let mut next = fat_sectors;
    let mut chain = |len: usize, fat: &mut Vec<u32>| -> u32 {
        let start = next;
        let count = sectors_for(len);
        for offset in 0..count {
            let sid = start + offset;
            fat[sid] = if offset + 1 == count {
                ENDOFCHAIN
            } else {
                (sid + 1) as u32
            };
        }
        next += count;
        start as u32
    };
    let dir_start = chain(dir_len, &mut fat);
    let starts: Vec<u32> = streams
        .iter()
        .map(|(_, data)| chain(data.len(), &mut fat))
        .collect();
    let mut entries = vec![
        Entry {
            name: "Root Entry".into(),
            obj_type: 5,
            left: NOSTREAM,
            right: NOSTREAM,
            child: 1,
            start: ENDOFCHAIN,
            size: 0,
        },
        Entry {
            name: "FileHeader".into(),
            obj_type: 2,
            left: NOSTREAM,
            right: 2,
            child: NOSTREAM,
            start: starts[0],
            size: streams[0].1.len() as u32,
        },
        Entry {
            name: "BodyText".into(),
            obj_type: 1,
            left: NOSTREAM,
            right: NOSTREAM,
            child: if sections.is_empty() { NOSTREAM } else { 3 },
            start: 0,
            size: 0,
        },
    ];
    for index in 0..sections.len() {
        entries.push(Entry {
            name: streams[index + 1].0.clone(),
            obj_type: 2,
            left: NOSTREAM,
            right: if index + 1 < sections.len() {
                (index + 4) as u32
            } else {
                NOSTREAM
            },
            child: NOSTREAM,
            start: starts[index + 1],
            size: streams[index + 1].1.len() as u32,
        });
    }
    let mut head = vec![0u8; SECTOR];
    head[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    head[24..26].copy_from_slice(&0x003Eu16.to_le_bytes());
    head[26..28].copy_from_slice(&3u16.to_le_bytes());
    head[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes());
    head[30..32].copy_from_slice(&9u16.to_le_bytes());
    head[32..34].copy_from_slice(&6u16.to_le_bytes());
    head[44..48].copy_from_slice(&(fat_sectors as u32).to_le_bytes());
    head[48..52].copy_from_slice(&dir_start.to_le_bytes());
    head[56..60].copy_from_slice(&0u32.to_le_bytes());
    head[60..64].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
    head[68..72].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
    for slot in 0..109 {
        let value = if slot < fat_sectors {
            slot as u32
        } else {
            FREESECT
        };
        head[76 + slot * 4..80 + slot * 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut out = head;
    for value in &fat {
        out.extend_from_slice(&value.to_le_bytes());
    }
    let pad = |out: &mut Vec<u8>, data: &[u8]| {
        out.extend_from_slice(data);
        let padded = sectors_for(data.len()) * SECTOR;
        out.resize(out.len() + padded - data.len(), 0);
    };
    let directory: Vec<u8> = entries.iter().flat_map(dir_entry).collect();
    pad(&mut out, &directory);
    for (_, data) in &streams {
        pad(&mut out, data);
    }
    out
}

pub fn hwpx_section(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<hs:sec xmlns:hs=\"http://www.hancom.co.kr/hwpml/2011/section\" \
xmlns:hp=\"http://www.hancom.co.kr/hwpml/2011/paragraph\">{body}</hs:sec>"
    )
}

pub fn hwpx_paragraph(text: &str) -> String {
    format!("<hp:p><hp:run><hp:t>{text}</hp:t></hp:run></hp:p>")
}

pub fn hwpx_cell(text: &str, col: usize, row: usize, col_span: usize) -> String {
    format!(
        "<hp:tc><hp:cellAddr colAddr=\"{col}\" rowAddr=\"{row}\"/>\
<hp:cellSpan colSpan=\"{col_span}\" rowSpan=\"1\"/>{}</hp:tc>",
        hwpx_paragraph(text)
    )
}

pub fn hwpx(sections: &[String], extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("mimetype", SimpleFileOptions::default())
        .expect("mimetype");
    writer.write_all(b"application/hwp+zip").expect("write");
    for (index, xml) in sections.iter().enumerate() {
        writer
            .start_file(
                format!("Contents/section{index}.xml"),
                SimpleFileOptions::default(),
            )
            .expect("section");
        writer.write_all(xml.as_bytes()).expect("write");
    }
    for (name, body) in extra {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("extra");
        writer.write_all(body).expect("write");
    }
    writer.finish().expect("finish").into_inner()
}
