use std::{env, fs, path::PathBuf};
#[path = "src/branding.rs"]
mod branding;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/branding.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let sizes = [16u32, 24, 32, 48, 64, 128, 256];
    let images: Vec<_> = sizes
        .iter()
        .map(|&size| {
            let rgba = branding::rgba(size);
            let mut dib = Vec::new();
            for value in [
                40u32,
                size,
                size * 2,
                0x0020_0001,
                0,
                size * size * 4,
                0,
                0,
                0,
                0,
            ] {
                dib.extend(value.to_le_bytes());
            }
            for y in (0..size as usize).rev() {
                for x in 0..size as usize {
                    let at = (y * size as usize + x) * 4;
                    dib.extend([rgba[at + 2], rgba[at + 1], rgba[at], rgba[at + 3]]);
                }
            }
            let stride = size.div_ceil(32) as usize * 4;
            for y in (0..size as usize).rev() {
                let mut mask = vec![0u8; stride];
                for x in 0..size as usize {
                    if rgba[(y * size as usize + x) * 4 + 3] == 0 {
                        mask[x / 8] |= 0x80 >> (x % 8);
                    }
                }
                dib.extend(mask);
            }
            dib
        })
        .collect();
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&size, dib) in sizes.iter().zip(&images) {
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((dib.len() as u32).to_le_bytes());
        ico.extend(offset.to_le_bytes());
        offset += dib.len() as u32;
    }
    for dib in images {
        ico.extend(dib);
    }
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("rgmail.ico");
    fs::write(&path, ico).expect("write icon");
    winresource::WindowsResource::new()
        .set_icon_with_id(path.to_str().unwrap(), "101")
        .set("ProductName", "RgMail")
        .set("FileDescription", "RgMail IMAP client")
        .append_rc_content("STRINGTABLE\nBEGIN\n100 \"RgMail\"\nEND\n")
        .compile()
        .expect("compile Windows resources");
}
