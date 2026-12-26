use std::collections::HashMap;
use std::sync::LazyLock;

use super::{styled, Node};

/// LaTeX commands of single characters. The first command of a character is the one written.
const IDENTIFIERS: &str = "alpha α beta β gamma γ delta δ varepsilon ε epsilon ϵ zeta ζ eta η \
    theta θ vartheta ϑ iota ι kappa κ varkappa ϰ lambda λ mu μ nu ν xi ξ omicron ο pi π varpi ϖ \
    rho ρ varrho ϱ sigma σ varsigma ς tau τ upsilon υ varphi φ phi ϕ chi χ psi ψ omega ω \
    Gamma Γ Delta Δ Theta Θ Lambda Λ Xi Ξ Pi Π Sigma Σ Upsilon Υ Phi Φ Psi Ψ Omega Ω \
    hbar ℏ ell ℓ imath ı jmath ȷ Re ℜ Im ℑ wp ℘ aleph ℵ beth ℶ infty ∞ emptyset ∅ varnothing ∅ \
    mho ℧ degree °";

const OPERATORS: &str = "times × div ÷ pm ± mp ∓ cdot ⋅ ast ∗ star ⋆ circ ∘ bullet ∙ \
    le ≤ leq ≤ ge ≥ geq ≥ ne ≠ neq ≠ equiv ≡ approx ≈ cong ≅ sim ∼ simeq ≃ propto ∝ ll ≪ gg ≫ \
    leqslant ⩽ geqslant ⩾ prec ≺ succ ≻ preceq ⪯ succeq ⪰ asymp ≍ doteq ≐ \
    in ∈ notin ∉ ni ∋ subset ⊂ supset ⊃ subseteq ⊆ supseteq ⊇ subsetneq ⊊ nsubseteq ⊈ \
    cup ∪ cap ∩ setminus ∖ uplus ⊎ sqcup ⊔ sqcap ⊓ \
    sum ∑ prod ∏ coprod ∐ int ∫ iint ∬ iiint ∭ oint ∮ bigcup ⋃ bigcap ⋂ bigoplus ⨁ bigotimes ⨂ \
    bigvee ⋁ bigwedge ⋀ partial ∂ nabla ∇ forall ∀ exists ∃ nexists ∄ neg ¬ lnot ¬ \
    land ∧ wedge ∧ lor ∨ vee ∨ oplus ⊕ ominus ⊖ otimes ⊗ oslash ⊘ odot ⊙ dagger † ddagger ‡ \
    to → rightarrow → gets ← leftarrow ← leftrightarrow ↔ Rightarrow ⇒ Leftarrow ⇐ \
    Leftrightarrow ⇔ implies ⟹ impliedby ⟸ iff ⟺ mapsto ↦ longrightarrow ⟶ longleftarrow ⟵ \
    uparrow ↑ downarrow ↓ updownarrow ↕ nearrow ↗ searrow ↘ hookrightarrow ↪ \
    rightharpoonup ⇀ rightleftharpoons ⇌ \
    ldots … dots … cdots ⋯ vdots ⋮ ddots ⋱ langle ⟨ rangle ⟩ lfloor ⌊ rfloor ⌋ lceil ⌈ rceil ⌉ \
    Vert ‖ | ‖ parallel ∥ mid ∣ nmid ∤ perp ⊥ bot ⊥ top ⊤ angle ∠ triangle △ square □ \
    vdash ⊢ dashv ⊣ models ⊨ therefore ∴ because ∵ prime ′ surd √ backslash \\ \
    { { } } % % $ $ & & # # _ _ lbrace { rbrace } vert | lvert | rvert | lVert ‖ rVert ‖ \
    lt < gt > colon : lbrack [ rbrack ]";

const FUNCTIONS: &str = "sin cos tan cot sec csc arcsin arccos arctan sinh cosh tanh coth log ln \
    lg exp lim limsup liminf max min sup inf det dim ker deg gcd hom arg Pr";

fn pairs(table: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let mut words = table.split_whitespace();
    std::iter::from_fn(move || Some((words.next()?, words.next()?)))
}

pub fn is_function(name: &str) -> bool {
    FUNCTIONS.split_whitespace().any(|known| known == name)
}

/// Commands with their character and whether it is an identifier.
static BY_COMMAND: LazyLock<HashMap<&str, (&str, bool)>> = LazyLock::new(|| {
    let operators = pairs(OPERATORS).map(|(command, text)| (command, (text, false)));
    let identifiers = pairs(IDENTIFIERS).map(|(command, text)| (command, (text, true)));
    operators.chain(identifiers).collect()
});

/// Characters with their first command and whether they are identifiers.
static BY_TEXT: LazyLock<HashMap<&str, (&str, bool)>> = LazyLock::new(|| {
    let mut known = HashMap::new();
    for (table, letter) in [(IDENTIFIERS, true), (OPERATORS, false)] {
        for (command, text) in pairs(table) {
            known.entry(text).or_insert((command, letter));
        }
    }
    known
});

/// The node that a LaTeX command without arguments stands for.
pub fn command(name: &str) -> Option<Node> {
    match BY_COMMAND.get(name) {
        Some((text, true)) => Some(Node::Identifier((*text).to_string())),
        Some((text, false)) => Some(Node::Operator((*text).to_string())),
        None => is_function(name).then(|| Node::Function(name.to_string())),
    }
}

/// The LaTeX command that writes a character.
pub fn command_for(text: &str) -> Option<&'static str> {
    BY_TEXT.get(text).map(|(command, _)| *command)
}

/// Letters that form words without a sign between them, such as Hangul.
pub fn is_word_letter(ch: char) -> bool {
    matches!(u32::from(ch),
        0x1100..=0x11FF | 0x3040..=0x30FF | 0x3130..=0x318F | 0x3400..=0x9FFF | 0xAC00..=0xD7A3)
}

const ALPHABETS: [&str; 13] = [
    "mathbf",
    "",
    "boldsymbol",
    "mathscr",
    "mathbfscr",
    "mathfrak",
    "mathbb",
    "mathbffrak",
    "mathsf",
    "mathbfsf",
    "mathsfit",
    "mathbfsfit",
    "mathtt",
];

/// Splits a mathematical letter such as `𝐱` or `ℝ` into the plain letter and its font.
fn plain_letter(ch: char) -> Option<(char, &'static str)> {
    let special = match ch {
        'ℎ' => ('h', ""),
        'ℝ' => ('R', "mathbb"),
        'ℂ' => ('C', "mathbb"),
        'ℕ' => ('N', "mathbb"),
        'ℤ' => ('Z', "mathbb"),
        'ℚ' => ('Q', "mathbb"),
        'ℙ' => ('P', "mathbb"),
        'ℍ' => ('H', "mathbb"),
        'ℬ' => ('B', "mathscr"),
        'ℰ' => ('E', "mathscr"),
        'ℱ' => ('F', "mathscr"),
        'ℋ' => ('H', "mathscr"),
        'ℐ' => ('I', "mathscr"),
        'ℒ' => ('L', "mathscr"),
        'ℳ' => ('M', "mathscr"),
        'ℛ' => ('R', "mathscr"),
        _ => ('\0', ""),
    };
    if special.0 != '\0' {
        return Some(special);
    }
    let code = u32::from(ch);
    match code {
        0x1D400..=0x1D6A3 => {
            let at = code - 0x1D400;
            let letter = u8::try_from(at % 52).ok()?;
            let plain = if letter < 26 {
                b'A' + letter
            } else {
                b'a' + letter - 26
            };
            Some((char::from(plain), ALPHABETS[usize::try_from(at / 52).ok()?]))
        }
        0x1D6A8..=0x1D7C9 => {
            let at = code - 0x1D6A8;
            let name = ["mathbf", "", "boldsymbol", "mathbfsf", "mathbfsfit"]
                [usize::try_from(at / 58).ok()?];
            let plain = match at % 58 {
                17 => 'Θ',
                25 => '∇',
                letter @ 0..=24 => char::from_u32(0x391 + letter)?,
                letter @ 26..=50 => char::from_u32(0x3B1 + letter - 26)?,
                letter => ['∂', 'ϵ', 'ϑ', 'ϰ', 'ϕ', 'ϱ', 'ϖ'][usize::try_from(letter - 51).ok()?],
            };
            Some((plain, name))
        }
        0x1D7CE..=0x1D7FF => {
            let at = code - 0x1D7CE;
            let name = ["mathbf", "mathbb", "mathsf", "mathbfsf", "mathtt"]
                [usize::try_from(at / 10).ok()?];
            Some((char::from_digit(at % 10, 10)?, name))
        }
        _ => None,
    }
}

/// The node of one character. Spaces and invisible operators give `None`.
pub fn character(ch: char) -> Option<Node> {
    if let Some((plain, name)) = plain_letter(ch) {
        let node = character(plain)?;
        return Some(if name.is_empty() {
            node
        } else {
            styled(name, node)
        });
    }
    if ch.is_whitespace() || matches!(u32::from(ch), 0x200B..=0x200F | 0x2060..=0x2064 | 0xFEFF) {
        return None;
    }
    let ch = match ch {
        '−' | '‐' | '–' => '-',
        '·' => '⋅',
        '•' => '∙',
        'Ω' => 'Ω',
        'µ' => 'μ',
        '〈' => '⟨',
        '〉' => '⟩',
        '∆' => 'Δ',
        'º' => '°',
        '\'' | '’' => '′',
        _ => ch,
    };
    let text = ch.to_string();
    if ch.is_ascii_digit() {
        return Some(Node::Number(text));
    }
    if matches!(ch, '^' | '~' | '`' | '"' | '@') {
        return Some(Node::Text(text));
    }
    let known = BY_TEXT
        .get(text.as_str())
        .is_some_and(|(_, letter)| *letter);
    if ch.is_alphabetic() || known {
        Some(Node::Identifier(text))
    } else {
        Some(Node::Operator(text))
    }
}

/// Reads plain characters, joining digits into numbers and Hangul into words.
pub fn characters(text: &str) -> Vec<Node> {
    let mut output: Vec<Node> = Vec::new();
    let mut joined = false;
    let chars: Vec<char> = text.chars().collect();
    for (at, ch) in chars.iter().enumerate() {
        let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
        let point = *ch == '.' && at > 0 && digit(at - 1) && digit(at + 1);
        let Some(node) = character(*ch) else {
            joined = false;
            continue;
        };
        match (output.last_mut(), &node) {
            (Some(Node::Number(number)), _) if joined && (point || ch.is_ascii_digit()) => {
                number.push(*ch);
                continue;
            }
            (Some(Node::Identifier(word)), Node::Identifier(_))
                if joined && is_word_letter(*ch) && word.chars().all(is_word_letter) =>
            {
                word.push(*ch);
                continue;
            }
            _ => {}
        }
        joined = true;
        output.push(node);
    }
    output
}

const ACCENTS: &[(&str, &str)] = &[
    ("^", "hat"),
    ("\u{302}", "hat"),
    ("ˆ", "hat"),
    ("¯", "bar"),
    ("ˉ", "bar"),
    ("\u{304}", "bar"),
    ("\u{305}", "overline"),
    ("‾", "overline"),
    ("→", "vec"),
    ("\u{20D7}", "vec"),
    ("⃗", "vec"),
    ("˙", "dot"),
    ("\u{307}", "dot"),
    ("¨", "ddot"),
    ("\u{308}", "ddot"),
    ("~", "tilde"),
    ("˜", "tilde"),
    ("\u{303}", "tilde"),
    ("ˇ", "check"),
    ("\u{30C}", "check"),
    ("˘", "breve"),
    ("\u{306}", "breve"),
    ("´", "acute"),
    ("\u{301}", "acute"),
    ("`", "grave"),
    ("\u{300}", "grave"),
    ("⏞", "overbrace"),
];

pub fn accent_above(mark: &str) -> Option<&'static str> {
    ACCENTS
        .iter()
        .find(|(known, _)| *known == mark)
        .map(|(_, name)| *name)
}

pub fn accent_below(mark: &str) -> Option<&'static str> {
    match mark {
        "_" | "\u{332}" | "‾" | "¯" => Some("underline"),
        "⏟" => Some("underbrace"),
        _ => None,
    }
}

/// Commands that put a mark, a font or a role on one argument.
pub fn takes_body(name: &str) -> bool {
    ACCENTS.iter().any(|(_, known)| *known == name)
        || ALPHABETS.contains(&name) && !name.is_empty()
        || matches!(
            name,
            "underline"
                | "underbrace"
                | "widehat"
                | "widetilde"
                | "overrightarrow"
                | "overleftarrow"
                | "mathring"
                | "dddot"
                | "mathrm"
                | "mathit"
                | "mathnormal"
                | "mathcal"
                | "bm"
                | "pmb"
                | "mathop"
                | "mathrel"
                | "mathbin"
                | "mathord"
                | "mathopen"
                | "mathclose"
                | "mathpunct"
                | "mathinner"
                | "boxed"
                | "phantom"
                | "hphantom"
                | "vphantom"
                | "smash"
                | "cancel"
                | "pmod"
        )
}
