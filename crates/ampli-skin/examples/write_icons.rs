//! Writes ampli's icon files for packaging into `assets/icons/`:
//! PNGs at several sizes, a Windows `.ico` and a macOS `.icns`.
//!
//! Run after changing the icon drawing: `cargo run -p ampli-skin --example write_icons`.
//! A test in `ampli-skin` checks that the committed `icon.png` still matches the drawing.

use std::io::Cursor;
use std::path::Path;

use ampli_skin::app_icon;
use image::{ImageFormat, RgbaImage};

fn png(size: u32) -> Vec<u8> {
    let image = RgbaImage::from_raw(size, size, app_icon(size)).expect("icon buffer size");
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("PNG encoding");
    bytes
}

/// A Windows icon with PNG-compressed images (supported since Windows Vista).
fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| png(s)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]); // reserved, type 1 = icon
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&size, data) in sizes.iter().zip(&images) {
        // Width and height are stored in a byte; 0 means 256.
        let dim = if size >= 256 { 0 } else { size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]); // no palette, reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // color planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for data in &images {
        out.extend_from_slice(data);
    }
    out
}

/// A macOS icon: each entry is a PNG under a type code that implies its pixel size.
fn icns() -> Vec<u8> {
    let entries = [
        (b"icp4", 16),
        (b"icp5", 32),
        (b"ic11", 32), // 16@2x
        (b"ic12", 64), // 32@2x
        (b"ic07", 128),
        (b"ic13", 256), // 128@2x
        (b"ic08", 256),
        (b"ic14", 512), // 256@2x
        (b"ic09", 512),
        (b"ic10", 1024), // 512@2x
    ];
    let mut body = Vec::new();
    for (code, size) in entries {
        let data = png(size);
        body.extend_from_slice(code);
        body.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
        body.extend_from_slice(&data);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn main() -> std::io::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons");
    std::fs::create_dir_all(&dir)?;
    let files: [(&str, Vec<u8>); 6] = [
        ("32x32.png", png(32)),
        ("128x128.png", png(128)),
        ("128x128@2x.png", png(256)),
        ("icon.png", png(512)),
        ("icon.ico", ico(&[16, 20, 24, 32, 40, 48, 64, 256])),
        ("icon.icns", icns()),
    ];
    for (name, data) in files {
        let path = dir.join(name);
        std::fs::write(&path, data)?;
        println!("wrote {}", path.display());
    }
    Ok(())
}
