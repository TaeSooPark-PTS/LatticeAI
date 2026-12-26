use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;

use super::*;
use crate::parse::parse_document_bytes;
use crate::DocIR;

fn sources(text: &str, markup: Markup) -> Vec<String> {
    let formulas = extract_math(text, markup);
    let mut rebuilt = String::new();
    let mut last = 0;
    for math in &formulas {
        let (start, end) = math.place.range;
        assert_eq!(&text[start..end], math.source);
        rebuilt.push_str(&text[last..start]);
        rebuilt.push_str(&math.source);
        last = end;
    }
    rebuilt.push_str(&text[last..]);
    assert_eq!(rebuilt, text);
    formulas.into_iter().map(|math| math.source).collect()
}

#[test]
fn markdown_formulas_are_found_but_prices_and_code_are_not() {
    let text = "Energy $E=mc^2$ costs $5 and $10.\n\n$$\n\\int_0^1 x\n$$\n\n`$code$` and ``a ` $b$``\n\n```\n$x$\n```\n\n```math\na+b\n```\n\nEscaped \\$x$ and \\(y\\), \\[z\\] $`w`$ \\begin{align}a&=b\\end{align}\n<math><mi>q</mi></math> $\\text{a $b$ c}$";
    assert_eq!(
        sources(text, Markup::Markdown),
        [
            "$E=mc^2$",
            "$$\n\\int_0^1 x\n$$",
            "```math\na+b\n```",
            "\\(y\\)",
            "\\[z\\]",
            "$`w`$",
            "\\begin{align}a&=b\\end{align}",
            "<math><mi>q</mi></math>",
            "$\\text{a $b$ c}$",
        ]
    );
    assert!(sources("$x and\n\ny$ 가격은 $5 ~ $7", Markup::Markdown).is_empty());
}

#[test]
fn tex_formulas_are_found_outside_comments_and_verbatim() {
    let text = "\\newcommand{\\R}{$r$}\n\\begin{document}\nA $ x $ % $no$\n\\verb|$v$| \\begin{verbatim}$n$\\end{verbatim}\n\\begin{equation}\\label{eq:a} a = b \\end{equation} 50\\% \\$ $$c$$\n\\end{document}";
    assert_eq!(
        sources(text, Markup::Tex),
        [
            "$ x $",
            "\\begin{equation}\\label{eq:a} a = b \\end{equation}",
            "$$c$$"
        ]
    );
    let formulas = extract_math(text, Markup::Tex);
    assert_eq!(formulas[1].label.as_deref(), Some("eq:a"));
    assert_eq!(
        (formulas[1].latex.as_str(), formulas[1].display),
        ("a=b", true)
    );
}

#[test]
fn html_math_is_found_outside_comments_and_scripts() {
    let text = "<!-- <math>a</math> --><script>'<math>'</script><p>값 <MATH display='block'><mi>x</mi></MATH></p><m:math><m:mi>y</m:mi></m:math><math><mi>open";
    let found = sources(text, Markup::Html);
    assert_eq!(found.len(), 2);
    let formulas = extract_math(text, Markup::Html);
    assert!(formulas[0].display);
    assert_eq!(formulas[1].latex, "y");
}

#[test]
fn random_text_never_breaks_the_scanner() {
    const PARTS: &[&str] = &[
        "$",
        "$$",
        "\\(",
        "\\)",
        "\\[",
        "\\]",
        "`",
        "```",
        "\n",
        "\n\n",
        "\\",
        "{",
        "}",
        "a",
        " ",
        "가",
        "%",
        "\\begin{align}",
        "\\end{align}",
        "<math>",
        "</math>",
        "<!--",
        "-->",
        "\\verb|",
        "|",
        "~~~",
        "math",
        "<",
        "5",
        "<mi>",
        "\\begin{verbatim}",
        "여기서 ",
        "는 ",
        "is the ",
    ];
    let mut random = Random(5);
    for _ in 0..30_000 {
        let length = random.below(14);
        let text: String = (0..length).map(|_| random.pick(PARTS)).collect();
        for markup in [Markup::Tex, Markup::Markdown, Markup::Html] {
            sources(&text, markup);
        }
    }
    let started = std::time::Instant::now();
    for part in PARTS {
        let long = part.repeat(300_000 / part.len());
        for markup in [Markup::Tex, Markup::Markdown, Markup::Html] {
            let _ = extract_math(&long, markup);
        }
    }
    let _ = extract_math(&"$a{ ".repeat(80_000), Markup::Markdown);
    let _ = extract_math(&"where $a$ is the b ".repeat(10_000), Markup::Markdown);
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}

const OMML: &str = r#"<m:oMath><m:nary><m:naryPr><m:chr m:val="∑"/><m:limLoc m:val="undOvr"/></m:naryPr><m:sub><m:r><m:t>i=1</m:t></m:r></m:sub><m:sup><m:r><m:t>1</m:t></m:r><m:r><w:rPr/><m:t>0</m:t></m:r></m:sup><m:e><m:sSub><m:e><m:r><m:t>a</m:t></m:r></m:e><m:sub><m:r><m:t>i</m:t></m:r></m:sub></m:sSub></m:e></m:nary><m:r><m:t>=</m:t></m:r><m:f><m:num><m:r><m:t>1</m:t></m:r></m:num><m:den><m:rad><m:radPr><m:degHide m:val="1"/></m:radPr><m:deg/><m:e><m:r><m:t>𝑥</m:t></m:r></m:e></m:rad></m:den></m:f></m:oMath>"#;

fn docx(body: &str, footnotes: Option<&str>) -> Vec<u8> {
    let document = format!("<w:document><w:body>{body}</w:body></w:document>");
    let mut parts = vec![
        ("[Content_Types].xml", "<Types/>".to_string()),
        (
            "_rels/.rels",
            r#"<Relationships><Relationship Id="a" Type="x/officeDocument" Target="word/document.xml"/></Relationships>"#.to_string(),
        ),
        ("word/document.xml", document),
    ];
    if let Some(footnotes) = footnotes {
        parts.push((
            "word/_rels/document.xml.rels",
            r#"<Relationships><Relationship Id="f" Type="x/footnotes" Target="footnotes.xml"/></Relationships>"#.to_string(),
        ));
        parts.push(("word/footnotes.xml", footnotes.to_string()));
    }
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in parts {
        writer
            .start_file(name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(body.as_bytes()).expect("body");
    }
    writer.finish().expect("package").into_inner()
}

fn formulas(name: &str, bytes: &[u8]) -> Vec<Math> {
    parse_document_bytes(name, bytes)
        .expect("readable")
        .expect("supported")
        .blocks
        .iter()
        .filter_map(DocIR::as_math)
        .cloned()
        .collect()
}

#[test]
fn word_formulas_follow_the_tables_with_their_place_and_source() {
    let body = format!(
        "<w:p><w:r><w:t>서론</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>칸</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><m:oMathPara>{OMML}</m:oMathPara></w:p><w:p><w:r><w:t xml:space=\"preserve\">여기서 </w:t></w:r><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath><w:r><w:t>는 전체 길이이다.</w:t></w:r><w:del><m:oMath><m:r><m:t>gone</m:t></m:r></m:oMath></w:del></w:p>"
    );
    let notes = "<w:footnotes><w:p><m:oMath><m:r><m:t>n</m:t></m:r></m:oMath></w:p></w:footnotes>";
    let bytes = docx(&body, Some(notes));
    let parsed = parse_document_bytes("a.docx", &bytes)
        .expect("readable")
        .expect("supported");
    assert!(matches!(
        parsed.blocks.as_slice(),
        [
            DocIR::Table(_),
            DocIR::Math(_),
            DocIR::Math(_),
            DocIR::Math(_)
        ]
    ));
    let found = formulas("a.docx", &bytes);
    assert_eq!(found[0].latex, r"\sum_{i=1}^{10}a_{i}=\frac{1}{\sqrt{x}}");
    assert_eq!(found[0].source, OMML);
    assert!(found[0].display && !found[1].display);
    assert_eq!(
        (found[0].place.paragraph, found[1].place.paragraph),
        (Some(2), Some(3))
    );
    assert_eq!(found[0].meanings[0].symbol, "x");
    assert_eq!(found[0].meanings[0].meaning, "전체 길이");
    assert_eq!(found[2].place.part.as_deref(), Some("word/footnotes.xml"));
    for math in &found {
        stable(&math.tree, &math.source);
        let block = DocIR::Math(math.clone());
        let text = serde_json::to_string(&block).expect("json");
        assert_eq!(serde_json::from_str::<DocIR>(&text).expect("block"), block);
    }
}

#[test]
fn every_office_structure_is_read() {
    let run = |text: &str| format!("<m:r><m:t>{text}</m:t></m:r>");
    let e = |text: &str| format!("<m:e>{}</m:e>", run(text));
    for (source, expected) in [
        (
            format!("<m:d><m:dPr><m:begChr m:val=\"[\"/><m:endChr m:val=\"\"/></m:dPr>{}{}</m:d>", e("a"), e("b")),
            r"\left[a|b\right.",
        ),
        (
            format!("<m:func><m:fName>{}</m:fName>{}</m:func>", run("sin"), e("x")),
            r"\sin x",
        ),
        (
            format!("<m:limLow>{}<m:lim>{}</m:lim></m:limLow>", e("lim"), run("n→∞")),
            r"\lim_{n\to\infty}",
        ),
        (format!("<m:acc>{}</m:acc>", e("x")), r"\hat{x}"),
        (
            format!("<m:bar><m:barPr><m:pos m:val=\"top\"/></m:barPr>{}</m:bar>", e("x")),
            r"\overline{x}",
        ),
        (
            format!("<m:m><m:mr>{}{}</m:mr></m:m>", e("a"), e("b")),
            r"\begin{matrix}a&b\end{matrix}",
        ),
        (
            format!("<m:eqArr>{}{}</m:eqArr>", e("a"), e("b")),
            r"\begin{aligned}a\\b\end{aligned}",
        ),
        (
            format!("<m:nary><m:naryPr><m:supHide m:val=\"1\"/></m:naryPr><m:sub>{}</m:sub><m:sup/>{}</m:nary>", run("D"), e("f")),
            r"\int_{D}f",
        ),
        (
            format!("<m:sPre><m:sub>{}</m:sub><m:sup>{}</m:sup>{}</m:sPre>", run("6"), run("14"), e("C")),
            "{}_{6}^{14}C",
        ),
        (
            "<m:r><m:rPr><m:sty m:val=\"b\"/></m:rPr><m:t>v</m:t></m:r><m:r><m:rPr><m:nor/></m:rPr><m:t> 또는 </m:t></m:r><m:r><m:rPr><m:sty m:val=\"p\"/></m:rPr><m:t>kg</m:t></m:r>".into(),
            r"\mathbf{v}\text{ 또는 }\mathrm{kg}",
        ),
    ] {
        let bytes = docx(&format!("<w:p><m:oMath>{source}</m:oMath></w:p>"), None);
        let found = formulas("a.docx", &bytes);
        assert_eq!(found[0].latex, expected, "{source}");
        assert_eq!(found[0].notes, []);
        stable(&found[0].tree, &source);
    }
}

#[test]
fn lost_parts_and_formulas_are_stated() {
    let bytes = docx("<w:p/>", Some("<w:footnotes><w:p>"));
    let found = formulas("a.docx", &bytes);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].notes, [MathNote::Unreadable]);
    assert_eq!(found[0].place.part.as_deref(), Some("word/footnotes.xml"));
    let deep = format!(
        "<m:oMath>{}{}</m:oMath>",
        "<m:e>".repeat(200),
        "</m:e>".repeat(200)
    );
    let page = format!("<math>{}</math>", "<mrow>".repeat(200));
    let found = formulas("a.html", page.as_bytes());
    assert_eq!(found[0].notes, [MathNote::Unreadable]);
    assert_eq!(found[0].source, page);
    assert!(parse_document_bytes("a.docx", &docx(&deep, None)).is_err());
}
