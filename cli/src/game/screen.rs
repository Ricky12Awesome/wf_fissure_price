//! Recognizes the reward screen by its title. The game buffers EE.log, so the log can
//! report the rewards when they are already gone.
use image::RgbImage;
use lib::util::PIXEL_BASE_RESOLUTION;

use super::parse_capture;

/// How often the layer samples the title.
const INTERVAL_MS: u64 = 500;
/// While the rewards are there, so that the HUD does not cover the next screen.
const OPEN_INTERVAL_MS: u64 = 250;

#[derive(Default)]
pub struct Screen {
    pub open: bool,
    misses: u8,
    /// The player closed the prices, so nothing but the player brings them back.
    pub dismissed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Opened,
    Closed,
}

impl Screen {
    pub fn interval_ms(&self) -> u64 {
        if self.open {
            OPEN_INTERVAL_MS
        } else {
            INTERVAL_MS
        }
    }

    pub fn update(&mut self, rewards: bool) -> Option<Change> {
        if rewards {
            self.misses = 0;
        } else {
            self.misses = self.misses.saturating_add(1);
        }
        // One title can be unreadable in front of moving scenery.
        if self.open == rewards || (self.open && self.misses < 2) {
            return None;
        }
        self.open = rewards;
        self.dismissed = false;
        Some(if rewards {
            Change::Opened
        } else {
            Change::Closed
        })
    }
}

pub struct Title {
    pub text: String,
    pub image: RgbImage,
}

impl Title {
    pub fn read(bytes: &[u8], ui: f32) -> anyhow::Result<Self> {
        let frame = parse_capture(bytes)?;
        let scale = frame.height as f32 / PIXEL_BASE_RESOLUTION * ui;
        let pixels = &frame.regions[0].pixels;
        let image = RgbImage::from_fn(pixels.width(), pixels.height(), |x, y| {
            let [r, g, b, _] = pixels.get_pixel(x, y).0;
            image::Rgb([r, g, b])
        });
        let text = lib::ocr::screen_title(&image, scale)?;
        Ok(Self { text, image })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_unreadable_title_does_not_close_the_screen() {
        let mut screen = Screen::default();
        let mut update = |titles: &[bool]| {
            titles
                .iter()
                .filter_map(|&rewards| screen.update(rewards))
                .collect::<Vec<_>>()
        };
        assert_eq!(update(&[false, false, false]), []);
        assert_eq!(update(&[true, true, false, true, false]), [Change::Opened]);
        assert_eq!(update(&[false, false]), [Change::Closed]);
        assert_eq!(update(&[true]), [Change::Opened]);
    }
}
