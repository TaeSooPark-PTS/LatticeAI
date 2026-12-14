use serde_json::{json, Map, Value};

pub type Recognizer = fn(&[u8]) -> Option<(String, f64)>;

fn recognize_page(recognize: Recognizer, bytes: &[u8], page: u32) -> Option<Value> {
    let (text, confidence) = recognize(bytes)?;
    Some(json!({
        "page":page,
        "text":text,
        "layer":"ocr",
        "ocr_confidence":confidence,
        "ocr_engine":"korean_PP-OCRv5_mobile_rec",
        "ocr_image":lattice_base::runtime::sha256_bytes(bytes)
    }))
}

fn pdf_pages(bytes: &[u8], pages: &mut [Value], recognize: Recognizer) -> Option<()> {
    use lattice_ingest_pipeline::parse::pdf::MAX_BYTES;
    let doc = lopdf::Document::load_mem_with_options(
        bytes,
        lopdf::LoadOptions {
            max_decompressed_size: Some(MAX_BYTES),
            ..Default::default()
        },
    )
    .ok()?;
    let mut budget = 8;
    for (index, (page, id)) in pages.iter_mut().zip(doc.page_iter()).enumerate() {
        if budget == 0 {
            break;
        }
        if page["layer"] != "scanned" || page["page"].as_u64() != Some(index as u64 + 1) {
            continue;
        }
        let Ok(images) = doc.get_page_images(id) else {
            continue;
        };
        let [image] = images.as_slice() else { continue };
        if !image.content.starts_with(&[0xff, 0xd8, 0xff]) {
            continue;
        }
        budget -= 1;
        if let Some(result) = recognize_page(recognize, image.content, index as u32 + 1) {
            *page = result;
        }
    }
    Some(())
}

pub async fn enrich(parsed: &mut Option<Map<String, Value>>, bytes: &[u8], recognize: Recognizer) {
    let image = bytes.starts_with(&[0xff, 0xd8, 0xff]) || bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    if bytes.len() > lattice_ingest_pipeline::parse::pdf::MAX_BYTES
        || (!image && !bytes.starts_with(b"%PDF-"))
    {
        return;
    }
    let mut pages = parsed
        .as_ref()
        .and_then(|data| data.get("pages"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !image && !pages.iter().any(|page| page["layer"] == "scanned") {
        return;
    }
    let owned = bytes.to_vec();
    let Ok(Some(pages)) = tokio::task::spawn_blocking(move || {
        if image {
            return Some(vec![recognize_page(recognize, &owned, 1)?]);
        }
        pdf_pages(&owned, &mut pages, recognize)?;
        Some(pages)
    })
    .await
    else {
        return;
    };
    let recognized = pages
        .iter()
        .filter(|page| page["layer"] == "ocr")
        .filter_map(|page| page["text"].as_str())
        .collect::<Vec<_>>();
    if recognized.is_empty() {
        return;
    }
    let data = parsed.get_or_insert_with(Map::new);
    let mut text = super::enrich::parsed_text(data);
    for line in recognized {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
    }
    data.insert("content".into(), json!(text));
    data.insert("pages".into(), Value::Array(pages));
}

#[tokio::test]
async fn image_ocr_enters_the_chunk_text_and_preserves_page_provenance() {
    let mut parsed = None;
    enrich(&mut parsed, b"\x89PNG\r\n\x1a\n", |_| {
        Some(("한글 문서".into(), 0.93))
    })
    .await;
    let data = parsed.unwrap();
    let plan = lattice_ingest_pipeline::document_structure::extract_document_structure(
        "scan.png",
        "image/png",
        "",
        &data,
        None,
    );
    assert_eq!(data["content"], "한글 문서");
    assert_eq!(plan.structure_nodes[0].payload["ocr_status"], "recognized");
    assert_eq!(plan.multimodal_observations[0].page_number, Some(1));
}
