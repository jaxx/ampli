//! Renders the windows with the built-in skin to PNG files for visual review.
//! Output: `target/tmp/ui-snapshots/*.png` (printed by the test).

use std::rc::Rc;
use std::time::Duration;

use ampli_core::{Location, Playlist, Track};
use ampli_skin::{Bitmap, Rect, Skin};
use ampli_ui::{
    Action, BrowserWindow, EqWindow, Key, MainWindow, Menu, MenuItem, Pane, PlaylistWindow,
    Pointer, PrefsWindow, PromptWindow, Transport, View, playlist_window,
};
use ampli_vis::{Analyzer, VisMode, VisSettings};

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
    let mut pl = Playlist::new();
    let ids: Vec<_> = (0..14)
        .map(|i| pl.push(Track::new(Location::File(format!("{i}.mp3").into()))))
        .collect();
    let mut rows = playlist_window::sample_rows(&ids);
    rows[2].title = "Ünïcödé Band – Façade (Live) [Remaster]".into();
    rows[5].duration = None;
    let mut view = View {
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
        ..Default::default()
    };
    view.eq.enabled = true;
    view.eq.preamp_db = -3.0;
    view.eq.bands_db = [6.0, 4.5, 2.0, 0.0, -2.0, -3.5, -1.0, 2.0, 4.0, 5.0];
    view.playlist.rows = Rc::from(rows);
    view.playlist.current = Some(ids[1]);
    view
}

/// Renders a pane into a canvas of its size.
fn render(pane: &dyn Pane, skin: &Skin, view: &View) -> Bitmap {
    let (w, h) = pane.size();
    let mut canvas = Bitmap::new(w, h, 0);
    pane.render(skin, view, &mut canvas);
    canvas
}

#[test]
fn render_snapshots() {
    let skin = Skin::builtin();
    let view = view();

    let mut main = MainWindow::new();
    main.equalizer_open = true;
    main.playlist_open = true;
    let mut eq = EqWindow::new();
    let mut pl = PlaylistWindow::new();
    pl.height_steps = 3;
    pl.width_steps = 1;
    pl.set_focused(true);
    // Select two rows: click, then ctrl-click.
    for (y, ctrl) in [(40, false), (62, true)] {
        let p = Pointer {
            ctrl,
            ..Pointer::at(60, y)
        };
        pl.pointer_down(p, &view);
        pl.pointer_up(p, &view);
    }

    // The three windows docked in a column, as they open by default.
    let parts = [
        render(&main, &skin, &view),
        render(&eq, &skin, &view),
        render(&pl, &skin, &view),
    ];
    let width = parts.iter().map(Bitmap::width).max().unwrap();
    let height = parts.iter().map(Bitmap::height).sum();
    let mut all = Bitmap::new(width, height, 0x202020);
    let mut y = 0;
    for part in &parts {
        all.blit(part, Rect::new(0, 0, part.width(), part.height()), 0, y);
        y += part.height();
    }
    println!("{}", save("docked", &all, 2).display());

    // Shade modes.
    main.shade = true;
    eq.shade = true;
    pl.shade = true;
    let parts = [
        render(&main, &skin, &view),
        render(&eq, &skin, &view),
        render(&pl, &skin, &view),
    ];
    let mut shades = Bitmap::new(width, 14 * 3, 0x202020);
    for (i, part) in parts.iter().enumerate() {
        shades.blit(
            part,
            Rect::new(0, 0, part.width(), part.height()),
            0,
            i as i32 * 14,
        );
    }
    println!("{}", save("shaded", &shades, 3).display());

    // An open playlist menu (press on REM and hold).
    pl.shade = false;
    let rem = Pointer::at(50, pl.height() - 25);
    pl.pointer_down(rem, &view);
    pl.pointer_move(Pointer::at(50, pl.height() - 25 - 18), &view);
    println!(
        "{}",
        save("playlist-menu", &render(&pl, &skin, &view), 3).display()
    );

    // A popup menu.
    let mut menu = Menu::new(vec![
        MenuItem::checked("Equalizer", Action::ToggleEqualizer, true),
        MenuItem::checked("Playlist editor", Action::TogglePlaylist, false),
        MenuItem::Separator,
        MenuItem::new("Load skin...", Action::LoadSkin),
        MenuItem::Disabled("Nothing here".into()),
    ]);
    menu.hover(10, 18);
    let (w, h) = menu.size();
    let mut canvas = Bitmap::new(w, h, 0);
    menu.render(&skin, &mut canvas);
    println!("{}", save("menu", &canvas, 3).display());

    // The visualizer: thick and thin analyzer bars and the oscilloscope, fed with a few tones.
    let rate = 44_100;
    let signal: Vec<f32> = (0..4096)
        .map(|i| {
            let t = i as f32 / rate as f32;
            [(80.0, 0.5), (440.0, 0.25), (2500.0, 0.12), (9000.0, 0.06)]
                .iter()
                .map(|(f, a)| a * (2.0 * std::f32::consts::PI * f * t).sin())
                .sum::<f32>()
        })
        .collect();
    let main = MainWindow::new();
    let mut strips = Vec::new();
    for (thick, mode) in [
        (true, VisMode::Spectrum),
        (false, VisMode::Spectrum),
        (true, VisMode::Oscilloscope),
    ] {
        let settings = VisSettings {
            mode,
            thick_bars: thick,
            ..VisSettings::default()
        };
        let mut analyzer = Analyzer::new(rate);
        analyzer.push(&signal);
        let mut v = view.clone();
        v.prefs.vis = settings;
        v.vis = analyzer.update(Duration::from_millis(33), &settings);
        strips.push(render(&main, &skin, &v));
    }
    // Just the display area of each, side by side.
    let mut vis = Bitmap::new(80 * 3, 20, 0x202020);
    for (i, strip) in strips.iter().enumerate() {
        vis.blit(strip, Rect::new(22, 41, 80, 20), i as i32 * 80, 0);
    }
    println!("{}", save("visualizer", &vis, 4).display());
    println!("{}", save("main-vis", &strips[0], 2).display());

    // Dialogs.
    let mut prompt = PromptWindow::new();
    prompt.open(true, "https://radio.example.com/stream/live.mp3");
    prompt.set_focused(true);
    println!(
        "{}",
        save("prompt", &render(&prompt, &skin, &view), 2).display()
    );
    let mut prefs = PrefsWindow::new();
    prefs.set_focused(true);
    prefs.pointer_move(Pointer::at(100, 18 + 13 + 5), &view);
    println!(
        "{}",
        save("preferences", &render(&prefs, &skin, &view), 2).display()
    );
}

#[test]
fn render_browser_snapshots() {
    let skin = Skin::builtin();
    let mut view = view();
    view.browser = ampli_ui::browser_window::sample_view(20);
    view.browser.can_go_back = true;
    let mut browser = BrowserWindow::new();
    browser.set_focused(true);
    browser.width_steps = 1;
    browser.height_steps = 2;
    Pane::text(&mut browser, "jazz");
    // Select three rows with the keyboard.
    browser.key(Key::Down, false, &view);
    browser.key(Key::Down, true, &view);
    browser.key(Key::Down, true, &view);
    println!(
        "{}",
        save("browser", &render(&browser, &skin, &view), 2).display()
    );
    let mut empty = view.clone();
    empty.browser = ampli_ui::browser_window::sample_view(0);
    empty.browser.busy = true;
    empty.browser.status = "Searching...".into();
    let fresh = BrowserWindow::new();
    println!(
        "{}",
        save("browser-busy", &render(&fresh, &skin, &empty), 2).display()
    );
    browser.shade = true;
    println!(
        "{}",
        save("browser-shade", &render(&browser, &skin, &view), 3).display()
    );
}

#[test]
fn render_lyrics_snapshots() {
    let skin = Skin::builtin();
    let mut view = view();
    view.lyrics = ampli_ui::lyrics_window::sample_view();
    view.position = Duration::from_secs(22);
    view.duration = Some(Duration::from_secs(40));
    let mut lyrics = ampli_ui::LyricsWindow::new();
    lyrics.set_focused(true);
    lyrics.height_steps = 1;
    println!(
        "{}",
        save("lyrics", &render(&lyrics, &skin, &view), 2).display()
    );
    let mut plain = view.clone();
    plain.lyrics.lines = plain
        .lyrics
        .lines
        .iter()
        .map(|l| ampli_core::LyricLine {
            time: None,
            text: l.text.clone(),
        })
        .collect();
    plain.lyrics.status = "Lyrics: tags".into();
    println!(
        "{}",
        save("lyrics-plain", &render(&lyrics, &skin, &plain), 2).display()
    );
    // Letters with marks (Estonian here) have their own glyphs.
    let mut estonian = plain.clone();
    estonian.lyrics.title = "ÕHTU ÄÄREL - ÖÖ ÜLE ŠOTI ŽÜRII".into();
    estonian.lyrics.lines = [
        "Õhtu õues, ööbik ütleb üht",
        "Ära jäta mind üksi siia",
        "Šokolaad ja žürii, Öö ja Ühe",
        "ÕUN ÄRA ÖÖ ÜKS ŠOKK ŽANR",
    ]
    .iter()
    .map(|t| ampli_core::LyricLine {
        time: None,
        text: (*t).into(),
    })
    .collect();
    println!(
        "{}",
        save("lyrics-estonian", &render(&lyrics, &skin, &estonian), 3).display()
    );
    let mut none = view.clone();
    none.lyrics = Default::default();
    none.lyrics.title = "Example Artist - Kitchen Song".into();
    none.lyrics.status = "No lyrics found".into();
    println!(
        "{}",
        save("lyrics-none", &render(&lyrics, &skin, &none), 2).display()
    );
    lyrics.shade = true;
    println!(
        "{}",
        save("lyrics-shade", &render(&lyrics, &skin, &view), 3).display()
    );
}
