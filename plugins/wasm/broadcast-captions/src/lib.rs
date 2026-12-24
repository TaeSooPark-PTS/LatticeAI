pub struct Cue<'a> {
    pub start_frame: u64,
    pub end_frame: u64,
    pub text: &'a str,
}
pub fn export(
    cues: &[Cue],
    rate: (u32, u32),
    width: usize,
    max_cps: u32,
    vtt: bool,
) -> Option<(String, Vec<usize>)> {
    let (n, d) = rate;
    if n == 0 || d == 0 || width == 0 {
        return None;
    }
    let millis =
        |f: u64| (u128::from(f) * 1000 * u128::from(d) + u128::from(n) / 2) / u128::from(n);
    let time = |t: u128| {
        format!(
            "{:02}:{:02}:{:02}{}{:03}",
            t / 3600000,
            t / 60000 % 60,
            t / 1000 % 60,
            if vtt { '.' } else { ',' },
            t % 1000
        )
    };
    let mut out = if vtt {
        "WEBVTT\n\n".to_owned()
    } else {
        String::new()
    };
    let mut warnings = vec![];
    for (i, c) in cues.iter().enumerate() {
        let a = millis(c.start_frame);
        let b = millis(c.end_frame);
        if b <= a {
            return None;
        }
        let chars: Vec<_> = c
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .collect();
        if chars.is_empty() {
            return None;
        }
        if chars.len() as u128 * 1000 > (b - a) * u128::from(max_cps) {
            warnings.push(i)
        }
        let body = chars
            .chunks(width)
            .map(|ch| ch.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            time(a),
            time(b),
            body
        ))
    }
    Some((out, warnings))
}
pub fn cea608_pairs(text: &str) -> Option<Vec<[u8; 2]>> {
    if !text.bytes().all(|b| b.is_ascii_graphic() || b == 32) {
        return None;
    }
    let parity = |b: u8| {
        if b.count_ones().is_multiple_of(2) {
            b | 128
        } else {
            b
        }
    };
    Some(
        text.as_bytes()
            .chunks(2)
            .map(|p| [parity(p[0]), parity(p.get(1).copied().unwrap_or_default())])
            .collect(),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let (s, w) = export(
            &[Cue {
                start_frame: 30000,
                end_frame: 30030,
                text: "안녕하세요",
            }],
            (30000, 1001),
            3,
            3,
            true,
        )
        .unwrap();
        assert!(s.contains("00:16:41.000"));
        assert_eq!(w, [0]);
        assert_eq!(cea608_pairs("A").unwrap()[0], [193, 128]);
    }
}
