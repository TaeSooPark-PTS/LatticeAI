use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use std::cell::RefCell;

/// An XML element with its text, for the notations that are written in XML.
#[derive(Debug, Default)]
pub(crate) struct Element {
    /// The name without its prefix.
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// The text directly inside this element.
    pub text: String,
}

/// Deepest nesting that is read, which keeps the recursion over a tree small.
pub(super) const MAX_LEVELS: usize = 128;

pub(crate) fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

impl Element {
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|child| child.name == name)
    }

    /// Reads one element of an HTML page. Missing end tags are closed as a browser would.
    pub fn from_html(source: &str) -> Option<Self> {
        let sink = tokenize(source, Builder::default());
        if sink.too_deep {
            return None;
        }
        let mut open = sink.open;
        close(&mut open, 1);
        open.pop()?.children.into_iter().next()
    }
}

/// Folds open elements into their parents until `depth` are left.
fn close(open: &mut Vec<Element>, depth: usize) {
    while open.len() > depth {
        if let (Some(done), Some(parent)) = (open.pop(), open.last_mut()) {
            parent.children.push(done);
        }
    }
}

struct Builder {
    open: Vec<Element>,
    too_deep: bool,
}

impl Default for Builder {
    fn default() -> Self {
        Self {
            open: vec![Element::default()],
            too_deep: false,
        }
    }
}

trait Reader {
    fn token(&mut self, token: Token);
}

struct Sink<R>(RefCell<R>);

impl<R: Reader> TokenSink for Sink<R> {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        self.0.borrow_mut().token(token);
        TokenSinkResult::Continue
    }
}

fn tokenize<R: Reader>(source: &str, reader: R) -> R {
    let input = BufferQueue::default();
    input.push_back(source.into());
    let tokenizer = Tokenizer::new(Sink(RefCell::new(reader)), Default::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.into_inner()
}

impl Reader for Builder {
    fn token(&mut self, token: Token) {
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag => {
                if self.open.len() > MAX_LEVELS {
                    self.too_deep = true;
                    return;
                }
                let element = Element {
                    name: local(&tag.name).to_string(),
                    attributes: tag
                        .attrs
                        .iter()
                        .map(|attr| (local(&attr.name.local).to_string(), attr.value.to_string()))
                        .collect(),
                    ..Element::default()
                };
                self.open.push(element);
                if tag.self_closing {
                    let depth = self.open.len() - 1;
                    close(&mut self.open, depth);
                }
            }
            Token::TagToken(tag) => {
                let name = local(&tag.name);
                let found = self.open.iter().rposition(|element| element.name == name);
                if let Some(at) = found.filter(|at| *at > 0) {
                    close(&mut self.open, at);
                }
            }
            Token::CharacterTokens(text) => {
                if let Some(element) = self.open.last_mut() {
                    element.text.push_str(&text);
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct PlainText(String);

impl Reader for PlainText {
    fn token(&mut self, token: Token) {
        match token {
            Token::CharacterTokens(text) => self.0.push_str(&text),
            Token::TagToken(tag) => {
                if matches!(
                    &*tag.name,
                    "p" | "div"
                        | "li"
                        | "td"
                        | "th"
                        | "tr"
                        | "br"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "dd"
                        | "dt"
                ) {
                    self.0.push('\n');
                }
            }
            _ => {}
        }
    }
}

/// The text of a piece of an HTML page, with a new line at each block.
pub(super) fn html_text(source: &str) -> String {
    let mut output = String::new();
    // WHY: a line break in HTML source is a space, only block tags start a line.
    let source = source.replace(['\n', '\r', '\t'], " ");
    output.push_str(&tokenize(&source, PlainText::default()).0);
    output
}
