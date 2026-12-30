//! The desktop's wallpaper, for a look at it through the window. GNOME doesn't
//! blur what is behind a window, so Aurora blurs the picture itself.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use image::{DynamicImage, RgbaImage};

/// Enough for a picture that is blurred.
const SIDE: u32 = 512;
const MAX_SOURCE_SIDE: u32 = 16_384;

/// The wallpaper, small. Takes a while; not for the window's thread.
pub(super) fn load() -> Option<RgbaImage> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok()?;
    if !desktop.split(':').any(|name| name == "GNOME") {
        return None;
    }
    let is_dark = setting("org.gnome.desktop.interface", "color-scheme")? == "prefer-dark";
    let key = if is_dark {
        "picture-uri-dark"
    } else {
        "picture-uri"
    };
    let url = url::Url::parse(&setting("org.gnome.desktop.background", key)?).ok()?;
    let file = url.to_file_path().ok()?;
    let picture = decode(&file).or_else(|| preview(&file))?;
    Some(picture.thumbnail(SIDE, SIDE).into_rgba8())
}

fn setting(schema: &str, key: &str) -> Option<String> {
    let output = Command::new("gsettings")
        .args(["get", schema, key])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let value = String::from_utf8(output.stdout).ok()?;
    Some(value.trim().trim_matches('\'').to_string())
}

fn decode(file: &Path) -> Option<DynamicImage> {
    let mut reader = image::ImageReader::open(file)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    reader.limits(limits);
    reader.decode().ok()
}

/// Has GNOME make a small PNG of a picture in a format that only it knows,
/// such as AVIF.
fn preview(file: &Path) -> Option<DynamicImage> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    let png = dir.join(format!("aurora-wallpaper-{}.png", std::process::id()));
    let status = Command::new("gdk-pixbuf-thumbnailer")
        .args(["-s", &SIDE.to_string()])
        .args([file, &png])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let picture = status.ok().filter(|status| status.success());
    let picture = picture.and_then(|_| decode(&png));
    let _ = std::fs::remove_file(&png);
    picture
}
