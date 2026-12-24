//! Draws a trace as an SVG picture.

use std::fmt::Write;

use crate::clock::millis;
use crate::text::short;

/// A line of the picture.
pub struct Bar<'t> {
    pub depth: usize,
    pub service: usize,
    pub label: &'t str,
    pub service_name: &'t str,
    /// Nanoseconds since the start of the trace.
    pub start: u64,
    pub end: u64,
    pub failed: bool,
    pub critical: Vec<(u64, u64)>,
}

const COLORS: [&str; 10] = [
    "#4e79a7", "#f28e2b", "#59a14f", "#b07aa1", "#76b7b2", "#edc948", "#9c755f", "#ff9da7",
    "#5b6abf", "#86bc5f",
];
const WIDTH: f64 = 1_200.0;
const LEFT: f64 = 340.0;
const ROW: usize = 22;
const TOP: usize = 34;

/// Letters that mean something in XML, or that it does not allow.
fn clean(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => clean.push_str("&amp;"),
            '<' => clean.push_str("&lt;"),
            '>' => clean.push_str("&gt;"),
            '"' => clean.push_str("&quot;"),
            letter if letter.is_control() || matches!(letter, '\u{FFFE}' | '\u{FFFF}') => {
                clean.push(' ');
            }
            letter => clean.push(letter),
        }
    }
    clean
}

fn duration(nanos: u64) -> String {
    match nanos {
        0..1_000 => format!("{nanos} ns"),
        1_000..1_000_000 => format!("{} µs", nanos / 1_000),
        1_000_000..10_000_000_000 => format!("{:.1} ms", nanos as f64 / 1e6),
        _ => format!("{:.1} s", nanos as f64 / 1e9),
    }
}

/// A distance between lines that is easy to count with.
fn step(total: u64) -> u64 {
    let wanted = (total / 6).max(1);
    let mut unit = 1;
    while unit * 10 <= wanted {
        unit *= 10;
    }
    [1, 2, 5, 10]
        .iter()
        .map(|times| times * unit)
        .find(|step| *step >= wanted)
        .unwrap_or(unit * 10)
}

pub fn draw(title: &str, total: u64, bars: &[Bar<'_>]) -> String {
    let height = TOP + bars.len() * ROW + 12;
    let total = total.max(1);
    let x = |at: u64| LEFT + at as f64 / total as f64 * (WIDTH - LEFT - 70.0);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {WIDTH} {height}\" width=\"{WIDTH}\" height=\"{height}\" role=\"img\" font-family=\"system-ui, sans-serif\" font-size=\"12\">\n<title>{}</title>\n<style>.g{{fill:#fff}}.t{{fill:#222}}.m{{fill:#666}}.l{{stroke:#ddd}}.c{{fill:#222}}.f{{fill:#c62828}}@media (prefers-color-scheme:dark){{.g{{fill:#1b1b1d}}.t{{fill:#eee}}.m{{fill:#aaa}}.l{{stroke:#3a3a3d}}.c{{fill:#fff}}.f{{fill:#ff6b6b}}}}</style>\n<rect class=\"g\" width=\"100%\" height=\"100%\"/>\n",
        clean(title)
    );
    let step = step(total);
    for line in 0..=total / step {
        let at = x(line * step);
        put(
            &mut svg,
            format_args!(
                "<line class=\"l\" x1=\"{at:.1}\" x2=\"{at:.1}\" y1=\"24\" y2=\"{height}\"/><text class=\"m\" x=\"{at:.1}\" y=\"18\" text-anchor=\"middle\">{}</text>\n",
                duration(line * step)
            ),
        );
    }
    for (place, bar) in bars.iter().enumerate() {
        let y = TOP + place * ROW;
        let indent = 8.0 + bar.depth.min(12) as f64 * 12.0;
        let color = COLORS[bar.service % COLORS.len()];
        let (from, to) = (x(bar.start.min(total)), x(bar.end.min(total)));
        let wide = (to - from).max(2.0);
        let most = ((LEFT - indent - 14.0) / 6.6) as usize;
        let tone = if bar.failed { "f" } else { "t" };
        let mark = if bar.failed { "⚠ " } else { "" };
        let after = to.max(from + 2.0) + 5.0;
        put(
            &mut svg,
            format_args!(
                "<g><title>{} · {} · {} ms, from {} ms</title><circle cx=\"{:.1}\" cy=\"{}\" r=\"4\" fill=\"{color}\"/><text class=\"{tone}\" x=\"{:.1}\" y=\"{}\">{mark}{}</text><rect x=\"{from:.1}\" y=\"{}\" width=\"{wide:.1}\" height=\"13\" rx=\"2\" fill=\"{color}\"/>",
                clean(bar.service_name),
                clean(bar.label),
                millis(bar.end - bar.start),
                millis(bar.start),
                indent,
                y + 9,
                indent + 9.0,
                y + 13,
                clean(&short(bar.label, most.saturating_sub(2))),
                y + 1,
            ),
        );
        for (start, end) in &bar.critical {
            let (from, to) = (x((*start).min(total)), x((*end).min(total)));
            put(
                &mut svg,
                format_args!(
                    "<rect class=\"c\" x=\"{from:.1}\" y=\"{}\" width=\"{:.1}\" height=\"3\"/>",
                    y + 15,
                    (to - from).max(1.0)
                ),
            );
        }
        put(
            &mut svg,
            format_args!(
                "<text class=\"m\" x=\"{after:.1}\" y=\"{}\" font-size=\"11\">{}</text></g>\n",
                y + 12,
                duration(bar.end - bar.start)
            ),
        );
    }
    svg.push_str("</svg>\n");
    svg
}

fn put(svg: &mut String, part: std::fmt::Arguments<'_>) {
    // WHY: writing to a text cannot fail.
    let _ = svg.write_fmt(part);
}
