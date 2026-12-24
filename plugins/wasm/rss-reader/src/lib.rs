use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, PartialEq)]
pub enum TrustLabel {
    WebContent,
}
pub struct Article {
    pub title: String,
    pub excerpt: String,
    pub topics: BTreeSet<String>,
    pub sources: BTreeSet<String>,
    pub trust: TrustLabel,
}
pub type Digest = BTreeMap<String, Article>;
fn plain(input: &str) -> String {
    let mut tag = false;
    let mut out = String::new();
    for c in input.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag && !c.is_control() => out.push(c),
            _ => (),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn digest(feeds: &[&str], interests: &[&str]) -> Option<Digest> {
    let mut out = Digest::new();
    for xml in feeds {
        let doc = roxmltree::Document::parse(xml).ok()?;
        for item in doc
            .descendants()
            .filter(|n| n.has_tag_name("item") || n.has_tag_name("entry"))
        {
            let field = |names: &[&str]| {
                item.children()
                    .find(|n| n.is_element() && names.contains(&n.tag_name().name()))
            };
            let title = plain(field(&["title"])?.text()?);
            let excerpt = plain(
                field(&["summary", "description", "content"])
                    .and_then(|n| n.text())
                    .unwrap_or_default(),
            )
            .chars()
            .take(280)
            .collect::<String>();
            let key = title
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>();
            if key.is_empty() {
                continue;
            }
            let text = format!("{title} {excerpt}").to_lowercase();
            let topics = interests
                .iter()
                .filter(|t| !t.is_empty() && text.contains(&t.to_lowercase()))
                .map(|t| t.to_string());
            let article = out.entry(key).or_insert_with(|| Article {
                title,
                excerpt,
                topics: BTreeSet::new(),
                sources: BTreeSet::new(),
                trust: TrustLabel::WebContent,
            });
            article.topics.extend(topics);
            if let Some(link) =
                field(&["link"]).and_then(|n| n.attribute("href").or_else(|| n.text()))
            {
                let url = link.split(['?', '#']).next()?.trim();
                if url.starts_with("https://") && !url.contains(['@', '<', '>', ' ']) {
                    article.sources.insert(url.to_owned());
                }
            }
        }
    }
    Some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let d=digest(&["<rss><item><title>Rust!</title><link>https://example.org/a?utm=x</link><description><![CDATA[<img src='tracker'>story]]></description></item></rss>","<feed><entry><title>rust</title><link href='javascript:x'/></entry></feed>"],&["rust"]).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d["rust"].excerpt, "story");
        assert_eq!(
            d["rust"].sources,
            BTreeSet::from(["https://example.org/a".into()])
        );
        assert!(d["rust"].topics.contains("rust"));
    }
}
