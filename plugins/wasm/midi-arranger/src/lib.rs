use midly::{MidiMessage, Smf, TrackEventKind};
pub struct Sketch<'a> {
    pub smf: Smf<'a>,
    pub graph_note: String,
}
pub fn arrange<'a>(
    bytes: &'a [u8],
    note: String,
    semitones: i8,
    stretch: (u32, u32),
) -> Option<Sketch<'a>> {
    let mut smf = Smf::parse(bytes).ok()?;
    let (n, d) = stretch;
    if n == 0 || d == 0 {
        return None;
    }
    for track in &mut smf.tracks {
        let mut carry = 0;
        for e in track {
            let ticks = u64::from(e.delta.as_int()) * u64::from(n) + carry;
            let scaled = ticks / u64::from(d);
            carry = ticks % u64::from(d);
            if scaled >= 1 << 28 {
                return None;
            }
            e.delta = (scaled as u32).into();
            if let TrackEventKind::Midi {
                channel,
                message:
                    MidiMessage::NoteOn { key, .. }
                    | MidiMessage::NoteOff { key, .. }
                    | MidiMessage::Aftertouch { key, .. },
            } = &mut e.kind
            {
                if channel.as_int() != 9 {
                    let k = i16::from(key.as_int()) + i16::from(semitones);
                    if !(0..128).contains(&k) {
                        return None;
                    }
                    *key = (k as u8).into();
                }
            }
        }
    }
    Some(Sketch {
        smf,
        graph_note: note,
    })
}
pub fn render(s: &Sketch) -> Option<Vec<u8>> {
    let mut data = vec![];
    s.smf.write_std(&mut data).ok()?;
    Some(data)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let bytes =
            b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x0c\0\x90\x3c\x40\x60\x80\x3c\0\0\xff\x2f\0";
        let s = arrange(bytes, String::new(), 2, (1, 2)).unwrap();
        let data = render(&s).unwrap();
        assert_eq!(data[24], 62);
        assert_eq!(data[26], 48);
        assert_eq!(render(&s).unwrap(), data);
    }
}
