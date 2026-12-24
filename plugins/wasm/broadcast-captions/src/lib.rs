pub struct Cue<'a> {
    pub start_frame: u64,
    pub end_frame: u64,
    pub text: &'a str,
}
fn line_break(text: &[char], width: usize, vtt: bool) -> Option<usize> {
    let mut visible = 0;
    let mut space = None;
    let mut i = 0;
    while i < text.len() {
        if vtt {
            match &text[i..] {
                ['<', '/', 'i' | 'b', '>', ..] => {
                    i += 4;
                    continue;
                }
                ['<', 'i' | 'b', '>', ..] if visible < width => {
                    i += 3;
                    continue;
                }
                _ => (),
            }
        }
        if text[i] == ' ' && i > 0 {
            space = Some(i);
        }
        if visible == width {
            return Some(space.unwrap_or(i));
        }
        visible += 1;
        i += 1;
    }
    None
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
        let mut lines = vec![];
        let mut rest = chars.as_slice();
        while let Some(at) = line_break(rest, width, vtt) {
            lines.push(rest[..at].iter().collect::<String>());
            rest = &rest[at..];
            rest = rest.strip_prefix(&[' ']).unwrap_or(rest);
        }
        lines.push(rest.iter().collect());
        let body = lines
            .join("\n")
            .replace('&', if vtt { "&amp;" } else { "&" })
            .replace('<', if vtt { "&lt;" } else { "<" })
            .replace('>', if vtt { "&gt;" } else { ">" });
        let body = if vtt {
            body.replace("&lt;i&gt;", "<i>")
                .replace("&lt;/i&gt;", "</i>")
                .replace("&lt;b&gt;", "<b>")
                .replace("&lt;/b&gt;", "</b>")
        } else {
            body
        };
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            time(a),
            time(b),
            body
        ))
    }
    if !cues.is_empty() {
        out.pop();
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

pub fn pop_on(lines: &[&str]) -> Option<Vec<[u8; 2]>> {
    if lines.is_empty() || lines.len() > 2 {
        return None;
    }
    let mut out = vec![[0x94, 0x20]; 2];
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() || line.len() > 32 {
            return None;
        }
        let row = if i + 1 == lines.len() {
            [0x94, 0xe0]
        } else {
            [0x94, 0x40]
        };
        out.extend([row; 2]);
        out.extend(cea608_pairs(line)?);
    }
    out.extend([[0x94, 0x2f]; 2]);
    Some(out)
}
#[test]
fn captions() {
    let pairs = pop_on(&["one", "two"]).unwrap();
    assert!(pairs.iter().flatten().all(|b| b.count_ones() % 2 == 1));
    assert!(pop_on(&["a", "b", "c"]).is_none());
}
