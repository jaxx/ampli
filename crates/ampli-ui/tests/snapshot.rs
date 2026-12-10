//! Renders the main window with the built-in skin to PNG files for visual review.
//! Output: `target/tmp/ui-snapshots/*.png` (printed by the test).

use std::time::Duration;

use ampli_skin::{Bitmap, Skin};
use ampli_ui::{MainWindow, Transport, View};

fn save(name: &str, bmp: &Bitmap, scale: i32) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-snapshots");
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = (bmp.width() * scale, bmp.height() * scale);
    let mut scaled = vec![0u32; (w * h) as usize];
    bmp.scale_into(scale, &mut scaled);
    let rgb: Vec<u8> = scaled
        .iter()
        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
        .collect();
    let path = dir.join(format!("{name}.png"));
    image::RgbImage::from_raw(w as u32, h as u32, rgb)
        .unwrap()
        .save(&path)
        .unwrap();
    path
}

fn view() -> View {
    View {
        transport: Transport::Playing,
        position: Duration::from_secs(83),
        duration: Some(Duration::from_secs(225)),
        title: "1. Test Artist - A Fairly Long Track Title (3:45)".into(),
        kbps: Some(256),
        khz: Some(44),
        channels: Some(2),
        volume: 0.7,
        balance: -0.3,
        shuffle: true,
        playlist_open: true,
        ..Default::default()
    }
}

#[test]
fn render_snapshots() {
    let skin = Skin::builtin();
    let mut window = MainWindow::new();
    let mut canvas = Bitmap::new(275, 116, 0);

    window.render(&skin, &view(), &mut canvas);
    println!("{}", save("main-playing", &canvas, 3).display());

    window.render(
        &skin,
        &View {
            transport: Transport::Stopped,
            ..view()
        },
        &mut canvas,
    );
    println!("{}", save("main-stopped", &canvas, 3).display());

    window.shade = true;
    let mut shade = Bitmap::new(275, 14, 0);
    window.render(&skin, &view(), &mut shade);
    println!("{}", save("main-shade", &shade, 3).display());
}
