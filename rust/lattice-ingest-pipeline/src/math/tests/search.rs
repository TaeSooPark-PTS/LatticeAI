use super::*;

const PAPER: &str = "질량과 에너지는 다음과 같다.\n\n$$E = m c^2$$\n\n여기서 $E$는 에너지, $m$은 질량이고 $c$는 빛의 속도이다.\n\nThe force is\n\n$$F = m_0 a + \\alpha v$$\n\nwhere $m_0$ is the rest mass, a is the acceleration and $\\alpha$ denotes the drag (in kg/s, measured).\n\n- $v$: velocity of the body\n\n$x$는 증가한다. $x$ is positive.\n\n$$x + \\mathbf{m} + \\phi^2$$\n";

fn found(query: &str) -> Vec<(usize, bool)> {
    let formulas = extract_math(PAPER, Markup::Markdown);
    let display: Vec<Math> = formulas.into_iter().filter(|math| math.display).collect();
    find_symbol(&display, query)
        .into_iter()
        .map(|found| (found.formula, found.exact))
        .collect()
}

#[test]
fn a_symbol_is_found_however_it_is_typed() {
    for query in ["\\alpha", "α", "alpha", " $\\alpha$ "] {
        assert_eq!(found(query), [(1, true)], "{query}");
    }
    assert_eq!(found("m"), [(0, true), (1, false), (2, false)]);
    for query in ["m_0", "m_{0}", "$m_0$"] {
        assert_eq!(found(query), [(1, true)], "{query}");
    }
    for query in ["φ", "ϕ", "varphi", "\\phi"] {
        assert_eq!(found(query), [(2, true)], "{query}");
    }
    for query in ["", "+", "2", "beta", "\\frac{"] {
        assert_eq!(found(query), [], "{query}");
    }
}

#[test]
fn meanings_come_from_the_words_around_the_formulas() {
    let formulas = extract_math(PAPER, Markup::Markdown);
    let meanings = |index: usize| {
        formulas
            .iter()
            .filter(|math| math.display)
            .nth(index)
            .expect("formula")
            .meanings
            .iter()
            .map(|found| (found.symbol.as_str(), found.meaning.as_str()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        meanings(0),
        [("E", "에너지"), ("c", "빛의 속도"), ("m", "질량")]
    );
    assert_eq!(
        meanings(1),
        [
            ("\\alpha", "drag (in kg/s, measured)"),
            ("a", "acceleration"),
            ("m_{0}", "rest mass"),
            ("v", "velocity of the body"),
        ]
    );
    assert_eq!(meanings(2), []);
    let found = find_meaning(&formulas, "rest MASS");
    assert!(found.iter().all(|(_, meaning)| meaning.symbol == "m_{0}"));
    assert!(!found.is_empty());
    assert!(find_meaning(&formulas, " ").is_empty());
}

#[test]
fn statements_about_values_are_not_meanings() {
    for text in [
        "$x$는 증가한다.",
        "$x$는 작지만 중요하다.",
        "$x$ is small.",
        "$x$: ",
        "여기서 $x$는 0보다 크다.",
        "$x$는 $y$보다 크다.",
        "$x=1$ is the start.",
    ] {
        let formulas = extract_math(text, Markup::Markdown);
        assert!(
            formulas.iter().all(|math| math.meanings.is_empty()),
            "{text} {:?}",
            formulas[0].meanings
        );
    }
}

#[test]
fn the_nearest_statement_wins() {
    let text =
        "$T = 1$ where $T$ is the period.\n\n$2T$\n\nLater $3T$, where $T$ is the temperature.";
    let formulas = extract_math(text, Markup::Markdown);
    assert_eq!(formulas[0].meanings[0].meaning, "period");
    let last = formulas.last().expect("formula");
    assert_eq!(last.meanings[0].meaning, "temperature");
}

#[test]
fn symbols_list_indexed_letters_once() {
    let (tree, _) = parse_latex(r"x_i + x_i^2 + \hat{y} + A' + \sin z + \mathrm{Re}");
    assert_eq!(
        symbols(&tree),
        [r"A^{\prime}", r"\hat{y}", r"\mathrm{Re}", "i", "x_{i}", "z"]
    );
}
