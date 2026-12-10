//! Renders the README screenshot, `docs/screenshot.png`: the three windows docked, with the
//! built-in skin, made-up tracks and the analyzer running.
//!
//! Run: `cargo run -p ampli-ui --example readme_screenshot`

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use ampli_core::{Location, Playlist, Track};
use ampli_skin::{Bitmap, Rect, Skin};
use ampli_ui::{EqWindow, MainWindow, Pane, PlaylistWindow, Transport, View, playlist_window};
use ampli_vis::{Analyzer, VisSettings};

/// Invented artists and titles.
const TRACKS: [(&str, u64); 9] = [
    ("Harbor Lights - Low Tide Radio", 214),
    ("Velvet Static - Neon Afternoon", 247),
    ("The Paper Moons - Polaroid Summer", 198),
    ("Kestrel & Finch - Glasshouse", 263),
    ("Midnight Ferry - Northbound", 231),
    ("Orla Quinn - Small Hours", 189),
    ("Copperline - Signal Fire", 305),
    ("Saltwater Choir - Lanterns", 222),
    ("Echo Valley - Slow Satellite", 276),
];

fn view() -> View {
    let mut playlist = Playlist::new();
    let ids: Vec<_> = TRACKS
        .iter()
        .enumerate()
        .map(|(i, _)| playlist.push(Track::new(Location::File(format!("{i}.flac").into()))))
        .collect();
    let mut rows = playlist_window::sample_rows(&ids);
    for (row, (title, secs)) in rows.iter_mut().zip(TRACKS) {
        row.title = title.into();
        row.duration = Some(Duration::from_secs(secs));
    }

    let mut view = View {
        transport: Transport::Playing,
        position: Duration::from_secs(97),
        duration: Some(Duration::from_secs(TRACKS[1].1)),
        title: format!("2. {} (4:07)", TRACKS[1].0),
        kbps: Some(912),
        khz: Some(44),
        channels: Some(2),
        volume: 0.75,
        ..Default::default()
    };
    view.eq.enabled = true;
    view.eq.bands_db = [4.0, 3.0, 1.5, 0.0, -1.0, -1.0, 0.5, 2.0, 3.0, 3.5];
    view.playlist.rows = Rc::from(rows);
    view.playlist.current = Some(ids[1]);

    // Tones spread across the spectrum, quieter towards the highs like most music, so the
    // analyzer shows a plausible shape.
    let rate = 44_100;
    let tones: Vec<(f32, f32)> = (0..40)
        .map(|k| {
            let freq = 50.0 * 1.17_f32.powi(k);
            let wobble = 0.6 + 0.4 * ((k as f32) * 1.7).sin().abs();
            (freq, 0.5 / (1.0 + k as f32 * 0.25) * wobble)
        })
        .collect();
    let signal: Vec<f32> = (0..4096)
        .map(|i| {
            let t = i as f32 / rate as f32;
            tones
                .iter()
                .map(|(f, a)| a * (2.0 * std::f32::consts::PI * f * t).sin())
                .sum::<f32>()
                * 0.3
        })
        .collect();
    let settings = VisSettings::default();
    let mut analyzer = Analyzer::new(rate);
    analyzer.push(&signal);
    view.prefs.vis = settings;
    view.vis = analyzer.update(Duration::from_millis(33), &settings);
    view
}

fn render(pane: &dyn Pane, skin: &Skin, view: &View) -> Bitmap {
    let (w, h) = pane.size();
    let mut canvas = Bitmap::new(w, h, 0);
    pane.render(skin, view, &mut canvas);
    canvas
}

fn main() {
    let skin = Skin::builtin();
    let view = view();
    let mut main = MainWindow::new();
    main.equalizer_open = true;
    main.playlist_open = true;
    let eq = EqWindow::new();
    let mut pl = PlaylistWindow::new();
    pl.height_steps = 2;

    let parts = [
        render(&main, &skin, &view),
        render(&eq, &skin, &view),
        render(&pl, &skin, &view),
    ];
    let width = parts.iter().map(Bitmap::width).max().unwrap();
    let height = parts.iter().map(Bitmap::height).sum();
    let mut all = Bitmap::new(width, height, 0);
    let mut y = 0;
    for part in &parts {
        all.blit(part, Rect::new(0, 0, part.width(), part.height()), 0, y);
        y += part.height();
    }

    let scale = 2;
    let (w, h) = (all.width() * scale, all.height() * scale);
    let mut scaled = vec![0u32; (w * h) as usize];
    all.scale_into(scale, &mut scaled);
    let rgb: Vec<u8> = scaled
        .iter()
        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
        .collect();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/screenshot.png");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::RgbImage::from_raw(w as u32, h as u32, rgb)
        .unwrap()
        .save(&path)
        .unwrap();
    println!("wrote {}", path.display());
}
