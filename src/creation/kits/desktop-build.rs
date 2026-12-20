use std::{fs, path::Path};

fn main() {
    fs::create_dir_all("icons").unwrap();
    if !Path::new("icons/icon.png").exists() {
        let mut rgba = vec![];
        for y in 0..32 {
            for x in 0..32 {
                let lit = (8..24).contains(&x) && (8..24).contains(&y);
                rgba.extend(if lit { [122, 215, 172, 255] } else { [18, 33, 43, 255] });
            }
        }
        let mut png = png::Encoder::new(fs::File::create("icons/icon.png").unwrap(), 32, 32);
        png.set_color(png::ColorType::Rgba);
        png.write_header().unwrap().write_image_data(&rgba).unwrap();
    }
    if !Path::new("icons/icon.ico").exists() {
        let png = fs::read("icons/icon.png").unwrap();
        let mut ico = vec![0, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0];
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(22u32.to_le_bytes());
        ico.extend(png);
        fs::write("icons/icon.ico", ico).unwrap();
    }
    tauri_build::build()
}
