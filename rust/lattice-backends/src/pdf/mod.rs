pub mod extract;
pub mod install;
pub mod tables;
pub mod text;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_base::resource::engines::{EmbeddedSlot, Loaded};
use lattice_harness_api::engine::{Engine, EngineId};
use lattice_harness_api::perception::{
    DocumentParseRequest, DocumentParser, PageLayout, ParsedDocument, TableGrid,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use pdfium_render::prelude::*;

use install::{locate, verify, LibrarySource, PDFIUM_LIBRARY_ENV};
use text::{extract_words, lines_from_words};

pub const PARSER_ID: &str = "pdfium";
pub const MAX_PDF_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PDF_PAGES: u32 = 2_000;
const RESIDENT_ESTIMATE: u64 = 48 * 1024 * 1024;

pub struct PdfiumParser {
    dir: PathBuf,
    slot: Arc<EmbeddedSlot<Pdfium>>,
}

fn operator_library() -> Option<PathBuf> {
    std::env::var_os(PDFIUM_LIBRARY_ENV)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn bind(source: &LibrarySource) -> HarnessResult<Pdfium> {
    verify(source)?;
    match Pdfium::bind_to_library(source.path()) {
        Ok(bindings) => Ok(Pdfium::new(bindings)),
        Err(PdfiumError::PdfiumLibraryBindingsAlreadyInitialized) => Ok(Pdfium::default()),
        Err(error) => Err(HarnessError::backend(
            PARSER_ID,
            format!("cannot load {}: {error}", source.path().display()),
            false,
        )),
    }
}

fn pdf_error(error: PdfiumError) -> HarnessError {
    HarnessError::invalid(format!("the PDF could not be read: {error}"))
}

pub fn layout_tables(page: u32, layout: &PageLayout) -> Vec<TableGrid> {
    let mut tables = tables::find_ruled_tables(page, &layout.rules, &layout.chars);
    let ruled: Vec<_> = tables.iter().map(|table| table.bbox).collect();
    tables.extend(tables::find_aligned_tables(page, &layout.chars, &ruled));
    tables
}

pub fn parse_with(
    pdfium: &Pdfium,
    request: &DocumentParseRequest,
) -> HarnessResult<ParsedDocument> {
    if request.bytes.len() > MAX_PDF_BYTES {
        return Err(HarnessError::invalid(format!(
            "the PDF is {} bytes; the limit is {MAX_PDF_BYTES}",
            request.bytes.len()
        )));
    }
    let document = pdfium
        .load_pdf_from_byte_slice(&request.bytes, None)
        .map_err(pdf_error)?;
    let mut metadata = BTreeMap::new();
    for (key, tag) in [
        ("title", PdfDocumentMetadataTagType::Title),
        ("author", PdfDocumentMetadataTagType::Author),
        ("subject", PdfDocumentMetadataTagType::Subject),
        ("keywords", PdfDocumentMetadataTagType::Keywords),
        ("creator", PdfDocumentMetadataTagType::Creator),
        ("producer", PdfDocumentMetadataTagType::Producer),
        ("creation_date", PdfDocumentMetadataTagType::CreationDate),
        (
            "modification_date",
            PdfDocumentMetadataTagType::ModificationDate,
        ),
    ] {
        if let Some(value) = document.metadata().get(tag) {
            let trimmed = value.value().trim();
            if !trimmed.is_empty() {
                metadata.insert(key.to_string(), trimmed.to_string());
            }
        }
    }
    let total = u32::try_from(document.pages().len()).unwrap_or(0);
    let limit = request
        .options
        .max_pages
        .unwrap_or(MAX_PDF_PAGES)
        .min(MAX_PDF_PAGES);
    let mut layout = Vec::new();
    let mut tables = Vec::new();
    let mut texts = Vec::new();
    for (index, page) in document.pages().iter().enumerate() {
        let number = u32::try_from(index).unwrap_or(u32::MAX).saturating_add(1);
        if number > limit {
            break;
        }
        let raw = extract::read_page(&page);
        let lines = lines_from_words(&extract_words(&raw.chars));
        let text = lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let page_layout = PageLayout {
            index: number,
            width: raw.width,
            height: raw.height,
            text: text.clone(),
            lines,
            rules: raw.rules,
            images: raw.images,
            chars: raw.chars,
        };
        tables.extend(layout_tables(number, &page_layout));
        texts.push(text);
        layout.push(page_layout);
    }
    if !request.options.include_layout {
        layout.clear();
    } else if !request.options.include_chars {
        for page in &mut layout {
            page.chars.clear();
        }
    }
    Ok(ParsedDocument {
        filename: request.filename.clone(),
        ext: ".pdf".into(),
        parser: PARSER_ID.into(),
        text: texts.join("\n\n").trim().to_string(),
        pages: Some(total),
        metadata,
        tables,
        layout,
    })
}

impl PdfiumParser {
    pub fn new(dir: &Path) -> Self {
        let load_dir = dir.to_path_buf();
        let probe_dir = dir.to_path_buf();
        let slot = EmbeddedSlot::new(
            EngineId::Pdfium,
            Arc::new(move || {
                let dir = load_dir.clone();
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || {
                        let source = locate(&dir, operator_library().as_deref())
                            .map_err(HarnessError::not_found)?;
                        let pdfium = bind(&source)?;
                        Ok(Loaded {
                            value: Arc::new(pdfium),
                            bytes: RESIDENT_ESTIMATE,
                            model_id: Some(format!("pdfium-{}", install::PDFIUM_RELEASE)),
                        })
                    })
                    .await
                    .map_err(|error| HarnessError::internal(error.to_string()))?
                })
            }),
        )
        .with_availability(Arc::new(move || {
            locate(&probe_dir, operator_library().as_deref()).err()
        }));
        Self {
            dir: dir.to_path_buf(),
            slot: Arc::new(slot),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn engine(&self) -> Arc<dyn Engine> {
        Arc::clone(&self.slot) as Arc<dyn Engine>
    }

    pub fn installed(&self) -> bool {
        locate(&self.dir, operator_library().as_deref()).is_ok()
    }

    pub async fn ready(&self) -> bool {
        self.slot.is_loaded().await
    }

    async fn run(&self, request: DocumentParseRequest) -> HarnessResult<ParsedDocument> {
        let pdfium = self.slot.acquire().await?;
        tokio::task::spawn_blocking(move || parse_with(&pdfium, &request))
            .await
            .map_err(|error| HarnessError::internal(error.to_string()))?
    }
}

impl DocumentParser for PdfiumParser {
    fn parser_id(&self) -> String {
        PARSER_ID.into()
    }

    fn accepts(&self, ext: &str) -> bool {
        ext.trim_start_matches('.').eq_ignore_ascii_case("pdf")
    }

    fn parse(&self, request: DocumentParseRequest) -> BoxFuture<'_, HarnessResult<ParsedDocument>> {
        Box::pin(self.run(request))
    }
}
