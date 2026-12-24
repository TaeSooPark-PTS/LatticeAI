use super::super::formula::{parse, relative_form, render, shifted, Dialect, FormulaError};

fn excel(text: &str) -> String {
    render(&parse(text, Dialect::Excel).unwrap_or_else(|error| panic!("{text}: {error}")))
}

#[test]
fn excel_formulas_are_read_and_written_back() {
    for text in [
        "SUM(A1:B2,3)",
        "-A1%",
        "A1+B1*2-C1/4^2",
        "(A1+B1)*2",
        "'My Sheet'!$A$1:$B$2",
        "'It''s'!A1",
        "Sheet1!A:A",
        "SUM(1:3)",
        "SUM($2:$2)",
        "IF(A1>=10,\"a\"\"b\",FALSE)",
        "[1]Sheet1!A1",
        "SUM('Jan:Mar'!B2)",
        "Sales[[#This Row],[Amount]]*2",
        "SUM(Sales[Amount])",
        "INDEX(A1:A9,MATCH(B1,C1:C9,0))",
        "{1,2;3,4}",
        "A1:INDEX(B:B,3)",
        "SUM((A1:A3,C1:C3))",
        "SUM(A1:C3 B2:D4)",
        "IF(A1,,2)",
        "NOW()",
        "1.5E-3*A1",
        "#REF!+1",
        "Sheet1!#REF!",
        "합계*2",
        "A1<>B1",
        "LOG10(A1)",
    ] {
        let first = excel(text);
        assert_eq!(excel(&first), first, "{text}");
        if !text.starts_with(['[', 'S']) {
            assert_eq!(first, text);
        }
    }
    assert_eq!(excel("=_xlfn.XLOOKUP(A1, B:B, C:C)"), "XLOOKUP(A1,B:B,C:C)");
    assert_eq!(excel("+@A1#"), "A1");
    assert_eq!(excel("SUM(Jan:Mar!B2)"), "SUM('Jan:Mar'!B2)");
}

#[test]
fn a_minus_sign_binds_before_a_power_as_in_excel() {
    let expr = parse("-A1^2", Dialect::Excel).expect("formula");
    assert_eq!(render(&expr), "-A1^2");
    assert!(matches!(expr, super::super::formula::Expr::Chain { .. }));
}

#[test]
fn open_document_formulas_become_the_same_tree() {
    for (open, same) in [
        ("of:=SUM([.A1:.B2];3)", "SUM(A1:B2,3)"),
        (
            "of:=[$Sheet2.$A$1]+[$'My Sheet'.B2]",
            "Sheet2!$A$1+'My Sheet'!B2",
        ),
        ("of:=SUM([.A:.A])", "SUM(A:A)"),
        ("of:=[.#REF!]+1", "#REF!+1"),
        ("of:=[$Sheet1.#REF!]", "#REF!"),
        (
            "of:=IF([.A1]>1;\"x\";{1;2|3;4})",
            "IF(A1>1,\"x\",{1,2;3,4})",
        ),
        ("of:=COM.MICROSOFT.CONCAT([.A1])", "CONCAT(A1)"),
        ("msoxl:=SUM(A1,B1)", "SUM(A1,B1)"),
    ] {
        let expr = parse(open, Dialect::OpenFormula).unwrap_or_else(|_| panic!("{open}"));
        assert_eq!(render(&expr), same);
    }
}

#[test]
fn copies_have_one_relative_form_and_shifting_makes_them() {
    let model = parse("SUM(B2:B$9)*$C3", Dialect::Excel).expect("formula");
    let copy = shifted(&model, 2, 1);
    assert_eq!(render(&copy), "SUM(C4:C$9)*$C5");
    assert_eq!(relative_form(&model, 9, 1), relative_form(&copy, 11, 2));
    assert_ne!(relative_form(&model, 9, 1), relative_form(&copy, 11, 3));
}

#[test]
fn broken_and_hostile_formulas_are_refused_without_a_crash() {
    for text in [
        "", "SUM(", "A1+", "\"open", "1 2", ")", "A1!B1!C1", "{1,2", "[x", "SUM(A1))",
    ] {
        assert!(parse(text, Dialect::Excel).is_err(), "{text}");
        let _ = parse(text, Dialect::OpenFormula);
    }
    for text in ["(".repeat(60_000), "-".repeat(60_000), "F(".repeat(30_000)] {
        assert!(parse(&text, Dialect::Excel).is_err());
    }
    let percents = format!("A1{}", "%".repeat(60_000));
    assert_eq!(parse(&percents, Dialect::Excel), Err(FormulaError::Limit));
    let long = format!("A1{}", "+A1".repeat(20_000));
    assert!(parse(&long, Dialect::Excel).is_ok());
}
