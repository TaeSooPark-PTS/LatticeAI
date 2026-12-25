//! Charts that stay charts: their numbers can be edited in the presentation.

use super::{Chart, ChartKind, Words, MAX_CATEGORIES, MAX_LABEL_CHARS, MAX_SERIES};
use crate::office::xml_text;
use crate::xlsx::column_name;
use crate::{Cell, RenderError, Result};

const NS: &str = r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const SHEET: &str = "Sheet1";

pub(super) fn validate(chart: &Chart) -> Result<()> {
    let wrong = |detail: String| Err(RenderError::InvalidInput(detail));
    if chart.categories.is_empty() || chart.categories.len() > MAX_CATEGORIES {
        return wrong(format!("a chart needs 1 to {MAX_CATEGORIES} categories"));
    }
    if chart.series.is_empty() || chart.series.len() > MAX_SERIES {
        return wrong(format!("a chart needs 1 to {MAX_SERIES} series"));
    }
    for series in &chart.series {
        if series.values.len() != chart.categories.len() {
            return wrong(format!(
                "series '{}' has {} values for {} categories",
                series.name,
                series.values.len(),
                chart.categories.len()
            ));
        }
        if series
            .values
            .iter()
            .flatten()
            .any(|value| !value.is_finite())
        {
            return wrong(format!(
                "series '{}' holds a value that is not a number",
                series.name
            ));
        }
    }
    let names = chart.series.iter().map(|series| &series.name);
    for label in chart.categories.iter().chain(names) {
        if label.chars().count() > MAX_LABEL_CHARS {
            return wrong(format!(
                "the chart label '{label}' is longer than {MAX_LABEL_CHARS} letters"
            ));
        }
    }
    Ok(())
}

/// The numbers behind the chart, as the workbook inside the presentation.
pub(super) fn workbook(chart: &Chart) -> Result<Vec<u8>> {
    let mut head = vec![Cell::Empty];
    head.extend(
        chart
            .series
            .iter()
            .map(|series| Cell::Text(series.name.clone())),
    );
    let mut rows = vec![head];
    for (index, category) in chart.categories.iter().enumerate() {
        let mut row = vec![Cell::Text(category.clone())];
        row.extend(chart.series.iter().map(|series| {
            series
                .values
                .get(index)
                .copied()
                .flatten()
                .map_or(Cell::Empty, Cell::Number)
        }));
        rows.push(row);
    }
    crate::render_xlsx(SHEET, &rows)
}

fn series_xml(chart: &Chart, index: usize) -> String {
    let series = &chart.series[index];
    let column = column_name(index + 1);
    let last = chart.categories.len() + 1;
    let mut categories = String::new();
    let mut values = String::new();
    for (at, category) in chart.categories.iter().enumerate() {
        categories.push_str(&format!(
            r#"<c:pt idx="{at}"><c:v>{}</c:v></c:pt>"#,
            xml_text(category)
        ));
        if let Some(value) = series.values[at] {
            values.push_str(&format!(r#"<c:pt idx="{at}"><c:v>{value}</c:v></c:pt>"#));
        }
    }
    let count = chart.categories.len();
    let fill = format!(
        r#"<a:solidFill><a:schemeClr val="accent{}"/></a:solidFill>"#,
        index + 1
    );
    let look = match chart.kind {
        ChartKind::Bar => format!(r#"<c:spPr>{fill}</c:spPr><c:invertIfNegative val="0"/>"#),
        ChartKind::Line => format!(
            r#"<c:spPr><a:ln w="28575">{fill}</a:ln></c:spPr><c:marker><c:symbol val="circle"/><c:size val="6"/></c:marker>"#
        ),
    };
    let smooth = match chart.kind {
        ChartKind::Bar => "",
        ChartKind::Line => r#"<c:smooth val="0"/>"#,
    };
    format!(
        r#"<c:ser><c:idx val="{index}"/><c:order val="{index}"/><c:tx><c:strRef><c:f>{SHEET}!${column}$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx>{look}<c:cat><c:strRef><c:f>{SHEET}!$A$2:$A${last}</c:f><c:strCache><c:ptCount val="{count}"/>{categories}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>{SHEET}!${column}$2:${column}${last}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="{count}"/>{values}</c:numCache></c:numRef></c:val>{smooth}</c:ser>"#,
        xml_text(&series.name)
    )
}

pub(super) fn chart_xml(chart: &Chart, words: &Words) -> String {
    let title = if chart.title.is_empty() {
        words.chart
    } else {
        &chart.title
    };
    let series: Vec<String> = (0..chart.series.len())
        .map(|index| series_xml(chart, index))
        .collect();
    let series = series.concat();
    let labels = r#"<c:dLbls><c:showLegendKey val="0"/><c:showVal val="1"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showBubbleSize val="0"/></c:dLbls>"#;
    let plot = match chart.kind {
        ChartKind::Bar => format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{series}{labels}<c:gapWidth val="80"/><c:axId val="1"/><c:axId val="2"/></c:barChart>"#
        ),
        ChartKind::Line => format!(
            r#"<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/>{series}{labels}<c:marker val="1"/><c:axId val="1"/><c:axId val="2"/></c:lineChart>"#
        ),
    };
    let legend = if chart.series.len() > 1 {
        r#"<c:legend><c:legendPos val="b"/><c:overlay val="0"/></c:legend>"#
    } else {
        ""
    };
    format!(
        r#"<c:chartSpace {NS}><c:roundedCorners val="0"/><c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="1400" b="1"/></a:pPr><a:r><a:rPr sz="1400" b="1"/><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/><c:plotArea><c:layout/>{plot}<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:numFmt formatCode="General" sourceLinked="0"/><c:majorTickMark val="none"/><c:minorTickMark val="none"/><c:tickLblPos val="low"/><c:crossAx val="2"/><c:crosses val="autoZero"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:numFmt formatCode="General" sourceLinked="0"/><c:majorTickMark val="none"/><c:minorTickMark val="none"/><c:tickLblPos val="nextTo"/><c:crossAx val="1"/><c:crosses val="autoZero"/></c:valAx></c:plotArea>{legend}<c:plotVisOnly val="1"/><c:dispBlanksAs val="gap"/></c:chart><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="1200"/></a:pPr><a:endParaRPr/></a:p></c:txPr><c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#,
        xml_text(title)
    )
}
