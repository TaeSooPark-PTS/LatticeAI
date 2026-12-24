use super::*;
use lopdf::{
    content::{Content, Operation},
    dictionary, Document, Object, ObjectId, Stream,
};
type ResultPdf<T> = Result<T, Box<dyn std::error::Error>>;
pub struct Entry {
    pub name: String,
    pub required: bool,
    pub checkbox: bool,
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
    for item in doc.dereference(form.get(b"Fields")?)?.1.as_array()? {
        let id = item.as_reference()?;
        let d = doc.get_dictionary(id)?;
        let flags = d.get(b"Ff").and_then(Object::as_i64).unwrap_or_default();
        let kind = d.get(b"FT")?.as_name()?;
        if flags & 1 != 0
            || d.has(b"Kids")
            || !(kind == b"Tx" || kind == b"Btn" && flags & 0xc000 == 0)
        {
            return Err("unsupported or protected field".into());
        }
        fields.push(Entry {
            name: lopdf::decode_text_string(d.get(b"T")?)?,
            required: flags & 2 != 0,
            checkbox: kind == b"Btn",
            id,
        });
    }
    Ok(fields)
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
        if !value.is_ascii() || value.chars().any(char::is_control) {
            return Err("requires embedded font".into());
        }
        let rect = doc
            .get_dictionary(f.id)?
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
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 10.into()]),
                Operation::new("Td", vec![2.into(), 3.into()]),
                Operation::new("Tj", vec![Object::string_literal(label)]),
                Operation::new("ET", vec![]),
            ],
        }
        .encode()?;
        let bbox: Vec<Object> = vec![0.into(), 0.into(), (right - x).into(), (top - y).into()];
        let font = dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"};
        let resources = dictionary! {"Font"=>dictionary!{"F1"=>font}};
        let form =
            dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>bbox,"Resources"=>resources};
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
        let d = doc.get_dictionary_mut(f.id)?;
        d.remove(b"AA");
        if f.checkbox {
            d.set("AS", Object::Name(value.as_bytes().to_vec()));
            d.set("V", Object::Name(value.as_bytes().to_vec()));
        } else {
            d.set("V", Object::string_literal(value))
        }
        d.set("AP", dictionary! {"N"=>normal});
        if flatten {
            let page = doc
                .get_pages()
                .into_values()
                .find(|&p| {
                    doc.get_dictionary(p)
                        .and_then(|d| d.get(b"Annots"))
                        .and_then(Object::as_array)
                        .is_ok_and(|a| a.iter().any(|o| o.as_reference().ok() == Some(f.id)))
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
                .retain(|a| a.as_reference().ok() != Some(f.id));
        }
    }
    if flatten {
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
