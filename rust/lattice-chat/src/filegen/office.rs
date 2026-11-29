use lattice_agent::content::sanitize::ext_of;
use lattice_render::{Cell, RenderFormat, Slide};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Text,
    Rendered(RenderFormat),
}

pub(crate) fn classify(target: &str) -> Target {
    RenderFormat::from_extension(&ext_of(target)).map_or(Target::Text, Target::Rendered)
}

pub(crate) fn validate(format: RenderFormat, text: &str) -> Result<(), String> {
    match format {
        RenderFormat::Pptx => parse::<Vec<Slide>>(text).map(|_| ()),
        RenderFormat::Xlsx => parse::<Vec<Vec<Cell>>>(text).map(|_| ()),
        RenderFormat::Pdf | RenderFormat::Docx => Ok(()),
    }
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| format!("invalid document data: {error}"))
}

pub(crate) async fn render(
    format: RenderFormat,
    filename: &str,
    text: &str,
) -> Result<Vec<u8>, String> {
    let title = std::path::Path::new(filename)
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or(filename)
        .to_owned();
    let text = text.to_owned();
    tokio::task::spawn_blocking(move || {
        match format {
            RenderFormat::Docx => lattice_render::render_docx("", &text, &[]),
            RenderFormat::Pdf => lattice_render::render_pdf("", &text),
            RenderFormat::Xlsx => {
                lattice_render::render_xlsx(&title, &parse::<Vec<Vec<Cell>>>(&text)?)
            }
            RenderFormat::Pptx => lattice_render::render_pptx(&title, &parse::<Vec<Slide>>(&text)?),
        }
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(crate) fn render_failed(lang: &str, target: &str, detail: &str) -> String {
    if lang == "en" {
        format!("{target} could not be built as a real document: {detail}")
    } else {
        format!("{target} 파일을 진짜 문서로 만들지 못했습니다: {detail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn all_document_formats_render_without_a_worker() {
        for (name, format, text, magic) in [
            ("report.docx", RenderFormat::Docx, "내용", "PK"),
            ("report.PDF", RenderFormat::Pdf, "Document", "%PDF"),
            (
                "sheet.xlsx",
                RenderFormat::Xlsx,
                r#"[["Revenue",100]]"#,
                "PK",
            ),
            (
                "deck.pptx",
                RenderFormat::Pptx,
                r#"[{"title":"Results","bullets":["Growth"]}]"#,
                "PK",
            ),
        ] {
            assert_eq!(classify(name), Target::Rendered(format));
            assert!(render(format, name, text)
                .await
                .unwrap()
                .starts_with(magic.as_bytes()));
        }
        assert_eq!(classify("note.md"), Target::Text);
        assert_eq!(classify("noext"), Target::Text);
    }
}
