use std::io::Read;

fn price(field: &str) -> u32 {
    field.trim_end_matches('원').replace(',', "").parse().unwrap()
}

fn main() {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).unwrap();
    let total: u32 = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(_, field)| price(field))
        .sum();
    println!("{total}");
}
