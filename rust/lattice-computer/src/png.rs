use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use lattice_harness_api::{HarnessError, HarnessResult};

use lattice_control_core::frame::Frame;

const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

fn crc_table() -> [u32; 256] {
    std::array::from_fn(|index| {
        let mut value = index as u32;
        for _ in 0..8 {
            value = if value & 1 == 1 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
        }
        value
    })
}

pub fn crc32(parts: &[&[u8]]) -> u32 {
    let table = crc_table();
    let mut crc = 0xFFFF_FFFFu32;
    for part in parts {
        for byte in *part {
            crc = table[((crc ^ u32::from(*byte)) & 0xFF) as usize] ^ (crc >> 8);
        }
    }
    crc ^ 0xFFFF_FFFF
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
}

pub fn encode(frame: &Frame) -> HarnessResult<Vec<u8>> {
    let row = frame.width as usize * 4;
    let mut raw = Vec::with_capacity((row + 1) * frame.height as usize);
    for line in frame.rgba.chunks_exact(row) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder
        .write_all(&raw)
        .map_err(|error| HarnessError::internal(format!("png deflate failed: {error}")))?;
    let compressed = encoder
        .finish()
        .map_err(|error| HarnessError::internal(format!("png deflate failed: {error}")))?;
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&frame.width.to_be_bytes());
    header.extend_from_slice(&frame.height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = Vec::with_capacity(compressed.len() + 64);
    out.extend_from_slice(&SIGNATURE);
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &compressed);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::ZlibDecoder;
    use std::io::Read;

    #[test]
    fn crc_matches_the_reference_vector() {
        assert_eq!(crc32(&[b"123456789"]), 0xCBF4_3926);
    }

    #[test]
    fn encoded_png_round_trips_through_inflate() {
        let frame = Frame::solid(3, 2, [1, 2, 3, 255]);
        let bytes = encode(&frame).expect("encode");
        assert_eq!(&bytes[..8], &SIGNATURE);
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(
            u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            3
        );
        let idat_len = u32::from_be_bytes([bytes[33], bytes[34], bytes[35], bytes[36]]) as usize;
        assert_eq!(&bytes[37..41], b"IDAT");
        let mut raw = Vec::new();
        ZlibDecoder::new(&bytes[41..41 + idat_len])
            .read_to_end(&mut raw)
            .expect("inflate");
        assert_eq!(raw.len(), 2 * (1 + 3 * 4));
        assert_eq!(&raw[1..5], &[1, 2, 3, 255]);
        assert!(bytes.ends_with(&[0xAE, 0x42, 0x60, 0x82]));
    }
}
