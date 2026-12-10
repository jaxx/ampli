//! Loading skins from `.wsz`/`.zip` archives or folders.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;

use thiserror::Error;

use crate::bitmap::Bitmap;
use crate::config::{self, PlaylistStyle, Regions, VisColors};
use crate::default_skin;
use crate::sprites::Sheet;

/// Largest file read from a skin. Real skin files are a few KB; this guards against zip bombs.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

const TEXT_FILES: [&str; 3] = ["viscolor.txt", "pledit.txt", "region.txt"];

#[derive(Debug, Error)]
pub enum SkinError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a valid skin archive: {0}")]
    Archive(String),
    #[error("no skin files found (expected main.bmp and friends)")]
    NotASkin,
}

/// A complete skin. Every sheet is present: missing or broken ones come from the built-in skin.
#[derive(Debug, Clone)]
pub struct Skin {
    name: String,
    sheets: Vec<Bitmap>,
    has_nums_ex: bool,
    pub vis_colors: VisColors,
    pub playlist_style: PlaylistStyle,
    pub regions: Regions,
    warnings: Vec<String>,
}

impl Skin {
    /// ampli's own skin.
    pub fn builtin() -> Self {
        Skin {
            name: "ampli".into(),
            sheets: Sheet::ALL.iter().map(|&s| default_skin::sheet(s)).collect(),
            has_nums_ex: false,
            vis_colors: default_skin::vis_colors(),
            playlist_style: PlaylistStyle::default(),
            regions: Regions::default(),
            warnings: Vec::new(),
        }
    }

    /// Loads a `.wsz`/`.zip` archive or a folder of skin files.
    pub fn load(path: &Path) -> Result<Self, SkinError> {
        let name = path
            .file_stem()
            .map_or_else(|| "skin".into(), |s| s.to_string_lossy().into_owned());
        let files = if path.is_dir() {
            read_dir_files(path)?
        } else {
            read_archive_files(std::fs::File::open(path)?)?
        };
        Self::from_files(name, files)
    }

    /// Loads a skin archive from memory.
    pub fn from_archive_bytes(name: &str, bytes: &[u8]) -> Result<Self, SkinError> {
        Self::from_files(
            name.into(),
            read_archive_files(std::io::Cursor::new(bytes))?,
        )
    }

    /// Builds a skin from lowercase file names and contents.
    fn from_files(name: String, files: HashMap<String, Vec<u8>>) -> Result<Self, SkinError> {
        if !Sheet::ALL.iter().any(|s| files.contains_key(s.file_name())) {
            return Err(SkinError::NotASkin);
        }
        let mut skin = Skin::builtin();
        skin.name = name;
        for sheet in Sheet::ALL {
            let Some(bytes) = files.get(sheet.file_name()) else {
                continue;
            };
            match decode_bmp(bytes) {
                Ok(bitmap) => {
                    skin.sheets[sheet.index()] = bitmap;
                    if sheet == Sheet::NumsEx {
                        skin.has_nums_ex = true;
                    }
                }
                Err(e) => skin.warnings.push(format!("{}: {e}", sheet.file_name())),
            }
        }
        // Skins without BALANCE.BMP use their volume bitmap for the balance slider.
        if !files.contains_key(Sheet::Balance.file_name())
            && files.contains_key(Sheet::Volume.file_name())
        {
            skin.sheets[Sheet::Balance.index()] = skin.sheets[Sheet::Volume.index()].clone();
        }
        let text = |file: &str| {
            files
                .get(file)
                .map(|b| String::from_utf8_lossy(b).into_owned())
        };
        if let Some(t) = text("viscolor.txt") {
            skin.vis_colors = config::parse_viscolor(&t, &skin.vis_colors);
        }
        if let Some(t) = text("pledit.txt") {
            skin.playlist_style = config::parse_pledit(&t);
        }
        if let Some(t) = text("region.txt") {
            skin.regions = config::parse_region(&t);
        }
        Ok(skin)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn sheet(&self, sheet: Sheet) -> &Bitmap {
        &self.sheets[sheet.index()]
    }

    /// Whether time digits come from NUMS_EX.BMP (which has a real minus sign).
    pub fn has_nums_ex(&self) -> bool {
        self.has_nums_ex
    }

    /// Problems found while loading (e.g. undecodable bitmaps that were replaced).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

fn is_wanted(name: &str) -> bool {
    Sheet::ALL.iter().any(|s| s.file_name() == name) || TEXT_FILES.contains(&name)
}

/// The lowercase file name without folders: skins often nest files in a subfolder.
fn base_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

fn read_archive_files<R: Read + Seek>(reader: R) -> Result<HashMap<String, Vec<u8>>, SkinError> {
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|e| SkinError::Archive(e.to_string()))?;
    let mut files = HashMap::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| SkinError::Archive(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let name = base_name(entry.name());
        if !is_wanted(&name) || files.contains_key(&name) {
            continue;
        }
        let mut bytes = Vec::new();
        (&mut entry).take(MAX_FILE_BYTES).read_to_end(&mut bytes)?;
        files.insert(name, bytes);
    }
    Ok(files)
}

fn read_dir_files(dir: &Path) -> Result<HashMap<String, Vec<u8>>, SkinError> {
    let mut files = HashMap::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let name = base_name(&entry.file_name().to_string_lossy());
        if is_wanted(&name)
            && entry
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= MAX_FILE_BYTES)
        {
            files.insert(name, std::fs::read(entry.path())?);
        }
    }
    Ok(files)
}

fn decode_bmp(bytes: &[u8]) -> Result<Bitmap, image::ImageError> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Bmp)?.to_rgb8();
    let (w, h) = image.dimensions();
    let pixels = image
        .pixels()
        .map(|p| (u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2]))
        .collect();
    Ok(Bitmap::from_pixels(w as i32, h as i32, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap::rgb;
    use std::io::Write;

    /// Encodes a solid-color 24-bit BMP.
    fn bmp(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let img = image::RgbImage::from_pixel(w, h, image::Rgb(color));
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Bmp)
            .unwrap();
        out
    }

    fn zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(&mut buf);
        for (name, bytes) in files {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
        buf.into_inner()
    }

    #[test]
    fn builtin_skin_has_every_sheet_at_classic_sizes() {
        let skin = Skin::builtin();
        assert_eq!(skin.sheet(Sheet::Main).width(), 275);
        assert_eq!(skin.sheet(Sheet::Main).height(), 116);
        assert_eq!(skin.sheet(Sheet::Text).width(), 155);
        assert_eq!(skin.sheet(Sheet::Volume).height(), 433);
        for (sheet, size) in [
            (Sheet::EqMain, (275, 315)),
            (Sheet::EqEx, (275, 56)),
            (Sheet::PlEdit, (280, 186)),
        ] {
            let bmp = skin.sheet(sheet);
            assert_eq!((bmp.width(), bmp.height()), size, "{sheet:?}");
        }
    }

    #[test]
    fn archive_with_nested_mixed_case_names_loads_and_falls_back() {
        let data = zip(&[
            ("MySkin/Main.BMP", bmp(275, 116, [10, 20, 30])),
            ("MySkin/VOLUME.bmp", bmp(68, 420, [1, 2, 3])),
            ("MySkin/viscolor.txt", b"9,8,7,\n".to_vec()),
            ("MySkin/readme.txt", b"ignored".to_vec()),
        ]);
        let skin = Skin::from_archive_bytes("test", &data).unwrap();
        assert_eq!(skin.sheet(Sheet::Main).get(5, 5), Some(rgb(10, 20, 30)));
        assert_eq!(skin.vis_colors[0], rgb(9, 8, 7));
        // No BALANCE.BMP: balance uses the skin's volume bitmap.
        assert_eq!(skin.sheet(Sheet::Balance).get(0, 0), Some(rgb(1, 2, 3)));
        // No CBUTTONS.BMP: built-in buttons.
        assert_eq!(
            skin.sheet(Sheet::CButtons),
            Skin::builtin().sheet(Sheet::CButtons)
        );
        assert!(!skin.has_nums_ex());
        assert!(skin.warnings().is_empty());
    }

    #[test]
    fn broken_bitmap_is_replaced_and_reported() {
        let data = zip(&[
            ("main.bmp", b"BMnot really".to_vec()),
            ("nums_ex.bmp", bmp(108, 13, [0, 0, 0])),
        ]);
        let skin = Skin::from_archive_bytes("test", &data).unwrap();
        assert_eq!(skin.sheet(Sheet::Main), Skin::builtin().sheet(Sheet::Main));
        assert_eq!(skin.warnings().len(), 1);
        assert!(skin.has_nums_ex());
    }

    #[test]
    fn non_skin_archives_are_rejected() {
        let data = zip(&[("hello.txt", b"hi".to_vec())]);
        assert!(matches!(
            Skin::from_archive_bytes("x", &data),
            Err(SkinError::NotASkin)
        ));
        assert!(matches!(
            Skin::from_archive_bytes("x", b"not a zip"),
            Err(SkinError::Archive(_))
        ));
    }
}
