//! Draws every layout in every overlay state into PNG files.
//!
//! Usage: now-playing-preview <out-dir>

use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use image::RgbaImage;
use now_playing_card::Artwork;
use now_playing_card::Fonts;
use now_playing_card::Layout;
use now_playing_card::Overlay;
use now_playing_card::Playback;
use now_playing_card::SampleArt;
use now_playing_card::Style;
use now_playing_card::Track;
use now_playing_card::TrackId;

/// Scene color behind the overlays on the contact sheet.
const SCENE: [u8; 3] = [52, 55, 62];

#[derive(Debug, thiserror::Error)]
enum PreviewError {
    #[error("creating {}: {source}", .path.display())]
    CreateDirectory { path: PathBuf, source: std::io::Error },

    #[error("writing {}: {source}", .path.display())]
    Write { path: PathBuf, source: image::ImageError },

    #[error("building synthetic artwork: {source}")]
    Artwork { source: now_playing_card::ArtworkError },

    #[error("{state} for {layout} drew no frame")]
    NoFrame { layout: &'static str, state: &'static str },
}

struct Arts {
    warm: Arc<Artwork>,
    cool: Arc<Artwork>,
    gray: Arc<Artwork>,
}

/// One preview image: how to drive the overlay and when to draw.
struct Scenario {
    name: &'static str,
    hide_when_paused: bool,

    /// Playback updates as (offset from start, playback).
    updates: Vec<(Duration, Playback)>,
    draw_at: Duration,
}

struct Rendered {
    file_name: String,
    width: u32,
    height: u32,

    /// Premultiplied RGBA, for compositing.
    pixels: Vec<u8>,

    /// Straight-alpha RGBA, for the PNG file.
    straight: Vec<u8>,
}

fn track(
    id: &str,
    title: &str,
    artists: &[&str],
    album: &str,
    duration: Duration,
    art: Option<&Arc<Artwork>>,
) -> Arc<Track> {
    Arc::new(Track {
        id: TrackId(id.to_owned()),
        title: title.to_owned(),
        artists: artists.iter().map(|artist| (*artist).to_owned()).collect(),
        album: Some(album.to_owned()),
        release_year: Some(2024),
        duration,
        artwork: art.map(Arc::clone),
    })
}

fn scenarios(arts: &Arts, start: Instant) -> Vec<Scenario> {
    let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
    let polar = |art: &Arc<Artwork>| {
        track("polar", "Polar Drift", &["Kaito Mirai"], "Low Orbit", Duration::from_secs(231), Some(art))
    };
    let playing = |track: Arc<Track>, progress: u64, observed: f32| Playback {
        track,
        playing: true,
        progress: Some(Duration::from_secs(progress)),
        observed_at: at(observed),
    };
    let steady = |name: &'static str, track: Arc<Track>| Scenario {
        name,
        hide_when_paused: true,
        updates: vec![(Duration::ZERO, playing(track, 102, 0.0))],
        draw_at: Duration::from_secs(1),
    };

    let long_title = track(
        "long",
        "A Very Long Song Title That Will Not Fit (Extended Mix)",
        &["Kaito Mirai", "Hollow Coast"],
        "Low Orbit (Deluxe)",
        Duration::from_secs(424),
        Some(&arts.warm),
    );
    // "Yoru ni Kakeru" in kanji and hiragana.
    let cjk_title = track(
        "cjk",
        "\u{591c}\u{306b}\u{99c6}\u{3051}\u{308b}",
        &["YOASOBI"],
        "THE BOOK",
        Duration::from_secs(261),
        Some(&arts.cool),
    );
    let no_art = track("bare", "Polar Drift", &["Kaito Mirai"], "Low Orbit", Duration::from_secs(231), None);

    vec![
        steady("playing-warm", polar(&arts.warm)),
        Scenario {
            name: "unknown-progress",
            hide_when_paused: true,
            updates: vec![(Duration::ZERO, Playback { progress: None, ..playing(polar(&arts.warm), 0, 0.0) })],
            draw_at: Duration::from_secs(1),
        },
        steady(
            "playing-cool",
            track("cool", "Glass Harbor", &["Nell Arden"], "Tidewater", Duration::from_secs(198), Some(&arts.cool)),
        ),
        steady(
            "playing-gray",
            track("gray", "Static Season", &["The Lanterns"], "Monochrome", Duration::from_secs(305), Some(&arts.gray)),
        ),
        Scenario {
            name: "paused",
            hide_when_paused: false,
            updates: vec![
                (Duration::ZERO, playing(polar(&arts.warm), 102, 0.0)),
                (Duration::from_millis(500), Playback { playing: false, ..playing(polar(&arts.warm), 102, 0.5) }),
            ],
            draw_at: Duration::from_secs(2),
        },
        Scenario {
            name: "marquee",
            hide_when_paused: true,
            updates: vec![(Duration::ZERO, playing(long_title, 12, 0.0))],
            draw_at: Duration::from_secs(6),
        },
        steady("cjk", cjk_title),
        steady("no-artwork", no_art),
        Scenario {
            name: "track-change",
            hide_when_paused: true,
            updates: vec![
                (Duration::ZERO, playing(polar(&arts.warm), 102, 0.0)),
                (
                    Duration::from_secs(1),
                    playing(
                        track(
                            "cool",
                            "Glass Harbor",
                            &["Nell Arden"],
                            "Tidewater",
                            Duration::from_secs(198),
                            Some(&arts.cool),
                        ),
                        0,
                        1.0,
                    ),
                ),
            ],
            draw_at: Duration::from_millis(1250),
        },
        Scenario {
            name: "half-faded",
            hide_when_paused: true,
            updates: vec![(Duration::ZERO, playing(polar(&arts.warm), 102, 0.0))],
            draw_at: Duration::from_millis(200),
        },
    ]
}

fn render(fonts: &Fonts, layout: Layout, scenario: &Scenario, start: Instant) -> Result<Rendered, PreviewError> {
    let style = Style { layout, hide_when_paused: scenario.hide_when_paused, ..Style::default() };
    let mut overlay = Overlay::new(fonts.clone(), style);
    for (offset, playback) in &scenario.updates {
        // New content is prepared over a few updates; finish it at this time.
        overlay.update(start + *offset, Some(playback));
        while overlay.is_preparing() {
            overlay.update(start + *offset, Some(playback));
        }
    }

    let now = start + scenario.draw_at;
    overlay.update(now, scenario.updates.last().map(|(_, playback)| playback));
    let frame = overlay.render(now).ok_or(PreviewError::NoFrame { layout: layout.id(), state: scenario.name })?;

    Ok(Rendered {
        file_name: format!("{}-{}.png", layout.id(), scenario.name),
        width: frame.size.width,
        height: frame.size.height,
        pixels: frame.pixels.to_vec(),
        straight: frame.to_straight_rgba(),
    })
}

fn write_png(path: &Path, width: u32, height: u32, rgba: Vec<u8>) -> Result<(), PreviewError> {
    let image = RgbaImage::from_raw(width, height, rgba).expect("buffer matches the frame size");

    image.save(path).map_err(|source| PreviewError::Write { path: path.to_owned(), source })
}

/// Places every image over the scene color, one layout per group of rows.
fn contact_sheet(images: &[Rendered]) -> RgbaImage {
    const MAX_WIDTH: u32 = 3200;
    const PADDING: u32 = 32;

    let mut placements = Vec::with_capacity(images.len());
    let mut x = PADDING;
    let mut y = PADDING;
    let mut row_height = 0;
    let mut previous_layout = None;
    for image in images {
        let layout = image.file_name.split('-').next();
        let new_group = previous_layout.is_some() && previous_layout != layout;
        if new_group || x + image.width + PADDING > MAX_WIDTH {
            x = PADDING;
            y += row_height + PADDING;
            row_height = 0;
        }

        placements.push((x, y));
        x += image.width + PADDING;
        row_height = row_height.max(image.height);
        previous_layout = layout;
    }

    let width = MAX_WIDTH;
    let height = y + row_height + PADDING;
    let mut sheet = RgbaImage::from_pixel(width, height, image::Rgba([SCENE[0], SCENE[1], SCENE[2], 255]));

    for (image, (left, top)) in images.iter().zip(placements) {
        for row in 0..image.height {
            for column in 0..image.width {
                let offset = ((row * image.width + column) * 4) as usize;
                let source = &image.pixels[offset..offset + 4];
                let inverse = 255 - u32::from(source[3]);
                let target = sheet.get_pixel_mut(left + column, top + row);
                for channel in 0..3 {
                    let blended = u32::from(source[channel]) + (u32::from(target[channel]) * inverse + 127) / 255;
                    target[channel] = blended.min(255) as u8;
                }
            }
        }
    }

    sheet
}

fn sample(art: SampleArt) -> Result<Artwork, PreviewError> {
    art.draw(640).map_err(|source| PreviewError::Artwork { source })
}

fn run(out_dir: &Path) -> Result<(), PreviewError> {
    std::fs::create_dir_all(out_dir)
        .map_err(|source| PreviewError::CreateDirectory { path: out_dir.to_owned(), source })?;

    let arts = Arts {
        warm: Arc::new(sample(SampleArt::Warm)?),
        cool: Arc::new(sample(SampleArt::Cool)?),
        gray: Arc::new(sample(SampleArt::Gray)?),
    };
    for (name, art) in [("warm", &arts.warm), ("cool", &arts.cool), ("gray", &arts.gray)] {
        println!("{name} palette: {:?}", art.palette());
    }

    let fonts = Fonts::shared();
    let start = Instant::now();
    let scenarios = scenarios(&arts, start);

    let mut images = Vec::new();
    for layout in Layout::ALL {
        for scenario in &scenarios {
            let image = render(&fonts, layout, scenario, start)?;
            write_png(&out_dir.join(&image.file_name), image.width, image.height, image.straight.clone())?;
            println!("{}", image.file_name);
            images.push(image);
        }
    }

    let sheet = contact_sheet(&images);
    let path = out_dir.join("contact-sheet.png");
    sheet.save(&path).map_err(|source| PreviewError::Write { path: path.clone(), source })?;
    println!("contact-sheet.png");

    Ok(())
}

fn main() -> ExitCode {
    let Some(out_dir) = std::env::args_os().nth(1) else {
        eprintln!("usage: now-playing-preview <out-dir>");
        return ExitCode::FAILURE;
    };

    match run(Path::new(&out_dir)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("now-playing-preview: {error}");
            ExitCode::FAILURE
        }
    }
}
