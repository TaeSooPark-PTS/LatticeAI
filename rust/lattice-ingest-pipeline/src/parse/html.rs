use std::cell::RefCell;

use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};

use super::tables::{html::PageTables, TableSink};
use super::TextOutput;

pub(super) fn read(bytes: &[u8], output: &mut TextOutput, sink: Option<&mut TableSink>) {
    let input = BufferQueue::default();
    input.push_back(
        lattice_text::legacy::decode_text(bytes)
            .text
            .as_ref()
            .into(),
    );
    let tokenizer = Tokenizer::new(
        Sink(RefCell::new(HtmlText::new(output.limit, sink.is_some()))),
        Default::default(),
    );
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    let page = tokenizer.sink.0.into_inner();
    *output = page.output;
    if let (Some(sink), Some(tables)) = (sink, page.tables) {
        tables.finish(sink);
    }
}

struct Sink(RefCell<HtmlText>);

struct HtmlText {
    output: TextOutput,
    skipped: usize,
    heading: bool,
    head: bool,
    line_breaks: usize,
    horizontal: TextOutput,
    ending_space: bool,
    tables: Option<PageTables>,
}

impl HtmlText {
    fn new(limit: usize, tables: bool) -> Self {
        Self {
            output: TextOutput::with_limit(limit),
            skipped: 0,
            heading: false,
            head: false,
            line_breaks: 0,
            horizontal: TextOutput::with_limit(limit),
            ending_space: false,
            tables: tables.then(PageTables::default),
        }
    }
    fn push(&mut self, text: &str) {
        for ch in text.chars() {
            match ch {
                '\n' => {
                    self.horizontal.content.clear();
                    self.horizontal.chars = 0;
                    self.ending_space = false;
                    self.line_breaks = (self.line_breaks + 1).min(2);
                }
                ch if ch.is_whitespace() => {
                    if self.output.chars != 0 || self.line_breaks != 0 {
                        self.horizontal.push(ch.encode_utf8(&mut [0; 4]));
                        self.ending_space = ch == ' ';
                    }
                }
                ch => {
                    if self.output.chars != 0 {
                        self.output.repeat("\n", self.line_breaks);
                        self.output.join(&self.horizontal);
                    }
                    self.line_breaks = 0;
                    self.horizontal.content.clear();
                    self.horizontal.chars = 0;
                    self.ending_space = false;
                    self.output.push(ch.encode_utf8(&mut [0; 4]));
                }
            }
        }
    }

    fn data(&mut self, text: &str) {
        if self.skipped != 0 || (self.head && !self.heading) {
            return;
        }
        if let Some(tables) = &mut self.tables {
            tables.data(text);
        }
        if self.heading {
            self.push(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        } else {
            for ch in text.chars() {
                if matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{b}') {
                    if !self.ending_space {
                        self.push(" ");
                    }
                } else {
                    self.push(ch.encode_utf8(&mut [0; 4]));
                }
            }
        }
    }
}

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut text = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) => {
                let name = tag.name.as_ref();
                let start = tag.kind == TagKind::StartTag;
                if matches!(name, "script" | "style" | "noscript" | "template" | "svg") {
                    if start && !tag.self_closing {
                        text.skipped += 1;
                        if name == "script" {
                            return TokenSinkResult::RawData(RawKind::ScriptData);
                        }
                        if name == "style" {
                            return TokenSinkResult::RawData(RawKind::Rawtext);
                        }
                    } else if !start {
                        text.skipped = text.skipped.saturating_sub(1);
                    }
                } else if name == "head" {
                    text.head = start;
                } else {
                    if start
                        && (name == "body"
                            || matches!(
                                name,
                                "p" | "div"
                                    | "section"
                                    | "article"
                                    | "header"
                                    | "footer"
                                    | "nav"
                                    | "aside"
                                    | "main"
                                    | "ul"
                                    | "ol"
                                    | "li"
                                    | "table"
                                    | "tr"
                                    | "td"
                                    | "th"
                                    | "blockquote"
                                    | "pre"
                                    | "code"
                                    | "span"
                                    | "a"
                                    | "h1"
                                    | "h2"
                                    | "h3"
                                    | "h4"
                                    | "h5"
                                    | "h6"
                                    | "form"
                                    | "figure"
                                    | "dl"
                            ))
                    {
                        text.head = false;
                    }
                    if text.skipped == 0 {
                        if let Some(tables) = &mut text.tables {
                            tables.tag(&tag);
                        }
                        match name {
                            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "title" => {
                                text.push("\n\n");
                                text.heading = start && !tag.self_closing;
                                if start {
                                    let level = if name == "title" {
                                        1
                                    } else {
                                        usize::from(name.as_bytes()[1] - b'0')
                                    };
                                    text.push(&("#".repeat(level) + " "));
                                }
                            }
                            "li" if start => text.push("\n- "),
                            "td" | "th" if start => text.push("\t"),
                            "p" | "div" | "section" | "article" | "header" | "footer" | "nav"
                            | "aside" | "main" | "ul" | "ol" | "table" | "tr" | "blockquote"
                            | "pre" | "form" | "figure" | "figcaption" | "dl" | "dt" | "dd"
                            | "hr" | "br" => text.push("\n"),
                            _ => {}
                        }
                    }
                }
            }
            Token::CharacterTokens(data) => text.data(&data),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}
