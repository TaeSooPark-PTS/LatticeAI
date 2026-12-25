//! Texts of open pages, as the extension of a browser reports them.
//!
//! The extension only sends a page after a person turned that on in the browser, and nothing is
//! kept before an administrator turned the source on here.

use lattice_base::store::perception::{Kind, Source};
use serde::Deserialize;

use super::filter;
use super::watch::{Observation, Outcome};

/// A page longer than this is refused. The extension cuts it before.
const MOST_BYTES: usize = 64 * 1024;
const MOST_PIECES: usize = 12;
const PIECE_CHARS: usize = 600;
const SHORTEST_LINE: usize = 3;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// The browser, such as `chrome` or `firefox`.
    pub browser: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    pub text: String,
    /// Whether the window keeps no history.
    #[serde(default)]
    pub private: bool,
}

impl Page {
    pub fn is_too_long(&self) -> bool {
        self.browser.len() > 64
            || self.url.len() > 8 * 1024
            || self.title.len() > 4 * 1024
            || self.text.len() > MOST_BYTES
    }

    /// The host of a page that may be read at all.
    fn host(&self) -> Option<&str> {
        let rest = ["https://", "http://"]
            .iter()
            .find_map(|scheme| self.url.strip_prefix(scheme))?;
        let host = rest.split(['/', '?', '#']).next()?;
        (!host.is_empty() && !host.contains('@')).then_some(host)
    }

    /// Short pieces of the text without the lines that hold anything like a secret.
    fn pieces(&self) -> Vec<String> {
        let mut pieces: Vec<String> = Vec::new();
        let mut open = String::new();
        let title = filter::clean(Source::Browser, &self.title);
        let lines = self.text.lines().filter_map(|line| {
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            (line.chars().count() >= SHORTEST_LINE)
                .then(|| filter::clean(Source::Browser, &line))
                .flatten()
        });
        for line in title.into_iter().chain(lines) {
            let line: String = line.chars().take(PIECE_CHARS).collect();
            if !open.is_empty() && open.chars().count() + line.chars().count() > PIECE_CHARS {
                pieces.push(std::mem::take(&mut open));
                if pieces.len() == MOST_PIECES {
                    return pieces;
                }
            }
            if !open.is_empty() {
                open.push('\n');
            }
            open.push_str(&line);
        }
        if !open.is_empty() {
            pieces.push(open);
        }
        pieces
    }
}

impl Observation {
    /// Keeps what may be kept of an open page, and tells how many pieces that were.
    pub fn opened(&self, page: &Page) -> Result<(Outcome, usize), String> {
        if !self.settings().browser {
            return Ok(("off", 0));
        }
        let (outcome, kept) = self.keep_page(page)?;
        self.mark(Source::Browser, outcome);
        Ok((outcome, kept))
    }

    fn keep_page(&self, page: &Page) -> Result<(Outcome, usize), String> {
        if self.is_stopped() {
            return Ok(("stopped", 0));
        }
        let Some(host) = page.host() else {
            return Ok(("excluded", 0));
        };
        if page.private
            || self.is_off_limits(&page.browser, &page.title)
            || self.is_off_limits(host, "")
        {
            return Ok(("excluded", 0));
        }
        let app = format!("{} ({host})", page.browser);
        let mut kept = 0;
        for piece in page.pieces() {
            match self.keep(Source::Browser, Kind::Text, &app, &piece)? {
                "kept" => kept += 1,
                "off" => return Ok(("off", kept)),
                _ => {}
            }
        }
        Ok((if kept > 0 { "kept" } else { "nothing" }, kept))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(url: &str, text: &str) -> Page {
        Page {
            browser: "chrome".into(),
            url: url.into(),
            title: "Trip".into(),
            text: text.into(),
            private: false,
        }
    }

    #[test]
    fn a_line_with_a_secret_is_left_out_and_the_rest_stays() {
        let page = page(
            "https://a.example/x",
            "The train leaves at 9\nyour password is hunter2\n\nPlatform 4",
        );
        assert_eq!(page.pieces(), ["Trip\nThe train leaves at 9\nPlatform 4"]);
    }

    #[test]
    fn long_pages_are_cut_into_a_few_pieces() {
        let line = "a line of a very long page about trains";
        let long = (0..5_000)
            .map(|n| format!("{line} {n}\n"))
            .collect::<String>();
        let pieces = page("https://a.example", &long).pieces();
        assert_eq!(pieces.len(), MOST_PIECES);
        assert!(pieces
            .iter()
            .all(|piece| piece.chars().count() <= PIECE_CHARS + 1));
    }

    #[test]
    fn only_ordinary_addresses_have_a_host() {
        assert_eq!(page("https://a.example/x?y", "").host(), Some("a.example"));
        for url in [
            "file:///etc/passwd",
            "chrome://settings",
            "https://a@b.example/",
            "https://",
        ] {
            assert_eq!(page(url, "").host(), None, "{url}");
        }
    }
}
