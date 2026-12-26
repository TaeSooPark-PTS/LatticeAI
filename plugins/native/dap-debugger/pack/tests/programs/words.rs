struct Config {
    title: String,
    password: String,
    limits: Vec<u32>,
}

fn count(text: &str, config: &Config) -> usize {
    let copy = config.password.clone();
    let words = text.split(' ').count();
    println!("{words} {}", copy.len());
    words + config.limits.len()
}

fn main() {
    let config = Config {
        title: "주간 보고".to_string(),
        password: "tr0ub4dor-and-three".to_string(),
        limits: vec![1, 2, 3],
    };
    let found = count("하나 둘 셋", &config);
    let missing: Option<usize> = (found > 100).then_some(1);
    println!("{}", config.title);
    println!("{}", missing.expect("값이 없습니다"));
}
