use std::fmt::Write;

use crate::office::{package, relationships, xml_text};
use crate::{Result, Slide};

const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;
const COLOR_MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;
const COLOR_OVERRIDE: &str = "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>";

fn textbox(
    id: usize,
    y: usize,
    height: usize,
    lines: impl IntoIterator<Item = impl AsRef<str>>,
    bullets: bool,
) -> String {
    let size = if bullets { 2200 } else { 3600 };
    let properties = if bullets {
        r#"<a:pPr marL="342900" indent="-228600"><a:buChar char="•"/></a:pPr>"#
    } else {
        ""
    };
    let mut body = String::new();
    for line in lines {
        write!(
            body,
            r#"<a:p>{properties}<a:r><a:rPr sz="{size}"/><a:t>{}</a:t></a:r></a:p>"#,
            xml_text(line.as_ref())
        )
        .unwrap();
    }
    if body.is_empty() {
        body.push_str("<a:p/>");
    }
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Text {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="685800" y="{y}"/><a:ext cx="10820400" cy="{height}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="square"/><a:lstStyle/>{body}</p:txBody></p:sp>"#
    )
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
        write!(colors, r#"<a:{name}><a:srgbClr val="{value}"/></a:{name}>"#).unwrap();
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

pub fn render_pptx(title: &str, slides: &[Slide]) -> Result<Vec<u8>> {
    let mut parts = Vec::new();
    let mut targets = Vec::new();
    let mut ids = String::new();
    for (index, (title, bullets)) in std::iter::once((title, &[][..]))
        .chain(
            slides
                .iter()
                .map(|slide| (slide.title.as_str(), slide.bullets.as_slice())),
        )
        .enumerate()
    {
        let n = index + 1;
        let relationship = n + 1;
        let id = 255 + n;
        write!(ids, r#"<p:sldId id="{id}" r:id="rId{relationship}"/>"#).unwrap();
        targets.push(format!("slides/slide{n}.xml"));
        let title = textbox(
            2,
            if index == 0 { 2_450_000 } else { 457_200 },
            1_200_000,
            [title],
            false,
        );
        let body = if bullets.is_empty() {
            String::new()
        } else {
            textbox(3, 1_650_000, 4_800_000, bullets, true)
        };
        parts.push((format!("ppt/slides/slide{n}.xml"), format!("<p:sld {NS}><p:cSld><p:spTree>{GROUP}{title}{body}</p:spTree></p:cSld>{COLOR_OVERRIDE}</p:sld>"), Some("presentationml.slide")));
        parts.push((
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            relationships(&[("slideLayout", "../slideLayouts/slideLayout1.xml")]),
            None,
        ));
    }
    let mut rels = vec![("slideMaster", "slideMasters/slideMaster1.xml")];
    rels.extend(targets.iter().map(|target| ("slide", target.as_str())));
    parts.extend([
        ("ppt/presentation.xml".into(), format!(r#"<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#), Some("presentationml.presentation.main")),
        ("ppt/_rels/presentation.xml.rels".into(), relationships(&rels), None),
        ("ppt/slideMasters/slideMaster1.xml".into(), format!(r#"<p:sldMaster {NS}><p:cSld><p:spTree>{GROUP}</p:spTree></p:cSld>{COLOR_MAP}<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#), Some("presentationml.slideMaster")),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), relationships(&[("slideLayout", "../slideLayouts/slideLayout1.xml"), ("theme", "../theme/theme1.xml")]), None),
        ("ppt/slideLayouts/slideLayout1.xml".into(), format!(r#"<p:sldLayout {NS} type="blank" preserve="1"><p:cSld name="Blank"><p:spTree>{GROUP}</p:spTree></p:cSld>{COLOR_OVERRIDE}</p:sldLayout>"#), Some("presentationml.slideLayout")),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(), relationships(&[("slideMaster", "../slideMasters/slideMaster1.xml")]), None),
        ("ppt/theme/theme1.xml".into(), theme(), Some("theme")),
    ]);
    package("ppt/presentation.xml", parts)
}
