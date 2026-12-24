//! Which names stand for something secret.

/// The words of a name such as `db.userPassword` or `X-Api-Key`, in small letters.
fn words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut before = ' ';
    for letter in name.chars() {
        if !letter.is_alphanumeric() {
            before = ' ';
            continue;
        }
        let starts = before == ' ' || (letter.is_uppercase() && before.is_lowercase());
        match words.last_mut() {
            Some(word) if !starts => word.extend(letter.to_lowercase()),
            _ => words.push(letter.to_lowercase().collect()),
        }
        before = letter;
    }
    words
}

/// Words that make any name secret.
const ALWAYS: [&str; 26] = [
    "password",
    "passwords",
    "passwd",
    "passphrase",
    "passcode",
    "pwd",
    "secret",
    "secrets",
    "credential",
    "credentials",
    "apikey",
    "accesskey",
    "secretkey",
    "privatekey",
    "accesstoken",
    "refreshtoken",
    "authtoken",
    "clientsecret",
    "authorization",
    "cookie",
    "cookies",
    "csrf",
    "xsrf",
    "jwt",
    "otp",
    "비밀번호",
];

/// Words in a row that make a name secret.
const TOGETHER: [[&str; 2]; 14] = [
    ["api", "key"],
    ["access", "key"],
    ["account", "key"],
    ["private", "key"],
    ["encryption", "key"],
    ["signing", "key"],
    ["master", "key"],
    ["shared", "key"],
    ["ssh", "key"],
    ["auth", "key"],
    ["session", "id"],
    ["connection", "string"],
    ["recovery", "code"],
    ["verification", "code"],
];

/// Last words of names that only speak about a secret, such as `token_count` or `password_length`.
const ABOUT: [&str; 34] = [
    "count",
    "counts",
    "length",
    "size",
    "limit",
    "type",
    "kind",
    "usage",
    "used",
    "total",
    "max",
    "min",
    "name",
    "expires",
    "expiry",
    "expired",
    "expiration",
    "ttl",
    "url",
    "uri",
    "endpoint",
    "version",
    "status",
    "valid",
    "enabled",
    "required",
    "policy",
    "age",
    "at",
    "algorithm",
    "error",
    "rate",
    "path",
    "file",
];

/// True when what stands under this name must not be shown.
pub fn is_secret(name: &str) -> bool {
    let words = words(name);
    let Some(last) = words.last() else {
        return false;
    };
    if ABOUT.contains(&last.as_str()) {
        return false;
    }
    let has = |word: &str| words.iter().any(|other| other == word);
    ALWAYS.iter().any(|word| has(word))
        || last == "token"
        || (has("token") && matches!(last.as_str(), "value" | "header" | "id" | "string"))
        || matches!(last.as_str(), "암호" | "토큰" | "비밀키" | "인증번호")
        || words
            .windows(2)
            .any(|pair| TOGETHER.iter().any(|wanted| pair == wanted))
}

#[cfg(test)]
mod tests {
    use super::is_secret;

    #[test]
    fn secret_names_are_told_from_others() {
        for name in [
            "password",
            "db.userPassword",
            "X-Api-Key",
            "http.request.header.authorization",
            "AWS_SECRET_ACCESS_KEY",
            "refresh_token",
            "accessToken",
            "Set-Cookie",
            "client_secret",
            "session.id",
            "비밀번호",
            "사용자 암호",
        ] {
            assert!(is_secret(name), "{name}");
        }
        for name in [
            "",
            "max_tokens",
            "gen_ai.usage.input_tokens",
            "token_count",
            "token_type",
            "password_length",
            "keyboard",
            "monkey",
            "primary_key",
            "author",
            "key",
            "service.name",
            "secretary",
        ] {
            assert!(!is_secret(name), "{name}");
        }
    }
}
