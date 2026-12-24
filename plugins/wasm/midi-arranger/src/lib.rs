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

pub fn progression(tonic: u8, degrees: &[u8], broken: bool) -> Option<Vec<u8>> {
    use midly::{Format, Header, MetaMessage, Timing, TrackEvent};
    let mut smf = Smf::new(Header::new(
        Format::SingleTrack,
        Timing::Metrical(480.into()),
    ));
    let mut track = vec![];
    let scale = [0, 2, 4, 5, 7, 9, 11];
    for &degree in degrees {
        if !(1..=7).contains(&degree) || tonic > 108 {
            return None;
        }
        for i in 0..3 {
            let d = usize::from(degree) - 1 + i * 2;
            let key = (tonic + scale[d % 7] + 12 * (d / 7) as u8).into();
            track.push(TrackEvent {
                delta: 0.into(),
                kind: TrackEventKind::Midi {
                    channel: 0.into(),
                    message: MidiMessage::NoteOn {
                        key,
                        vel: 90.into(),
                    },
                },
            });
            if broken {
                track.push(TrackEvent {
                    delta: 640.into(),
                    kind: TrackEventKind::Midi {
                        channel: 0.into(),
                        message: MidiMessage::NoteOff { key, vel: 0.into() },
                    },
                })
            }
        }
        if !broken {
            for i in 0..3 {
                let d = usize::from(degree) - 1 + i * 2;
                let key = (tonic + scale[d % 7] + 12 * (d / 7) as u8).into();
                track.push(TrackEvent {
                    delta: if i == 0 { 1920.into() } else { 0.into() },
                    kind: TrackEventKind::Midi {
                        channel: 0.into(),
                        message: MidiMessage::NoteOff { key, vel: 0.into() },
                    },
                });
            }
        }
    }
    track.push(TrackEvent {
        delta: 0.into(),
        kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
    });
    smf.tracks.push(track);
    let mut bytes = vec![];
    smf.write_std(&mut bytes).ok()?;
    Some(bytes)
}
#[test]
fn harmony() {
    let sequence = [1, 5, 6, 4];
    let a = progression(60, &sequence, false).unwrap();
    assert_eq!(a, progression(60, &sequence, false).unwrap());
    assert_ne!(a, progression(60, &sequence, true).unwrap());
    assert_eq!(Smf::parse(&a).unwrap().tracks[0].len(), 25);
}

pub fn swing(sketch: &mut Sketch, percent: u8) -> Option<()> {
    let midly::Timing::Metrical(ppq) = sketch.smf.header.timing else {
        return None;
    };
    let beat = u64::from(ppq.as_int());
    if beat < 2 || !(50..=75).contains(&percent) {
        return None;
    }
    let split = beat / 2;
    let target = beat * u64::from(percent) / 100;
    for track in &mut sketch.smf.tracks {
        let mut time = 0;
        let mut prev = 0;
        for event in track {
            time += u64::from(event.delta.as_int());
            let phase = time % beat;
            let next = time - phase
                + if phase <= split {
                    phase * target / split
                } else {
                    target + (phase - split) * (beat - target) / (beat - split)
                };
            let delta = next.checked_sub(prev)?;
            if delta >= 1 << 28 {
                return None;
            }
            event.delta = (delta as u32).into();
            prev = next
        }
    }
    Some(())
}
#[test]
fn swing_timing() {
    let data = progression(60, &[1], true).unwrap();
    let mut song = arrange(&data, String::new(), 0, (1, 1)).unwrap();
    swing(&mut song, 65).unwrap();
    assert_eq!(song.smf.tracks[0][1].delta.as_int(), 688);
    assert_eq!(
        song.smf.tracks[0]
            .iter()
            .map(|e| e.delta.as_int())
            .sum::<u32>(),
        1920
    );
}
#[test]
fn multitrack_meter_tempo_roundtrip() {
    use midly::{Format, MetaMessage as M, TrackEvent};
    let bytes = progression(60, &[1, 4, 5], false).unwrap();
    let mut song = Smf::parse(&bytes).unwrap();
    song.header.format = Format::Parallel;
    let first = song.tracks[0].clone();
    for ch in [1u8, 2, 9] {
        let mut part = first.clone();
        for event in &mut part {
            if let TrackEventKind::Midi { channel, .. } = &mut event.kind {
                *channel = ch.into()
            }
        }
        song.tracks.push(part)
    }
    song.tracks.insert(
        0,
        [
            (0, M::Tempo(500000.into())),
            (0, M::TimeSignature(4, 2, 24, 8)),
            (1920, M::Tempo(400000.into())),
            (0, M::TimeSignature(3, 2, 24, 8)),
            (2880, M::EndOfTrack),
        ]
        .into_iter()
        .map(|(d, m)| TrackEvent {
            delta: d.into(),
            kind: TrackEventKind::Meta(m),
        })
        .collect(),
    );
    let mut raw = vec![];
    song.write_std(&mut raw).unwrap();
    let out = render(&arrange(&raw, String::new(), 0, (1, 1)).unwrap()).unwrap();
    let decoded = Smf::parse(&out).unwrap();
    assert_eq!(decoded.header, song.header);
    assert_eq!(decoded.tracks, song.tracks)
}
