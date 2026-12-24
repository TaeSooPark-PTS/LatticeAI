struct Parser<'a>(&'a str);
impl Parser<'_> {
    fn take(&mut self, prefix: &str) -> bool {
        if let Some(rest) = self.0.trim_start().strip_prefix(prefix) {
            self.0 = rest;
            true
        } else {
            false
        }
    }
    fn word(&mut self) -> String {
        self.0 = self.0.trim_start();
        let n = self.0.bytes().take_while(u8::is_ascii_alphabetic).count();
        let name = self.0[..n].to_ascii_uppercase();
        self.0 = &self.0[n..];
        name
    }
    fn digits(&mut self) -> &str {
        let n = self.0.bytes().take_while(u8::is_ascii_digit).count();
        let result = &self.0[..n];
        self.0 = &self.0[n..];
        result
    }
    fn cell(&mut self, name: &str) -> bool {
        if name.is_empty() || name.len() > 3 {
            return false;
        }
        let col = name
            .bytes()
            .fold(0u32, |n, c| n * 26 + u32::from(c - b'A' + 1));
        self.take("$");
        col <= 16384
            && self
                .digits()
                .parse::<u32>()
                .is_ok_and(|n| (1..=1048576).contains(&n))
    }
    fn atom(&mut self, depth: usize) -> bool {
        if depth > 32 {
            return false;
        }
        if self.take("+") || self.take("-") {
            return self.atom(depth + 1);
        }
        if self.take("(") {
            return self.expression(depth + 1) && self.take(")");
        }
        let absolute = self.take("$");
        let name = self.word();
        if name.is_empty() {
            if absolute || self.digits().is_empty() {
                return false;
            }
            return !self.take(".") || !self.digits().is_empty();
        }
        if !absolute && self.take("(") {
            if !matches!(
                name.as_str(),
                "SUM" | "MIN" | "MAX" | "AVERAGE" | "IF" | "COUNT" | "AND" | "OR"
            ) {
                return false;
            }
            let mut count = 1;
            if !self.expression(depth + 1) {
                return false;
            }
            while self.take(",") {
                if !self.expression(depth + 1) {
                    return false;
                }
                count += 1
            }
            return self.take(")") && (name != "IF" || (2..=3).contains(&count));
        }
        if !absolute && matches!(name.as_str(), "TRUE" | "FALSE") {
            return true;
        }
        if !self.cell(&name) {
            return false;
        }
        if self.take(":") {
            self.take("$");
            let end = self.word();
            return self.cell(&end);
        }
        true
    }
    fn expression(&mut self, depth: usize) -> bool {
        if !self.atom(depth) {
            return false;
        }
        while ["<>", "<=", ">=", "=", "<", ">", "+", "-", "*", "/"]
            .iter()
            .any(|op| self.take(op))
        {
            if !self.atom(depth) {
                return false;
            }
        }
        true
    }
}
pub fn audit(s: &str) -> bool {
    if s.len() > 2048 || !s.is_ascii() {
        return false;
    }
    let mut parser = Parser(s.strip_prefix('=').unwrap_or(s));
    parser.expression(0) && parser.0.trim().is_empty()
}
#[test]
fn grammar() {
    for x in ["=SUM(B1:B3)", "=IF($A$1>0,AVERAGE(B1:B2),0)", "=C3<=12000"] {
        assert!(audit(x))
    }
    for x in [
        "=1+",
        "=SUM()",
        "=NOW()",
        "=WEBSERVICE(1)",
        "=A0",
        "=XFE1",
        "=A1:B",
        "=SUM(,)",
    ] {
        assert!(!audit(x))
    }
}
