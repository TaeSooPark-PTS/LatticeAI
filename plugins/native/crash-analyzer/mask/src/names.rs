//! Names that say a value is private, in English and Korean.

use crate::Kind;

/// Splits a name into lower-case words: `dbPassword`, `DB_PASSWORD` and `db-password` all give
/// `db` and `password`.
pub fn words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let letters: Vec<char> = name.chars().collect();
    for (index, letter) in letters.iter().enumerate() {
        if !letter.is_alphanumeric() {
            push(&mut words, &mut word);
            continue;
        }
        let previous = index.checked_sub(1).and_then(|before| letters.get(before));
        let next = letters.get(index + 1);
        let starts_word = letter.is_uppercase()
            && (previous.is_some_and(|c| c.is_lowercase() || c.is_ascii_digit())
                || (previous.is_some_and(|c| c.is_uppercase())
                    && next.is_some_and(|c| c.is_lowercase())));
        if starts_word {
            push(&mut words, &mut word);
        }
        word.extend(letter.to_lowercase());
    }
    push(&mut words, &mut word);
    words
}

fn push(words: &mut Vec<String>, word: &mut String) {
    if !word.is_empty() {
        words.push(std::mem::take(word));
    }
}

const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "passwds",
    "passwords",
    "passphrase",
    "passcode",
    "pwd",
    "pw",
    "pass",
    "secret",
    "secrets",
    "token",
    "tokens",
    "apikey",
    "credential",
    "credentials",
    "creds",
    "authorization",
    "auth",
    "bearer",
    "jwt",
    "otp",
    "totp",
    "pin",
    "cvv",
    "cvc",
    "cookie",
    "cookies",
    "dsn",
    "webhook",
    "mnemonic",
    "privkey",
    "privatekey",
    "secretkey",
    "accesskey",
    "sessionid",
    "csrf",
    "xsrf",
    "oauth",
];

/// Pairs of neighbouring words that are private together, though neither is alone.
const SECRET_PAIRS: &[(&str, &str)] = &[
    ("api", "key"),
    ("private", "key"),
    ("access", "key"),
    ("secret", "key"),
    ("encryption", "key"),
    ("signing", "key"),
    ("master", "key"),
    ("aes", "key"),
    ("hmac", "key"),
    ("session", "id"),
    ("session", "key"),
    ("connection", "string"),
    ("database", "url"),
    ("db", "url"),
    ("recovery", "phrase"),
    ("seed", "phrase"),
];

/// Last words that turn a private name into a harmless one: `token_count`, `password_len`.
const HARMLESS_ENDS: &[&str] = &[
    "count", "len", "length", "size", "kind", "type", "index", "idx", "pos", "position", "limit",
    "max", "min", "ttl", "enabled", "valid", "required", "expires", "expiry", "num", "offset",
    "policy", "stream", "tree", "ptr",
];

const PERSONAL: &[(&[&str], Kind)] = &[
    (&["email"], Kind::Email),
    (&["mail"], Kind::Email),
    (&["phone"], Kind::Phone),
    (&["mobile"], Kind::Phone),
    (&["tel"], Kind::Phone),
    (&["ssn"], Kind::NationalId),
    (&["rrn"], Kind::NationalId),
    (&["passport"], Kind::NationalId),
    (&["jumin"], Kind::NationalId),
    (&["national", "id"], Kind::NationalId),
    (&["resident", "number"], Kind::NationalId),
    (&["driver", "license"], Kind::NationalId),
    (&["card", "number"], Kind::Card),
    (&["card", "no"], Kind::Card),
    (&["account", "number"], Kind::Account),
    (&["account", "no"], Kind::Account),
    (&["iban"], Kind::Account),
    (&["full", "name"], Kind::Person),
    (&["first", "name"], Kind::Person),
    (&["last", "name"], Kind::Person),
    (&["customer", "name"], Kind::Person),
    (&["birthday"], Kind::Person),
    (&["birthdate"], Kind::Person),
    (&["birth", "date"], Kind::Person),
    (&["dob"], Kind::Person),
    (&["home", "address"], Kind::Address),
    (&["street", "address"], Kind::Address),
    (&["postal", "address"], Kind::Address),
];

/// Korean names, looked for anywhere in the name, because Korean compounds have no word marks.
const KOREAN: &[(&str, Kind)] = &[
    ("비밀번호", Kind::Secret),
    ("비밀 번호", Kind::Secret),
    ("비번", Kind::Secret),
    ("패스워드", Kind::Secret),
    ("암호", Kind::Secret),
    ("토큰", Kind::Secret),
    ("인증번호", Kind::Secret),
    ("인증키", Kind::Secret),
    ("인증서", Kind::Secret),
    ("비밀키", Kind::Secret),
    ("개인키", Kind::Secret),
    ("시크릿", Kind::Secret),
    ("주민등록번호", Kind::NationalId),
    ("주민번호", Kind::NationalId),
    ("외국인등록번호", Kind::NationalId),
    ("여권", Kind::NationalId),
    ("운전면허", Kind::NationalId),
    ("카드번호", Kind::Card),
    ("계좌", Kind::Account),
    ("전화", Kind::Phone),
    ("휴대폰", Kind::Phone),
    ("핸드폰", Kind::Phone),
    ("연락처", Kind::Phone),
    ("이메일", Kind::Email),
    ("메일", Kind::Email),
    ("주소", Kind::Address),
    ("성명", Kind::Person),
    ("이름", Kind::Person),
    ("생년월일", Kind::Person),
];

/// Korean endings that turn a private name into a harmless one.
const KOREAN_HARMLESS_ENDS: &[&str] =
    &["개수", "길이", "크기", "종류", "여부", "횟수", "정책", "화"];

/// The kind of value that a variable, field or setting of this name holds, if it is private.
pub fn kind_of_name(name: &str) -> Option<Kind> {
    let trimmed = name.trim();
    if let Some((_, kind)) = KOREAN.iter().find(|(word, _)| trimmed.contains(word)) {
        return (!KOREAN_HARMLESS_ENDS
            .iter()
            .any(|end| trimmed.ends_with(end)))
        .then_some(*kind);
    }
    let words = words(trimmed);
    if words
        .last()
        .is_some_and(|last| HARMLESS_ENDS.contains(&last.as_str()))
    {
        return None;
    }
    let plain = |word: &str| {
        word.trim_end_matches(|c: char| c.is_ascii_digit())
            .to_owned()
    };
    let words: Vec<String> = words.iter().map(|word| plain(word)).collect();
    if words
        .iter()
        .any(|word| SECRET_WORDS.contains(&word.as_str()))
        || words
            .windows(2)
            .any(|pair| SECRET_PAIRS.contains(&(pair[0].as_str(), pair[1].as_str())))
    {
        return Some(Kind::Secret);
    }
    PERSONAL
        .iter()
        .find(|(wanted, _)| words.windows(wanted.len()).any(|found| found == *wanted))
        .map(|(_, kind)| *kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_split_the_way_people_write_them() {
        assert_eq!(words("dbPassword"), ["db", "password"]);
        assert_eq!(words("DB_PASSWORD"), ["db", "password"]);
        assert_eq!(words("HTTPServerURL2"), ["http", "server", "url2"]);
        assert_eq!(words("관리자_비밀번호"), ["관리자", "비밀번호"]);
    }

    #[test]
    fn private_names_are_known() {
        for name in [
            "password",
            "dbPassword",
            "DB_PASSWORD",
            "user.passwd",
            "api_key",
            "API-Key",
            "apiKey2",
            "access_token",
            "refreshToken",
            "AWS_SECRET_ACCESS_KEY",
            "authorization",
            "sessionId",
            "비밀번호",
            "관리자비밀번호",
            "인증번호",
            "password1",
            "OPENAI_API_KEY",
            "m_pwd",
            "DATABASE_URL",
        ] {
            assert_eq!(kind_of_name(name), Some(Kind::Secret), "{name}");
        }
        assert_eq!(kind_of_name("customer_email"), Some(Kind::Email));
        assert_eq!(kind_of_name("주민등록번호"), Some(Kind::NationalId));
        assert_eq!(kind_of_name("계좌번호"), Some(Kind::Account));
        assert_eq!(kind_of_name("home_address"), Some(Kind::Address));
    }

    #[test]
    fn everyday_names_stay_readable() {
        for name in [
            "token_count",
            "password_len",
            "name",
            "address",
            "key",
            "index",
            "passenger",
            "compass",
            "tokenizer",
            "monkey",
            "keyboard",
            "spinner",
            "author",
            "합계",
            "개수",
            "토큰개수",
            "암호화",
            "total",
            "path",
            "message",
        ] {
            assert_eq!(kind_of_name(name), None, "{name}");
        }
    }
}
