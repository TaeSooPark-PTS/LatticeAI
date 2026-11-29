use std::fmt;

use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, RenderError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderFormat {
    Docx,
    Xlsx,
    Pptx,
    Pdf,
}

impl RenderFormat {
    pub const ALL: [RenderFormat; 4] = [
        RenderFormat::Docx,
        RenderFormat::Xlsx,
        RenderFormat::Pptx,
        RenderFormat::Pdf,
    ];

    pub fn extension(self) -> &'static str {
        match self {
            RenderFormat::Docx => "docx",
            RenderFormat::Xlsx => "xlsx",
            RenderFormat::Pptx => "pptx",
            RenderFormat::Pdf => "pdf",
        }
    }

    pub fn mime_type(self) -> &'static str {
        match self {
            RenderFormat::Docx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            RenderFormat::Xlsx => {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            }
            RenderFormat::Pptx => {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            }
            RenderFormat::Pdf => "application/pdf",
        }
    }

    pub fn from_extension(extension: &str) -> Option<RenderFormat> {
        let normalized = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        RenderFormat::ALL
            .into_iter()
            .find(|format| format.extension() == normalized)
    }
}

impl fmt::Display for RenderFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.extension())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    NotImplemented(RenderFormat),
    InvalidInput(String),
    Encoding(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenderError::NotImplemented(format) => {
                write!(f, "native {format} rendering is not implemented")
            }
            RenderError::InvalidInput(detail) => write!(f, "invalid render input: {detail}"),
            RenderError::Encoding(detail) => write!(f, "render encoding failed: {detail}"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<std::io::Error> for RenderError {
    fn from(error: std::io::Error) -> Self {
        RenderError::Encoding(error.to_string())
    }
}

impl From<zip::result::ZipError> for RenderError {
    fn from(error: zip::result::ZipError) -> Self {
        RenderError::Encoding(error.to_string())
    }
}

impl From<quick_xml::Error> for RenderError {
    fn from(error: quick_xml::Error) -> Self {
        RenderError::Encoding(error.to_string())
    }
}

impl From<ttf_parser::FaceParsingError> for RenderError {
    fn from(error: ttf_parser::FaceParsingError) -> Self {
        RenderError::InvalidInput(error.to_string())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSection {
    pub heading: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Cell {
    Number(f64),
    Text(String),
    Empty,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slide {
    pub title: String,
    pub bullets: Vec<String>,
}

pub fn render_docx(_title: &str, _body: &str, _sections: &[DocSection]) -> Result<Vec<u8>> {
    Err(RenderError::NotImplemented(RenderFormat::Docx))
}

pub fn render_xlsx(_sheet_name: &str, _rows: &[Vec<Cell>]) -> Result<Vec<u8>> {
    Err(RenderError::NotImplemented(RenderFormat::Xlsx))
}

pub fn render_pptx(_title: &str, _slides: &[Slide]) -> Result<Vec<u8>> {
    Err(RenderError::NotImplemented(RenderFormat::Pptx))
}

pub fn render_pdf(_title: &str, _body: &str) -> Result<Vec<u8>> {
    Err(RenderError::NotImplemented(RenderFormat::Pdf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stub_reports_its_own_format_as_not_implemented() {
        assert_eq!(
            render_docx("t", "b", &[DocSection::default()]),
            Err(RenderError::NotImplemented(RenderFormat::Docx))
        );
        assert_eq!(
            render_xlsx("Sheet1", &[vec![Cell::Number(1.0)]]),
            Err(RenderError::NotImplemented(RenderFormat::Xlsx))
        );
        assert_eq!(
            render_pptx("t", &[Slide::default()]),
            Err(RenderError::NotImplemented(RenderFormat::Pptx))
        );
        assert_eq!(
            render_pdf("t", "b"),
            Err(RenderError::NotImplemented(RenderFormat::Pdf))
        );
    }

    #[test]
    fn formats_round_trip_through_their_extension() {
        for format in RenderFormat::ALL {
            assert_eq!(
                RenderFormat::from_extension(format.extension()),
                Some(format)
            );
            assert!(!format.mime_type().is_empty());
        }
        assert_eq!(
            RenderFormat::from_extension(".PDF"),
            Some(RenderFormat::Pdf)
        );
        assert_eq!(RenderFormat::from_extension("txt"), None);
    }

    #[test]
    fn cells_deserialize_from_plain_json_values() {
        let row: Vec<Cell> = serde_json::from_str(r#"[1.5, "name", null]"#).expect("parse row");
        assert_eq!(
            row,
            vec![
                Cell::Number(1.5),
                Cell::Text("name".to_string()),
                Cell::Empty
            ]
        );
    }

    #[test]
    fn errors_render_a_readable_message() {
        assert_eq!(
            RenderError::NotImplemented(RenderFormat::Xlsx).to_string(),
            "native xlsx rendering is not implemented"
        );
        assert!(RenderError::InvalidInput("x".into())
            .to_string()
            .contains('x'));
        assert!(RenderError::Encoding("y".into()).to_string().contains('y'));
        let io: RenderError = std::io::Error::other("disk").into();
        assert_eq!(io, RenderError::Encoding("disk".to_string()));
        let font: RenderError = ttf_parser::FaceParsingError::UnknownMagic.into();
        assert!(matches!(font, RenderError::InvalidInput(_)));
    }
}
