//! Writes the parts of the presentation.

use super::fit::{Frame, LINE_HEIGHT, PARAGRAPH_GAP};
use super::pages::{Layout, Line, Origin, Page, BODY, CHART, COVER_TITLE, HALF, INDENT, TITLE};
use super::{chart, Words};
use crate::office::{package_files, relationships, xml_text};
use crate::Result;

const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;
const COLOR_MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;
const COLOR_OVERRIDE: &str = "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>";
const WHITE: &str = r#"<p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>"#;
const NOTES_TEXT: Frame = Frame::new(685_800, 4_343_400, 5_486_400, 4_114_800);
const NOTES_SLIDE: Frame = Frame::new(685_800, 1_143_000, 5_486_400, 3_086_100);

type Parts = Vec<(String, String, Option<&'static str>)>;

struct LayoutSpec {
    layout: Layout,
    kind: &'static str,
    name: &'static str,
    /// The number of each place with where it is.
    places: &'static [(&'static str, &'static str, Frame)],
}

const LAYOUTS: [LayoutSpec; 4] = [
    LayoutSpec {
        layout: Layout::Cover,
        kind: "titleOnly",
        name: "Cover",
        places: &[("Title", r#"type="title""#, COVER_TITLE)],
    },
    LayoutSpec {
        layout: Layout::Text,
        kind: "obj",
        name: "Title and text",
        places: &[
            ("Title", r#"type="title""#, TITLE),
            ("Text", r#"idx="1""#, BODY),
        ],
    },
    LayoutSpec {
        layout: Layout::Chart,
        kind: "chart",
        name: "Title and chart",
        places: &[
            ("Title", r#"type="title""#, TITLE),
            ("Chart", r#"type="chart" idx="2""#, BODY),
        ],
    },
    LayoutSpec {
        layout: Layout::TextAndChart,
        kind: "txAndChart",
        name: "Title, text and chart",
        places: &[
            ("Title", r#"type="title""#, TITLE),
            ("Text", r#"idx="1""#, HALF),
            ("Chart", r#"type="chart" idx="2""#, CHART),
        ],
    },
];

fn layout_number(layout: Layout) -> usize {
    LAYOUTS
        .iter()
        .position(|spec| spec.layout == layout)
        .map_or(1, |at| at + 1)
}

fn transform(frame: Frame) -> String {
    let Frame {
        x,
        y,
        width,
        height,
    } = frame;
    format!(r#"<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></a:xfrm>"#)
}

/// A place for text. Without a frame it stands where the layout puts it.
fn shape(id: usize, name: &str, place: &str, frame: Option<Frame>, paragraphs: &str) -> String {
    let properties = frame.map(transform).unwrap_or_default();
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph {place}/></p:nvPr></p:nvSpPr><p:spPr>{properties}</p:spPr><p:txBody><a:bodyPr/><a:lstStyle/>{paragraphs}</p:txBody></p:sp>"#
    )
}

/// How a line is spaced. The distances are exact, so a replaced font does not move the text.
fn spacing(size: u32) -> String {
    let line = (f64::from(size) * LINE_HEIGHT * 100.0).round();
    let gap = (f64::from(size) * PARAGRAPH_GAP * 100.0).round();
    format!(
        r#"<a:lnSpc><a:spcPts val="{line}"/></a:lnSpc><a:spcBef><a:spcPts val="{gap}"/></a:spcBef>"#
    )
}

fn run(text: &str, size: u32, look: &str) -> String {
    let mut runs = String::new();
    for (number, part) in text.split('\n').enumerate() {
        if number > 0 {
            runs.push_str("<a:br/>");
        }
        if !part.is_empty() {
            runs.push_str(&format!(
                r#"<a:r><a:rPr sz="{}" dirty="0">{look}</a:rPr><a:t>{}</a:t></a:r>"#,
                size * 100,
                xml_text(part)
            ));
        }
    }
    runs
}

fn title_shape(page: &Page) -> String {
    let paragraph = format!(
        "<a:p><a:pPr>{}</a:pPr>{}</a:p>",
        spacing(page.title_size),
        run(&page.title, page.title_size, "")
    );
    shape(2, "Title", r#"type="title""#, None, &paragraph)
}

fn body_shape(lines: &[Line], size: u32) -> String {
    let mut paragraphs = String::new();
    for line in lines {
        let undecided = r#"<a:solidFill><a:schemeClr val="accent3"/></a:solidFill>"#;
        paragraphs.push_str(&format!(
            "<a:p><a:pPr>{}</a:pPr>{}{}</a:p>",
            spacing(size),
            run(&line.text, size, ""),
            run(&line.mark, size, undecided)
        ));
    }
    shape(3, "Text", r#"idx="1""#, None, &paragraphs)
}

fn source_line(source: &super::DeckSource) -> String {
    let mut line = if source.title.is_empty() {
        source.id.clone()
    } else {
        format!("{} ({})", source.title, source.id)
    };
    if !source.revision.is_empty() {
        line.push_str(&format!(" @{}", source.revision));
    }
    if !source.quote.is_empty() {
        line.push_str(&format!(" “{}”", source.quote));
    }
    line
}

fn notes(origins: &[Origin], words: &Words) -> String {
    let mut lines = vec![words.sources.to_string()];
    for (index, origin) in origins.iter().enumerate() {
        lines.push(format!("{}. {}", index + 1, origin.claim));
        for source in &origin.sources {
            lines.push(format!("   - {}", source_line(source)));
        }
        if origin.sources.is_empty() {
            lines.push(format!("   - {}", words.unsourced));
        }
        if !origin.undecided.is_empty() {
            lines.push(format!(
                "   - {}: {}",
                words.undecided,
                origin.undecided.join(", ")
            ));
        }
    }
    let text: String = lines.iter().fold(String::new(), |mut text, line| {
        text.push_str(&format!(
            "<a:p><a:r><a:rPr/><a:t>{}</a:t></a:r></a:p>",
            xml_text(line)
        ));
        text
    });
    let picture = r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Slide"/><p:cNvSpPr><a:spLocks noGrp="1" noRot="1" noChangeAspect="1"/></p:cNvSpPr><p:nvPr><p:ph type="sldImg"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>"#;
    let body = shape(3, "Notes", r#"type="body" idx="1""#, None, &text);
    format!("<p:notes {NS}><p:cSld><p:spTree>{GROUP}{picture}{body}</p:spTree></p:cSld>{COLOR_OVERRIDE}</p:notes>")
}

fn theme() -> String {
    let mut colors = String::new();
    for (name, value) in [
        ("dk1", "172033"),
        ("lt1", "FFFFFF"),
        ("dk2", "334155"),
        ("lt2", "F1F5F9"),
        ("accent1", "2563EB"),
        ("accent2", "0F766E"),
        ("accent3", "B45309"),
        ("accent4", "7C3AED"),
        ("accent5", "BE123C"),
        ("accent6", "475569"),
        ("hlink", "2563EB"),
        ("folHlink", "7C3AED"),
    ] {
        colors.push_str(&format!(
            r#"<a:{name}><a:srgbClr val="{value}"/></a:{name}>"#
        ));
    }
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let line = format!(r#"<a:ln w="9525">{fill}</a:ln>"#);
    let fonts = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>"#;
    format!(
        r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Lattice"><a:themeElements><a:clrScheme name="Lattice">{colors}</a:clrScheme><a:fontScheme name="Lattice"><a:majorFont>{fonts}</a:majorFont><a:minorFont>{fonts}</a:minorFont></a:fontScheme><a:fmtScheme name="Lattice"><a:fillStyleLst>{}</a:fillStyleLst><a:lnStyleLst>{}</a:lnStyleLst><a:effectStyleLst>{}</a:effectStyleLst><a:bgFillStyleLst>{}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#,
        fill.repeat(3),
        line.repeat(3),
        "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3),
        fill.repeat(3)
    )
}

fn master(parts: &mut Parts) {
    const BODY_PROPERTIES: &str = r#"<a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="ANCHOR"><a:normAutofit/></a:bodyPr>"#;
    let place = |id: usize, name: &str, kind: &str, frame: Frame, anchor: &str| {
        shape(id, name, kind, Some(frame), "<a:p><a:endParaRPr/></a:p>")
            .replace("<a:bodyPr/>", &BODY_PROPERTIES.replace("ANCHOR", anchor))
            .replace(
                "</a:xfrm>",
                r#"</a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#,
            )
    };
    let color = |name: &str| {
        format!(
            r#"<a:solidFill><a:schemeClr val="{name}"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/>"#
        )
    };
    let plain = r#"<a:lvl1pPr><a:defRPr sz="1800"/></a:lvl1pPr>"#;
    let styles = format!(
        r#"<p:txStyles><p:titleStyle><a:lvl1pPr algn="l"><a:buNone/><a:defRPr sz="3200" b="1">{}</a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr marL="{INDENT}" indent="-{INDENT}" algn="l"><a:buFont typeface="Arial"/><a:buChar char="•"/><a:defRPr sz="2400">{}</a:defRPr></a:lvl1pPr></p:bodyStyle><p:otherStyle>{plain}</p:otherStyle></p:txStyles>"#,
        color("tx1"),
        color("tx2"),
    );
    let mut ids = String::new();
    let mut targets = Vec::new();
    for (index, spec) in LAYOUTS.iter().enumerate() {
        let number = index + 1;
        ids.push_str(&format!(
            r#"<p:sldLayoutId id="{}" r:id="rId{number}"/>"#,
            2_147_483_648_usize + number
        ));
        targets.push(format!("../slideLayouts/slideLayout{number}.xml"));
        let mut shapes = String::new();
        for (at, (name, kind, frame)) in spec.places.iter().enumerate() {
            shapes.push_str(&shape(
                at + 2,
                name,
                kind,
                Some(*frame),
                "<a:p><a:endParaRPr/></a:p>",
            ));
        }
        parts.push((
            format!("ppt/slideLayouts/slideLayout{number}.xml"),
            format!(
                r#"<p:sldLayout {NS} type="{}" preserve="1"><p:cSld name="{}"><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld>{COLOR_OVERRIDE}</p:sldLayout>"#,
                spec.kind, spec.name
            ),
            Some("presentationml.slideLayout"),
        ));
        parts.push((
            format!("ppt/slideLayouts/_rels/slideLayout{number}.xml.rels"),
            relationships(&[("slideMaster", "../slideMasters/slideMaster1.xml")]),
            None,
        ));
    }
    let title = place(2, "Title", r#"type="title""#, TITLE, "b");
    let text = place(3, "Text", r#"type="body" idx="1""#, BODY, "t");
    parts.push((
        "ppt/slideMasters/slideMaster1.xml".into(),
        format!("<p:sldMaster {NS}><p:cSld>{WHITE}<p:spTree>{GROUP}{title}{text}</p:spTree></p:cSld>{COLOR_MAP}<p:sldLayoutIdLst>{ids}</p:sldLayoutIdLst>{styles}</p:sldMaster>"),
        Some("presentationml.slideMaster"),
    ));
    let mut relations: Vec<(&str, &str)> = targets
        .iter()
        .map(|target| ("slideLayout", target.as_str()))
        .collect();
    relations.push(("theme", "../theme/theme1.xml"));
    parts.push((
        "ppt/slideMasters/_rels/slideMaster1.xml.rels".into(),
        relationships(&relations),
        None,
    ));
    parts.push(("ppt/theme/theme1.xml".into(), theme(), Some("theme")));
}

fn notes_master(parts: &mut Parts) {
    let picture = format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Slide"/><p:cNvSpPr><a:spLocks noGrp="1" noRot="1" noChangeAspect="1"/></p:cNvSpPr><p:nvPr><p:ph type="sldImg" idx="2"/></p:nvPr></p:nvSpPr><p:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:sp>"#,
        transform(NOTES_SLIDE)
    );
    let text = shape(
        3,
        "Notes",
        r#"type="body" sz="quarter" idx="3""#,
        Some(NOTES_TEXT),
        "<a:p><a:endParaRPr/></a:p>",
    )
    .replace(
        "</a:xfrm>",
        r#"</a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#,
    );
    parts.push((
        "ppt/notesMasters/notesMaster1.xml".into(),
        format!(r#"<p:notesMaster {NS}><p:cSld>{WHITE}<p:spTree>{GROUP}{picture}{text}</p:spTree></p:cSld>{COLOR_MAP}<p:notesStyle><a:lvl1pPr><a:defRPr sz="1200"/></a:lvl1pPr></p:notesStyle></p:notesMaster>"#),
        Some("presentationml.notesMaster"),
    ));
    parts.push((
        "ppt/notesMasters/_rels/notesMaster1.xml.rels".into(),
        relationships(&[("theme", "../theme/theme2.xml")]),
        None,
    ));
    parts.push(("ppt/theme/theme2.xml".into(), theme(), Some("theme")));
}

pub(super) fn write(pages: &[Page], words: &Words) -> Result<Vec<u8>> {
    let mut parts = Parts::new();
    let mut files = Vec::new();
    let mut ids = String::new();
    let mut targets = vec![("slideMaster", "slideMasters/slideMaster1.xml".to_string())];
    let noted = pages.iter().any(|page| !page.origins.is_empty());
    let mut charts = 0;
    for (index, page) in pages.iter().enumerate() {
        let n = index + 1;
        ids.push_str(&format!(
            r#"<p:sldId id="{}" r:id="rId{}"/>"#,
            255 + n,
            n + 1
        ));
        targets.push(("slide", format!("slides/slide{n}.xml")));
        let mut relations = vec![(
            "slideLayout",
            format!(
                "../slideLayouts/slideLayout{}.xml",
                layout_number(page.layout)
            ),
        )];
        let mut shapes = title_shape(page);
        if !page.lines.is_empty() {
            shapes.push_str(&body_shape(&page.lines, page.size));
        }
        if let Some(chart) = &page.chart {
            charts += 1;
            relations.push(("chart", format!("../charts/chart{charts}.xml")));
            let frame = if page.lines.is_empty() { BODY } else { CHART };
            shapes.push_str(&format!(
                r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="4" name="Chart" descr="{}"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr><p:ph type="chart" idx="2"/></p:nvPr></p:nvGraphicFramePr><p:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rId2"/></a:graphicData></a:graphic></p:graphicFrame>"#,
                xml_text(&chart.title), frame.x, frame.y, frame.width, frame.height
            ));
            parts.push((
                format!("ppt/charts/chart{charts}.xml"),
                chart::chart_xml(chart, words),
                Some("drawingml.chart"),
            ));
            parts.push((
                format!("ppt/charts/_rels/chart{charts}.xml.rels"),
                relationships(&[("package", &format!("../embeddings/chart{charts}.xlsx"))]),
                None,
            ));
            files.push((
                format!("ppt/embeddings/chart{charts}.xlsx"),
                chart::workbook(chart)?,
            ));
        }
        if !page.origins.is_empty() {
            relations.push(("notesSlide", format!("../notesSlides/notesSlide{n}.xml")));
            parts.push((
                format!("ppt/notesSlides/notesSlide{n}.xml"),
                notes(&page.origins, words),
                Some("presentationml.notesSlide"),
            ));
            parts.push((
                format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
                relationships(&[
                    ("notesMaster", "../notesMasters/notesMaster1.xml"),
                    ("slide", &format!("../slides/slide{n}.xml")),
                ]),
                None,
            ));
        }
        parts.push((
            format!("ppt/slides/slide{n}.xml"),
            format!("<p:sld {NS}><p:cSld><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld>{COLOR_OVERRIDE}</p:sld>"),
            Some("presentationml.slide"),
        ));
        let relations: Vec<(&str, &str)> = relations
            .iter()
            .map(|(kind, target)| (*kind, target.as_str()))
            .collect();
        parts.push((
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            relationships(&relations),
            None,
        ));
    }
    master(&mut parts);
    let mut notes_list = String::new();
    if noted {
        notes_master(&mut parts);
        targets.push(("notesMaster", "notesMasters/notesMaster1.xml".into()));
        notes_list = format!(
            r#"<p:notesMasterIdLst><p:notesMasterId r:id="rId{}"/></p:notesMasterIdLst>"#,
            targets.len()
        );
    }
    let targets: Vec<(&str, &str)> = targets
        .iter()
        .map(|(kind, target)| (*kind, target.as_str()))
        .collect();
    parts.push((
        "ppt/presentation.xml".into(),
        format!(r#"<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>{notes_list}<p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#),
        Some("presentationml.presentation.main"),
    ));
    parts.push((
        "ppt/_rels/presentation.xml.rels".into(),
        relationships(&targets),
        None,
    ));
    package_files("ppt/presentation.xml", parts, files)
}
