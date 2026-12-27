use super::*;
use lopdf::{
    content::{Content, Operation},
    dictionary, Document, Object, ObjectId, Stream,
};
use skrifa::raw::tables::cmap::PlatformId;
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId};
type ResultPdf<T> = Result<T, Box<dyn std::error::Error>>;
pub struct Entry {
    pub name: String,
    pub required: bool,
    pub checkbox: bool,
    pub choice: bool,
    pub radio: bool,
    pub widgets: Vec<ObjectId>,
    pub id: ObjectId,
}
fn entries(doc: &Document) -> ResultPdf<Vec<Entry>> {
    let form = doc
        .dereference(doc.catalog()?.get(b"AcroForm")?)?
        .1
        .as_dict()?;
    if form.has(b"XFA") {
        return Err("XFA unsupported".into());
    }
    let mut fields = vec![];
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![];
    for item in doc
        .dereference(form.get(b"Fields")?)?
        .1
        .as_array()?
        .iter()
        .rev()
    {
        pending.push((item.as_reference()?, String::new(), Vec::new(), 0i64));
    }
    while let Some((id, prefix, mut kind, parent_flags)) = pending.pop() {
        if !seen.insert(id) {
            return Err("cyclic field tree".into());
        }
        let d = doc.get_dictionary(id)?;
        let flags = d
            .get(b"Ff")
            .and_then(Object::as_i64)
            .unwrap_or(parent_flags);
        if let Ok(ft) = d.get(b"FT") {
            kind = ft.as_name()?.to_vec()
        }
        if flags & 1 != 0 || kind == b"Sig" || kind == b"Btn" && flags & 0x10000 != 0 {
            continue;
        }
        let mut name = prefix;
        if let Ok(t) = d.get(b"T") {
            if !name.is_empty() {
                name.push('.')
            }
            name.push_str(&lopdf::decode_text_string(t)?)
        }
        let mut widgets = vec![];
        if let Ok(kids) = d.get(b"Kids") {
            for kid in doc.dereference(kids)?.1.as_array()?.iter().rev() {
                let child = kid.as_reference()?;
                let dict = doc.get_dictionary(child)?;
                if dict.has(b"T") || dict.has(b"FT") || dict.has(b"Kids") {
                    pending.push((child, name.clone(), kind.clone(), flags))
                } else {
                    widgets.push(child)
                }
            }
            if widgets.is_empty() {
                continue;
            }
        } else {
            widgets.push(id)
        }
        if !matches!(kind.as_slice(), b"Tx" | b"Btn" | b"Ch") {
            continue;
        }
        let radio = kind == b"Btn" && flags & 0x8000 != 0;
        fields.push(Entry {
            name,
            required: flags & 2 != 0,
            checkbox: kind == b"Btn" && !radio,
            radio,
            choice: kind == b"Ch",
            widgets,
            id,
        });
    }
    Ok(fields)
}
/// The glyph of a character. Some fonts spread their letters over several tables, so every table
/// of Unicode characters is asked, not only the best one.
fn glyph_of(font: &FontRef<'_>, c: char) -> Option<u16> {
    let letters = font.cmap().ok()?;
    (0..)
        .zip(letters.encoding_records())
        .filter(|(_, table)| {
            matches!(
                (table.platform_id(), table.encoding_id()),
                (PlatformId::Unicode, _) | (PlatformId::Windows, 1 | 10)
            )
        })
        .filter_map(|(index, _)| letters.subtable(index).ok())
        .find_map(|table| table.map_codepoint(c).filter(|id| *id != GlyphId::NOTDEF))
        .and_then(|id| u16::try_from(id.to_u32()).ok())
}
/// The glyph of every character, two bytes each, and the box around all glyphs of a font.
fn outlines(bytes: &[u8], label: &str) -> ResultPdf<(Vec<u8>, [i16; 4])> {
    let font = FontRef::from_index(bytes, 0).map_err(|_| "invalid TrueType font")?;
    let (Ok(head), Ok(_), Ok(_)) = (font.head(), font.hhea(), font.maxp()) else {
        return Err("invalid TrueType font".into());
    };
    if font.glyf().is_err() {
        return Err("TrueType outlines required".into());
    }
    let mut codes = vec![];
    for c in label.chars() {
        codes.extend(glyph_of(&font, c).ok_or("missing glyph")?.to_be_bytes())
    }
    Ok((
        codes,
        [head.x_min(), head.y_min(), head.x_max(), head.y_max()],
    ))
}
fn embedded(doc: &mut Document, bytes: &[u8], label: &str) -> ResultPdf<(Object, Object)> {
    let (codes, bounds) = outlines(bytes, label)?;
    let file = doc.add_object(Stream::new(
        dictionary! {"Length1"=>bytes.len() as i64},
        bytes.to_vec(),
    ));
    let bbox: Vec<Object> = bounds
        .into_iter()
        .map(|x| Object::Integer(i64::from(x)))
        .collect();
    let desc=doc.add_object(dictionary!{"Type"=>"FontDescriptor","FontName"=>"CallerFont","Flags"=>4,"FontBBox"=>bbox,"ItalicAngle"=>0,"Ascent"=>900,"Descent"=>-200,"CapHeight"=>700,"StemV"=>80,"FontFile2"=>file});
    let info = dictionary! {"Registry"=>Object::string_literal("Adobe"),"Ordering"=>Object::string_literal("Identity"),"Supplement"=>0};
    let cid=doc.add_object(dictionary!{"Type"=>"Font","Subtype"=>"CIDFontType2","BaseFont"=>"CallerFont","CIDSystemInfo"=>info,"FontDescriptor"=>desc,"CIDToGIDMap"=>"Identity"});
    let font = dictionary! {"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"CallerFont","Encoding"=>"Identity-H","DescendantFonts"=>vec![cid.into()]};
    Ok((
        font.into(),
        Object::String(codes, lopdf::StringFormat::Hexadecimal),
    ))
}
pub type Inspection = (Vec<Entry>, Vec<(u32, String)>);
pub fn inspect(bytes: &[u8]) -> ResultPdf<Inspection> {
    let doc = Document::load_mem(bytes)?;
    let fields = entries(&doc)?;
    let warnings = doc
        .objects
        .iter()
        .filter_map(|(id, obj)| {
            let d = obj.as_dict().ok()?;
            (d.get(b"FT").and_then(Object::as_name).ok() == Some(b"Sig"))
                .then(|| (id.0, "signature field unsupported".into()))
        })
        .collect();
    Ok((fields, warnings))
}
pub fn read(bytes: &[u8]) -> ResultPdf<Vec<Entry>> {
    entries(&Document::load_mem(bytes)?)
}
pub fn propose(
    bytes: &[u8],
    values: &BTreeMap<&str, (&str, &str)>,
    formats: &BTreeMap<&str, Kind>,
    flatten: bool,
) -> ResultPdf<Vec<u8>> {
    propose_with_font(bytes, values, formats, flatten, None)
}
pub fn propose_with_font(
    bytes: &[u8],
    values: &BTreeMap<&str, (&str, &str)>,
    formats: &BTreeMap<&str, Kind>,
    flatten: bool,
    font_bytes: Option<&[u8]>,
) -> ResultPdf<Vec<u8>> {
    let mut doc = Document::load_mem(bytes)?;
    let fields = entries(&doc)?;
    let schema = fields
        .iter()
        .map(|f| Field {
            name: &f.name,
            required: f.required,
            kind: if f.checkbox {
                Kind::Checkbox
            } else {
                match formats.get(f.name.as_str()) {
                    Some(Kind::Number) => Kind::Number,
                    Some(Kind::Email) => Kind::Email,
                    None | Some(Kind::Text) => Kind::Text,
                    _ => Kind::Signature,
                }
            },
        })
        .collect::<Vec<_>>();
    let proposal = fill(&schema, values, flatten).map_err(|s| format!("invalid field {s}"))?;
    doc.catalog_mut()?.remove(b"OpenAction");
    if flatten && proposal.fields.len() != fields.len() {
        return Err("flatten requires all values".into());
    }
    for f in &fields {
        let Some(&(value, _)) = proposal.fields.get(f.name.as_str()) else {
            continue;
        };
        if value.chars().any(char::is_control) {
            return Err("requires embedded font".into());
        }
        if f.choice {
            let d = doc.get_dictionary(f.id)?;
            if let Ok(opts) = d.get(b"Opt") {
                let valid = doc.dereference(opts)?.1.as_array()?.iter().any(|o| {
                    lopdf::decode_text_string(
                        o.as_array().ok().and_then(|a| a.first()).unwrap_or(o),
                    )
                    .is_ok_and(|s| s == value)
                });
                if !valid {
                    return Err("unknown choice".into());
                }
            }
            doc.get_dictionary_mut(f.id)?.remove(b"I");
        }
        if f.radio {
            let mut matched = false;
            for &id in &f.widgets {
                let states = doc
                    .get_dictionary(id)?
                    .get(b"AP")?
                    .as_dict()?
                    .get(b"N")?
                    .as_dict()?;
                let state = if states.has(value.as_bytes()) {
                    matched = true;
                    value
                } else {
                    "Off"
                };
                if flatten {
                    let appearance = states.get(state.as_bytes())?.as_reference()?;
                    let rect = doc.get_dictionary(id)?.get(b"Rect")?.as_array()?;
                    let x = rect.first().ok_or("radio rectangle")?.as_float()?;
                    let y = rect.get(1).ok_or("radio rectangle")?.as_float()?;
                    paint(&mut doc, id, appearance, x, y)?;
                }
                doc.get_dictionary_mut(id)?
                    .set("AS", Object::Name(state.as_bytes().to_vec()));
            }
            if !matched {
                return Err("unknown radio value".into());
            }
            doc.get_dictionary_mut(f.id)?
                .set("V", Object::Name(value.as_bytes().to_vec()));
            continue;
        }
        let val = if f.checkbox {
            Object::Name(value.as_bytes().to_vec())
        } else {
            lopdf::text_string(value)
        };
        doc.get_dictionary_mut(f.id)?.set("V", val);
        for &widget in &f.widgets {
            let rect = doc
                .get_dictionary(widget)?
                .get(b"Rect")?
                .as_array()?
                .iter()
                .map(Object::as_float)
                .collect::<lopdf::Result<Vec<_>>>()?;
            let &[x, y, right, top] = rect.as_slice() else {
                return Err("invalid rectangle".into());
            };
            if ![x, y, right, top].iter().all(|v| v.is_finite()) || right <= x || top <= y {
                return Err("invalid bounds".into());
            }
            let label = match (f.checkbox, value) {
                (true, "Yes") => "X",
                (true, _) => "",
                _ => value,
            };
            let (font, encoded) = if label.is_ascii() {
                (
                    Object::Dictionary(
                        dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"},
                    ),
                    Object::string_literal(label),
                )
            } else {
                embedded(&mut doc, font_bytes.ok_or("font required")?, label)?
            };
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec!["F1".into(), 10.into()]),
                    Operation::new("Td", vec![2.into(), 3.into()]),
                    Operation::new("Tj", vec![encoded]),
                    Operation::new("ET", vec![]),
                ],
            }
            .encode()?;
            let bbox: Vec<Object> = vec![0.into(), 0.into(), (right - x).into(), (top - y).into()];

            let resources = dictionary! {"Font"=>dictionary!{"F1"=>font}};
            let form = dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>bbox,"Resources"=>resources};
            let appearance = doc.add_object(Stream::new(form.clone(), content));
            let normal = if f.checkbox && !flatten {
                let alternate = if value == "Yes" {
                    vec![]
                } else {
                    b"BT /F1 10 Tf 2 3 Td (X) Tj ET".to_vec()
                };
                let other = doc.add_object(Stream::new(form, alternate));
                let (yes, off) = if value == "Yes" {
                    (appearance, other)
                } else {
                    (other, appearance)
                };
                Object::Dictionary(dictionary! {"Yes"=>yes,"Off"=>off})
            } else {
                Object::Reference(appearance)
            };
            let d = doc.get_dictionary_mut(widget)?;
            d.remove(b"AA");
            if f.checkbox {
                d.set("AS", Object::Name(value.as_bytes().to_vec()));
            }
            d.set("AP", dictionary! {"N"=>normal});
            if flatten {
                paint(&mut doc, widget, appearance, x, y)?;
            }
        }
    }
    if flatten {
        if doc
            .objects
            .values()
            .filter_map(|obj| obj.as_dict().ok())
            .any(|d| {
                d.get(b"FT").is_ok()
                    && (d.get(b"FT").and_then(Object::as_name).ok() == Some(b"Sig")
                        || d.get(b"Ff").and_then(Object::as_i64).unwrap_or_default() & 0x10001 != 0)
            })
        {
            return Err("cannot flatten signature or protected field".into());
        }
        doc.catalog_mut()?.remove(b"AcroForm");
    }
    doc.prune_objects();
    let mut out = vec![];
    doc.save_to(&mut out)?;
    Ok(out)
}
#[test]
fn roundtrip() {
    let mut d = Document::with_version("1.7");
    let pages = d.new_object_id();
    let field=d.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"Widget","FT"=>"Tx","T"=>Object::string_literal("amount"),"Ff"=>2,"Rect"=>vec![10.into(),10.into(),110.into(),30.into()]});
    let page=d.add_object(dictionary!{"Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),595.into(),842.into()],"Annots"=>vec![field.into()]});
    d.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}.into(),
    );
    let root=d.add_object(dictionary!{"Type"=>"Catalog","Pages"=>pages,"AcroForm"=>dictionary!{"Fields"=>vec![field.into()]},"OpenAction"=>dictionary!{"S"=>"JavaScript","JS"=>Object::string_literal("throw 1")}});
    d.trailer.set("Root", root);
    let mut data = vec![];
    d.save_to(&mut data).unwrap();
    let fmt = BTreeMap::from([("amount", Kind::Number)]);
    assert!(read(&data).unwrap()[0].required);
    assert!(propose(&data, &BTreeMap::new(), &fmt, false).is_err());
    assert!(propose(
        &data,
        &BTreeMap::from([("amount", ("no", "p1"))]),
        &fmt,
        false
    )
    .is_err());
    for flat in [false, true] {
        let out = propose(
            &data,
            &BTreeMap::from([("amount", ("12", "p1"))]),
            &fmt,
            flat,
        )
        .unwrap();
        let doc = Document::load_mem(&out).unwrap();
        assert!(!doc.catalog().unwrap().has(b"OpenAction"));
        assert_eq!(doc.catalog().unwrap().has(b"AcroForm"), !flat);
        if flat {
            assert!(doc.get_page_content(page).windows(3).any(|w| w == b" Do"))
        } else {
            assert_eq!(
                doc.get_dictionary(field)
                    .unwrap()
                    .get(b"V")
                    .unwrap()
                    .as_str()
                    .unwrap(),
                b"12"
            )
        }
    }
}
#[test]
fn hierarchy() {
    let mut d = Document::with_version("1.7");
    let child = d.add_object(dictionary! {"T"=>Object::string_literal("child"),"FT"=>"Ch"});
    let group =
        d.add_object(dictionary! {"T"=>Object::string_literal("group"),"Kids"=>vec![child.into()]});
    let sig = d.add_object(dictionary! {"FT"=>"Sig"});
    let root = d
        .add_object(dictionary! {"AcroForm"=>dictionary!{"Fields"=>vec![sig.into(),group.into()]}});
    d.trailer.set("Root", root);
    assert_eq!(entries(&d).unwrap()[0].name, "group.child");
}
#[test]
fn mixed_form() -> ResultPdf<()> {
    let data = include_bytes!("../pack/cases/form.pdf");
    let font = include_bytes!("../pack/cases/ga.ttf");
    let values = BTreeMap::from([
        ("user.name", ("가", "p1")),
        ("color", ("red", "p1")),
        ("radio", ("On", "p1")),
    ]);
    let out = propose_with_font(data, &values, &BTreeMap::new(), false, Some(font))?;
    let doc = Document::load_mem(&out)?;
    assert_eq!(
        lopdf::decode_text_string(doc.get_dictionary((5, 0))?.get(b"V")?)?,
        "가"
    );
    assert!(!doc.get_dictionary((6, 0))?.has(b"V"));
    assert_eq!(doc.get_dictionary((9, 0))?.get(b"AS")?.as_name()?, b"On");
    assert_eq!(doc.get_dictionary((7, 0))?.get(b"V")?.as_str()?, b"red");
    assert!(doc
        .objects
        .values()
        .any(|o| o.as_stream().is_ok_and(|s| s.content == font)));
    Ok(())
}

fn paint(
    doc: &mut Document,
    widget: ObjectId,
    appearance: ObjectId,
    x: f32,
    y: f32,
) -> ResultPdf<()> {
    let page = doc
        .get_pages()
        .into_values()
        .find(|&p| {
            doc.get_dictionary(p)
                .and_then(|d| d.get(b"Annots"))
                .and_then(Object::as_array)
                .is_ok_and(|a| a.iter().any(|o| o.as_reference().ok() == Some(widget)))
        })
        .ok_or("missing widget")?;
    let key = format!("Lattice{}", appearance.0);
    doc.add_xobject(page, key.clone(), appearance)?;
    doc.add_page_contents(
        page,
        format!("\nq 1 0 0 1 {x} {y} cm /{key} Do Q\n").into_bytes(),
    )?;
    doc.get_dictionary_mut(page)?
        .get_mut(b"Annots")?
        .as_array_mut()?
        .retain(|a| a.as_reference().ok() != Some(widget));
    Ok(())
}
#[test]
fn rotated_pages_shared_widgets_and_choices() -> ResultPdf<()> {
    let mut d = Document::with_version("1.7");
    let pages = d.new_object_id();
    let widget = || dictionary! {"Type"=>"Annot","Subtype"=>"Widget","Rect"=>vec![10.into(),20.into(),110.into(),50.into()]};
    let a = d.add_object(widget());
    let b = d.add_object(widget());
    let shared=d.add_object(dictionary!{"FT"=>"Tx","T"=>Object::string_literal("name"),"Kids"=>vec![a.into(),b.into()]});
    for id in [a, b] {
        d.get_dictionary_mut(id)?.set("Parent", shared)
    }
    let mut check = widget();
    check.set("FT", "Btn");
    check.set("T", Object::string_literal("check"));
    let c = d.add_object(check);
    let mut combo = widget();
    combo.set("FT", "Ch");
    combo.set("Ff", 131072);
    combo.set("T", Object::string_literal("combo"));
    combo.set(
        "Opt",
        vec![
            Object::string_literal("Red"),
            Object::string_literal("Blue"),
        ],
    );
    let e = d.add_object(combo);
    let mut kids = vec![];
    for (rotate, x, y) in [(0, a, c), (90, b, e)] {
        let page=d.add_object(dictionary!{"Type"=>"Page","Parent"=>pages,"Rotate"=>rotate,"MediaBox"=>vec![0.into(),0.into(),300.into(),400.into()],"Annots"=>vec![x.into(),y.into()]});
        kids.push(Object::Reference(page));
    }
    d.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>2,"Kids"=>kids}.into(),
    );
    let root=d.add_object(dictionary!{"Type"=>"Catalog","Pages"=>pages,"AcroForm"=>dictionary!{"Fields"=>vec![shared.into(),c.into(),e.into()]}});
    d.trailer.set("Root", root);
    let mut data = vec![];
    d.save_to(&mut data)?;
    assert_eq!(read(&data)?[0].widgets.len(), 2);
    for flat in [false, true] {
        let out = propose(
            &data,
            &BTreeMap::from([
                ("name", ("Kim", "p")),
                ("check", ("Yes", "p")),
                ("combo", ("Blue", "p")),
            ]),
            &BTreeMap::new(),
            flat,
        )?;
        let doc = Document::load_mem(&out)?;
        let pages = doc.get_pages();
        assert_eq!(doc.get_dictionary(pages[&2])?.get(b"Rotate")?.as_i64()?, 90);
        if flat {
            for id in pages.values() {
                assert_eq!(
                    doc.get_page_content(*id)
                        .windows(3)
                        .filter(|w| *w == b" Do")
                        .count(),
                    2
                )
            }
        } else {
            for id in [a, b] {
                assert!(doc.get_dictionary(id)?.has(b"AP"))
            }
            assert_eq!(doc.get_dictionary(c)?.get(b"AS")?.as_name()?, b"Yes");
            assert_eq!(doc.get_dictionary(e)?.get(b"V")?.as_str()?, b"Blue");
        }
    }
    Ok(())
}
