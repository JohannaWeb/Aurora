//! What shines through the glass that the browser's interface is made of: the
//! wallpaper where the window is, blurred and pink.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use image::{RgbaImage, imageops};
use vello::Scene;
use vello::kurbo::{Affine, Rect, Shape};
use vello::peniko::{Blob, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality};

const PINK: [f32; 3] = [226.0, 96.0, 160.0];
/// How much of the color is pink.
const TINT: f32 = 0.62;
const SATURATION: f32 = 2.0;
const CONTRAST: f32 = 1.5;

#[derive(Default)]
pub(super) struct Glass {
    loading: Option<Receiver<Option<RgbaImage>>>,
    picture: Option<ImageBrush>,
    /// From the picture to the window.
    place: Affine,
}

impl Glass {
    /// Loads the wallpaper. Until it is there, and on desktops where it can't
    /// be found, nothing shines through.
    pub(super) fn of_desktop() -> Self {
        let (sender, receiver) = channel();
        let load = move || {
            let picture = super::wallpaper::load();
            let _ = sender.send(picture.map(|picture| pink(&blurred(&picture))));
        };
        let thread = std::thread::Builder::new().name("aurora-wallpaper".to_string());
        Self {
            loading: thread.spawn(load).is_ok().then_some(receiver),
            ..Self::default()
        }
    }

    pub(super) fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    pub(super) fn is_there(&self) -> bool {
        self.picture.is_some()
    }

    /// Takes in the wallpaper if it has arrived. Returns whether it has.
    pub(super) fn poll(&mut self) -> bool {
        let Some(loading) = &self.loading else {
            return false;
        };
        match loading.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(picture) => self.picture = picture.map(brush),
            Err(TryRecvError::Disconnected) => {}
        }
        self.loading = None;
        self.is_there()
    }

    /// Says where the window is on the screen, both in pixels of the desktop.
    pub(super) fn put(&mut self, window: Rect, screen: Rect) {
        if let Some(picture) = &self.picture {
            let size = (picture.image.width, picture.image.height);
            self.place = place(size, window, screen);
        }
    }

    /// Fills `shape`, given in pixels of the window.
    pub(super) fn paint(&self, scene: &mut Scene, shape: &impl Shape) {
        if let Some(picture) = &self.picture {
            let place = Some(self.place);
            scene.fill(Fill::NonZero, Affine::IDENTITY, picture, place, shape);
        }
    }
}

fn brush(picture: RgbaImage) -> ImageBrush {
    let (width, height) = picture.dimensions();
    let data = ImageData {
        data: Blob::new(Arc::new(picture.into_raw())),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::Alpha,
        width,
        height,
    };
    ImageBrush::new(data).with_quality(ImageQuality::High)
}

/// A wallpaper covers the screen from its middle.
fn place((width, height): (u32, u32), window: Rect, screen: Rect) -> Affine {
    let (width, height) = (f64::from(width), f64::from(height));
    let scale = (screen.width() / width).max(screen.height() / height);
    let left = screen.center().x - width * scale / 2.0 - window.x0;
    let top = screen.center().y - height * scale / 2.0 - window.y0;
    Affine::translate((left, top)) * Affine::scale(scale)
}

fn blurred(picture: &RgbaImage) -> RgbaImage {
    // Screens are wide, and show all of a high picture's width but not all of
    // its height.
    let shown = (picture.width() as f32).min(picture.height() as f32 * 16.0 / 9.0);
    imageops::blur(picture, (shown * 0.035).max(0.5))
}

/// Keeps the picture's light and shade, and some of its colors.
fn pink(picture: &RgbaImage) -> RgbaImage {
    let light = |[r, g, b, _]: [u8; 4]| {
        0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)
    };
    let count = (picture.width() * picture.height()).max(1);
    let average = picture.pixels().map(|pixel| light(pixel.0)).sum::<f32>() / count as f32;
    let mut tinted = picture.clone();
    for pixel in tinted.pixels_mut() {
        let light = light(pixel.0);
        let shade = (light - average) * (CONTRAST - 1.0);
        for (channel, pink) in pixel.0.iter_mut().zip(PINK) {
            let color = light + (f32::from(*channel) - light) * SATURATION + shade;
            *channel = (color * (1.0 - TINT) + pink * TINT).clamp(0.0, 255.0) as u8;
        }
        pixel.0[3] = 255;
    }
    tinted
}

#[cfg(test)]
mod tests {
    use super::*;
    use vello::kurbo::Point;

    #[test]
    fn the_wallpaper_stays_where_it_is_when_the_window_moves() {
        // On the second of two screens; the picture is as wide as that one.
        let screen = Rect::new(2560.0, 0.0, 2560.0 + 1920.0, 1080.0);
        let at = |x: f64, y: f64| {
            let window = Rect::new(x, y, x + 800.0, y + 600.0);
            place((960, 960), window, screen) * Point::new(480.0, 480.0)
        };
        assert_eq!(at(2560.0, 0.0), Point::new(960.0, 540.0));
        assert_eq!(at(2660.0, 50.0), Point::new(860.0, 490.0));
    }

    #[test]
    fn every_wallpaper_turns_pink_and_keeps_its_light_and_shade() {
        let mut picture = RgbaImage::from_pixel(2, 1, image::Rgba([10, 60, 20, 255]));
        picture.put_pixel(1, 0, image::Rgba([200, 255, 210, 255]));
        let picture = pink(&picture);
        let [dark, bright] = [0, 1].map(|x| picture.get_pixel(x, 0).0);
        for [r, g, b, a] in [dark, bright] {
            assert!(r > g && b > g && a == 255, "{r} {g} {b}");
        }
        assert!(bright[1] > dark[1] + 60);
    }
}
