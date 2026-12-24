use std::{env, fs, path::PathBuf};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let font = fontdue::Font::from_bytes(
        include_bytes!("NanumGothic-Regular.ttf").as_slice(),
        fontdue::FontSettings::default(),
    )?;
    let mut glyphs = vec![];
    for c in (' '..='~').chain('가'..='힣') {
        let (m, alpha) = font.rasterize(c, 11.);
        let mut cell = [0u8; 145];
        cell[0] = m.advance_width.round() as u8;
        for (i, a) in alpha.into_iter().enumerate() {
            let x = m.xmin + (i % m.width) as i32;
            let y = 10 - m.ymin - m.height as i32 + (i / m.width) as i32;
            if (0..12).contains(&x) && (0..12).contains(&y) {
                cell[1 + (y * 12 + x) as usize] = a
            }
        }
        glyphs.extend(cell)
    }
    fs::write(PathBuf::from(env::var("OUT_DIR")?).join("glyphs"), glyphs)?;
    Ok(())
}
