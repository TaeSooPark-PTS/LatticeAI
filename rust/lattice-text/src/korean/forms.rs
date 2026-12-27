//! One form for text that is written in several ways: decomposed syllables, full-width letters,
//! Chinese characters with a Korean reading, and Korean words with a common English short form.

use std::borrow::Cow;

use hanja_hangul::Converter;
use icu_normalizer::ComposingNormalizerBorrowed;

use super::syllable::is_hangul;

/// Korean words and the short form that people write in their place.
const SHORT_FORMS: [(&str, &str); 40] = [
    ("검색증강생성", "rag"),
    ("대규모언어모델", "llm"),
    ("거대언어모델", "llm"),
    ("광학문자인식", "ocr"),
    ("애플리케이션프로그래밍인터페이스", "api"),
    ("음성인식", "asr"),
    ("음성합성", "tts"),
    ("단일로그인", "sso"),
    ("인공지능", "ai"),
    ("기계학습", "ml"),
    ("머신러닝", "ml"),
    ("자연어처리", "nlp"),
    ("사물인터넷", "iot"),
    ("가상현실", "vr"),
    ("데이터베이스", "db"),
    ("운영체제", "os"),
    ("중앙처리장치", "cpu"),
    ("그래픽처리장치", "gpu"),
    ("양해각서", "mou"),
    ("비밀유지계약", "nda"),
    ("비밀유지계약서", "nda"),
    ("의향서", "loi"),
    ("제안요청서", "rfp"),
    ("서비스수준협약", "sla"),
    ("핵심성과지표", "kpi"),
    ("고객관계관리", "crm"),
    ("전사적자원관리", "erp"),
    ("공급망관리", "scm"),
    ("투자수익률", "roi"),
    ("기업공개", "ipo"),
    ("국내총생산", "gdp"),
    ("부가가치세", "vat"),
    ("부가세", "vat"),
    ("최고경영자", "ceo"),
    ("최고재무책임자", "cfo"),
    ("최고기술책임자", "cto"),
    ("자유무역협정", "fta"),
    ("자주묻는질문", "faq"),
    ("사용자인터페이스", "ui"),
    ("사용자경험", "ux"),
];

/// A Chinese character that Korean text can hold. Kana is none.
pub fn is_hanja(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}')
}

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}')
}

/// The text with composed syllables and ordinary letters, digits and signs.
pub fn folded(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    ComposingNormalizerBorrowed::new_nfkc().normalize(text)
}

/// The Korean reading of a word that has Chinese characters, such as `계약서` for `契約書`.
///
/// `None` for a word without them, for Japanese, and for characters without a known reading.
pub fn reading(word: &str) -> Option<String> {
    if !word.chars().any(is_hanja) || word.chars().any(is_kana) {
        return None;
    }
    let read = Converter::global().convert(word);
    read.chars().all(is_hangul).then(|| read.into_owned())
}

/// The folded text with every Korean reading in place of its Chinese characters.
pub fn read_aloud(text: &str) -> Cow<'_, str> {
    let folded = folded(text);
    if !folded.chars().any(is_hanja) || folded.chars().any(is_kana) {
        return folded;
    }
    Cow::Owned(Converter::global().convert(&folded).into_owned())
}

/// Other ways to write a lowercase word: its short form, or the words that a short form stands for.
pub fn other_names(word: &str) -> impl Iterator<Item = &'static str> + '_ {
    SHORT_FORMS.iter().filter_map(move |(long, short)| {
        if *long == word {
            Some(*short)
        } else {
            (*short == word).then_some(*long)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_forms_fold_into_one() {
        for (written, same) in [
            (
                "\u{1100}\u{1168}\u{110B}\u{1163}\u{11A8}\u{1109}\u{1165}",
                "계약서",
            ),
            ("ＡＰＩ　２．０", "API 2.0"),
            ("㈜한빛 ㎏", "(주)한빛 kg"),
            ("plain", "plain"),
        ] {
            assert_eq!(folded(written), same);
        }
    }

    #[test]
    fn chinese_characters_are_read_in_korean() {
        for (written, read) in [
            ("契約書", "계약서"),
            ("新제품", "신제품"),
            ("女性", "여성"),
            ("新女性", "신여성"),
            ("樂園", "낙원"),
        ] {
            assert_eq!(reading(written).as_deref(), Some(read), "{written}");
        }
        assert_eq!(reading("계약서"), None);
        assert_eq!(reading("食べ物"), None);
        assert_eq!(read_aloud("契約書를 檢討"), "계약서를 검토");
        assert_eq!(read_aloud("東京の天気"), "東京の天気");
    }

    #[test]
    fn short_forms_work_in_both_directions() {
        assert_eq!(other_names("인공지능").collect::<Vec<_>>(), ["ai"]);
        assert_eq!(
            other_names("ml").collect::<Vec<_>>(),
            ["기계학습", "머신러닝"]
        );
        assert_eq!(other_names("회의").count(), 0);
    }
}
