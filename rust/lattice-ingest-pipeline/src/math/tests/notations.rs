use super::super::{mathml, MathNote};
use super::*;

fn latex(source: &str) -> String {
    let (tree, notes) = parse_latex(source);
    assert_eq!(notes, [], "{source}");
    stable(&tree, source);
    to_latex(&tree)
}

fn from_mathml(source: &str) -> String {
    let element = Element::from_html(&format!("<math>{source}</math>")).expect("element");
    let (tree, _) = mathml::read(&element);
    stable(&tree, source);
    to_latex(&tree)
}

#[test]
fn latex_is_normalized_without_changing_its_meaning() {
    for (source, expected) in [
        ("E = m c^2", "E=mc^{2}"),
        (r"\frac12", r"\frac{1}{2}"),
        (r"\frac{a}{b}", r"\frac{a}{b}"),
        (r"{a+b \over c}", r"\frac{a+b}{c}"),
        (r"{n \choose k}", r"\binom{n}{k}"),
        (r"x_i^2", "x_{i}^{2}"),
        (r"x^2_i", "x_{i}^{2}"),
        (r"f''(x)", r"f^{\prime\prime}(x)"),
        (r"\sqrt[3]{x+1}", r"\sqrt[{3}]{x+1}"),
        (r"\alpha x \le \beta", r"\alpha x\le\beta"),
        (r"\sum_{i=1}^n a_i", r"\sum_{i=1}^{n}a_{i}"),
        (r"\int\limits_0^1 x\,dx", r"\int\limits_{0}^{1}x\,dx"),
        (r"\left( \frac{a}{b} \right]", r"\left(\frac{a}{b}\right]"),
        (r"\left. x \right|_{0}", r"\left.x\right|_{0}"),
        (r"\lim_{x \to 0} \sin x", r"\lim_{x\to0}\sin x"),
        (
            r"\operatorname*{argmax}_x f",
            r"\operatorname*{argmax}_{x}f",
        ),
        (r"\mathbf{x}^\top A", r"\mathbf{x}^{\top}A"),
        (r"3.14 \times 10^{-5}", r"3.14\times10^{-5}"),
        (r"12 34", "12 34"),
        (r"\text{if } x > 0", r"\text{if }x>0"),
        (r"\mathrm{kg}", r"\mathrm{kg}"),
        (
            r"\overset{a}{\underset{b}{X}}",
            r"\overset{a}{\underset{b}{X}}",
        ),
        (r"\xrightarrow[a]{b}", r"\to\limits_{a}^{b}"),
        (r"\{a\} \% \| x", r"\{a\}\%\Vert x"),
        (r"a \not= b", r"a\ne b"),
        (r"속도 = \frac{거리}{시간}", r"속도=\frac{거리}{시간}"),
        ("a % note\n + b", "a+b"),
    ] {
        assert_eq!(latex(source), expected, "{source}");
    }
}

#[test]
fn matrices_and_alignments_keep_their_cells() {
    for source in [
        r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
        r"\begin{cases} x & x>0 \\ -x & \text{else} \end{cases}",
        r"\begin{array}{c|c} 1 & 2 \\[2pt] [3] & * \end{array}",
        r"\begin{align*} a &= b \\ &= c \\ \end{align*}",
        r"\begin{matrix} a \\ [b] \\ *c \end{matrix}",
    ] {
        latex(source);
    }
    let (tree, _) = parse_latex(r"\begin{matrix} a & b \\ c & \end{matrix}");
    let Node::Matrix { rows, .. } = tree else {
        panic!("matrix expected");
    };
    assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2]);
}

#[test]
fn unknown_and_broken_latex_is_kept_and_noted() {
    let (tree, notes) = parse_latex(r"\foo{x} + 1");
    assert_eq!(notes, [MathNote::UnknownCommand { name: "foo".into() }]);
    assert_eq!(to_latex(&tree), r"\foo{x}+1");
    stable(&tree, "foo");
    for source in [
        r"\frac{a",
        "a}",
        r"\left( a",
        r"\begin{matrix} a",
        "\\",
        r"\end{x}",
        "x^",
    ] {
        let (tree, notes) = parse_latex(source);
        assert_eq!(notes, [MathNote::Unreadable], "{source}");
        assert_eq!(tree, Node::Raw(source.trim().into()));
    }
}

#[test]
fn hostile_latex_ends_quickly() {
    let started = std::time::Instant::now();
    for source in [
        "{",
        "\\frac",
        "x^",
        "\\left(",
        "\\begin{matrix}",
        "a_",
        "\\sqrt[",
        "''",
        "$",
    ] {
        let long = source.repeat(200_000 / source.len());
        let _ = parse_latex(&long);
    }
    let (_, notes) = parse_latex(&format!("{}x{}", "{".repeat(60), "}".repeat(60)));
    assert_eq!(notes, []);
    assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
}

#[test]
fn random_latex_reads_back_as_the_same_tree() {
    const PARTS: &[&str] = &[
        "a",
        "x",
        "12",
        "3.5",
        ".",
        "+",
        "=",
        "(",
        ")",
        "[",
        "]",
        "|",
        "'",
        "^",
        "_",
        "{",
        "}",
        "&",
        " ",
        ",",
        "*",
        "가",
        "나다",
        r"\alpha",
        r"\frac",
        r"\sqrt",
        r"\sum",
        r"\sin",
        r"\lim",
        r"\limits",
        r"\left(",
        r"\right)",
        r"\left.",
        r"\right|",
        r"\mathbf",
        r"\mathrm",
        r"\hat",
        r"\text{a b}",
        r"\,",
        r"\quad",
        r"\begin{matrix}",
        r"\end{matrix}",
        r"\\",
        r"\overset",
        r"\underset",
        r"\{",
        r"\}",
        r"\not",
        r"\to",
        r"\over",
        "~",
        r"\operatorname{ab}",
        r"\%",
    ];
    let mut random = Random(3);
    let mut read = 0;
    for _ in 0..60_000 {
        let length = 1 + random.below(9);
        let source: String = (0..length).map(|_| random.pick(PARTS)).collect();
        let (tree, notes) = parse_latex(&source);
        if notes.is_empty() {
            read += 1;
            stable(&tree, &source);
        }
    }
    assert!(read > 10_000, "{read}");
}

#[test]
fn mathml_becomes_the_same_latex() {
    for (source, expected) in [
        (
            "<mi>E</mi><mo>=</mo><mi>m</mi><msup><mi>c</mi><mn>2</mn></msup>",
            "E=mc^{2}",
        ),
        (
            "<munderover><mo>&sum;</mo><mrow><mi>i</mi><mo>=</mo><mn>1</mn></mrow><mi>n</mi></munderover><msub><mi>a</mi><mi>i</mi></msub>",
            r"\sum_{i=1}^{n}a_{i}",
        ),
        (
            "<mfrac><mrow><mo>&minus;</mo><mi>b</mi></mrow><mrow><mn>2</mn><mo>&InvisibleTimes;</mo><mi>a</mi></mrow></mfrac>",
            r"\frac{-b}{2a}",
        ),
        ("<mroot><mi>x</mi><mn>3</mn></mroot>", r"\sqrt[{3}]{x}"),
        ("<mi>sin</mi><mi>&theta;</mi>", r"\sin\theta"),
        ("<mover><mi>v</mi><mo>&rarr;</mo></mover>", r"\vec{v}"),
        ("<mi mathvariant='bold'>x</mi>", r"\mathbf{x}"),
        ("<mi>𝐱</mi><mi>ℝ</mi>", r"\mathbf{x}\mathbb{R}"),
        (
            "<mfenced open='[' close=')'><mi>a</mi><mi>b</mi></mfenced>",
            r"\left[a,b\right)",
        ),
        (
            "<mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>0</mn></mtd></mtr></mtable>",
            r"\begin{matrix}1&0\end{matrix}",
        ),
        (
            "<semantics><mi>x</mi><annotation encoding='application/x-tex'>x</annotation></semantics>",
            "x",
        ),
        ("<mtext>if 50% $</mtext>", r"\text{if 50\% \$}"),
        ("<mspace width='1em'/><mi>kg</mi><mi>m</mi>", r"\mathrm{kg}m"),
        (
            "<mmultiscripts><mi>C</mi><mn>6</mn><none/><mprescripts/><none/><mn>14</mn></mmultiscripts>",
            "{}^{14}C_{6}",
        ),
    ] {
        assert_eq!(from_mathml(source), expected, "{source}");
    }
}

#[test]
fn random_mathml_reads_back_as_the_same_tree() {
    fn element(random: &mut Random, depth: usize) -> String {
        if depth == 0 || random.below(3) == 0 {
            let name = random.pick(&["mi", "mn", "mo", "mtext"]);
            let text = random.pick(&[
                "x", "12", "+", "sin", "kg", "α", "&lt;", "{", "\\", "%", "가나", "[", "∑", "^",
                "'", "→", "1.5", "a1", "", "&amp;", "~", "∫", "_", "|", "‖", "*", "ℝ", "°",
            ]);
            return format!("<{name}>{text}</{name}>");
        }
        let name = random.pick(&[
            "mrow",
            "mfrac",
            "msqrt",
            "mroot",
            "msub",
            "msup",
            "msubsup",
            "munder",
            "mover",
            "munderover",
            "mfenced",
            "mtable",
            "mphantom",
        ]);
        let mut inside = String::new();
        for _ in 0..1 + random.below(3) {
            let part = element(random, depth - 1);
            if name == "mtable" {
                inside.push_str(&format!("<mtr><mtd>{part}</mtd></mtr>"));
            } else {
                inside.push_str(&part);
            }
        }
        format!("<{name}>{inside}</{name}>")
    }
    let mut random = Random(11);
    for _ in 0..20_000 {
        from_mathml(&element(&mut random, 3));
    }
}
