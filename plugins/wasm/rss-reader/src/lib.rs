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
        let Ok(doc) = roxmltree::Document::parse(xml) else {
            continue;
        };
        for item in doc
            .descendants()
            .filter(|n| n.has_tag_name("item") || n.has_tag_name("entry"))
        {
            let field = |names: &[&str]| {
                item.children()
                    .find(|n| n.is_element() && names.contains(&n.tag_name().name()))
            };
            let Some(title) = field(&["title"]).and_then(|n| n.text()) else {
                continue;
            };
            let title = plain(title);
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
            if let Some(link) = item
                .children()
                .filter(|n| {
                    n.has_tag_name("link") && matches!(n.attribute("rel"), None | Some("alternate"))
                })
                .min_by_key(|n| n.attribute("rel").is_none())
                .and_then(|n| n.attribute("href").or_else(|| n.text()))
            {
                let url = link.split('#').next()?.trim();
                let mut clean = url.to_owned();
                if let Some((base, q)) = url.split_once('?') {
                    let params = q
                        .split('&')
                        .filter(|s| {
                            let k = s.split('=').next().unwrap_or_default().to_ascii_lowercase();
                            !k.starts_with("utm_")
                                && !matches!(k.as_str(), "utm" | "fbclid" | "gclid" | "msclkid")
                        })
                        .collect::<Vec<_>>()
                        .join("&");
                    clean = base.into();
                    if !params.is_empty() {
                        clean.push('?');
                        clean.push_str(&params)
                    }
                }
                let url = clean.as_str();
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

pub fn clustered(feeds: &[&str], interests: &[&str]) -> Option<Digest> {
    let mut result = Digest::new();
    for (key, article) in digest(feeds, interests)? {
        let tokens = |s: &str| {
            s.split_whitespace()
                .map(str::to_lowercase)
                .collect::<BTreeSet<_>>()
        };
        let a = tokens(&article.title);
        if let Some(target) = result.values_mut().find(|other| {
            let b = tokens(&other.title);
            !article.sources.is_disjoint(&other.sources)
                || a.len() >= 4 && a.intersection(&b).count() * 5 >= a.union(&b).count() * 4
        }) {
            target.sources.extend(article.sources);
            target.topics.extend(article.topics);
            if target.excerpt.len() < article.excerpt.len() {
                target.excerpt = article.excerpt
            }
        } else {
            result.insert(key, article);
        }
    }
    Some(result)
}
#[test]
fn similar() {
    let d=clustered(&["<rss><item><title>new local tool release</title></item><item><title>new local tool release today</title></item></rss>"],&["today"]).unwrap();
    assert_eq!(d.len(), 1);
    assert!(d.values().next().unwrap().topics.contains("today"));
}
#[test]
fn isolated() {
    assert_eq!(
        digest(
            &["<", "<feed><entry/><entry><title>ok</title></entry></feed>"],
            &[]
        )
        .unwrap()
        .len(),
        1
    );
}

pub fn issues(xml: &str) -> Vec<String> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return vec!["invalid XML".into()];
    };
    doc.descendants()
        .filter(|n| n.has_tag_name("item") || n.has_tag_name("entry"))
        .enumerate()
        .filter(|(_, n)| {
            !n.children()
                .any(|c| c.has_tag_name("title") && c.text().is_some_and(|s| !plain(s).is_empty()))
        })
        .map(|(i, _)| format!("missing title at item {i}"))
        .collect()
}
