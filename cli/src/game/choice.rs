//! A relic roll in EE.log is the player's own drop, before they can switch to
//! another player's reward. Read the selected corner triangle at the end instead.
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use bin::inventory::Pickup;
use lib::util::{PIXEL_BASE_RESOLUTION, PIXEL_REWARD_Y, PIXEL_SINGLE_REWARD_WIDTH};

use super::{Region, atomic_write, parse_capture};

pub struct Choice {
    path: PathBuf,
    track: PathBuf,
    blanks: u8,
    pub(super) request: u64,
    slots: Vec<Option<Pickup>>,
    modified: Option<SystemTime>,
    latest: Option<(usize, SystemTime)>,
}

impl Choice {
    pub fn start(
        dir: &Path,
        pid: &str,
        request: u64,
        slots: Vec<Option<Pickup>>,
    ) -> anyhow::Result<Self> {
        let track = dir.join(format!("track-{pid}"));
        atomic_write(&track, format!("{request} {}", slots.len()).as_bytes())?;
        Ok(Self {
            path: dir.join(format!("choice-{pid}")),
            track,
            blanks: 0,
            request,
            slots,
            modified: None,
            latest: None,
        })
    }

    /// Keep tracking the same rewards while another request is reading them again.
    pub fn follow(&mut self, request: u64) {
        self.request = request;
        if self.blanks < 3
            && let Err(e) = atomic_write(
                &self.track,
                format!("{request} {}", self.slots.len()).as_bytes(),
            )
        {
            log::warn!("Cannot track relic choice: {e:#}");
        }
    }

    pub fn sample(&mut self, ui: f32) {
        if self.blanks >= 3 {
            return;
        }
        let Ok(meta) = self.path.metadata() else {
            return;
        };
        let Ok(time) = meta.modified() else { return };
        if self.modified == Some(time) || meta.len() > 4 * 1024 * 1024 {
            return;
        }
        self.modified = Some(time);
        let Ok(bytes) = std::fs::read(&self.path) else {
            return;
        };
        let Ok(frame) = parse_capture(&bytes) else {
            return;
        };
        if frame.request != self.request || frame.regions.len() != self.slots.len() {
            return;
        }
        let scale = frame.height as f32 / PIXEL_BASE_RESOLUTION * ui;
        let mut found = (0..self.slots.len())
            .filter(|&i| has_marker(&frame.regions[i], frame.width, scale, self.slots.len(), i));
        // One blank frame is common while the screen is fading out. Never
        // reuse a previous slot when the new one is unknown or ambiguous.
        if let Some(index) = found.next() {
            self.blanks = 0;
            self.latest = found.next().is_none().then_some((index, time));
        } else if let Some((_, last)) = self.latest {
            // Proton can flush EE.log several seconds after the UI disappears.
            // Preserve a continuous transition to blank corners, but reject a
            // stalled or disconnected capture stream.
            if time.duration_since(last).unwrap_or_default() > Duration::from_millis(900) {
                self.latest = None;
                self.blanks = 0;
                return;
            }
            self.blanks += 1;
            if self.blanks == 3 {
                let _ = std::fs::remove_file(&self.track);
            }
        }
    }

    pub fn finish(mut self, ui: f32) -> Option<Pickup> {
        self.sample(ui);
        let (index, time) = self.latest?;
        let grace = if self.blanks >= 3 {
            Duration::from_secs(20)
        } else {
            Duration::from_millis(900)
        };
        if time.elapsed().ok()? > grace {
            return None;
        }
        log::debug!("Final relic selection in slot {}", index + 1);
        self.slots[index].take()
    }
}

// In 1080p UI coordinates the solid triangle starts about 3px in from the
// corner and extends 27px along both edges. Test its flat fill and diagonal
// contrast independently of theme color, brightness, HDR and card borders.
fn has_marker(region: &Region, width: u32, scale: f32, slots: usize, index: usize) -> bool {
    let right = width as f32 / 2.0
        + (index as f32 + 1.0 - slots as f32 / 2.0) * PIXEL_SINGLE_REWARD_WIDTH * scale;
    let sample = |dx: u32, dy: u32| {
        let x = (right - dx as f32 * scale).floor() as u32;
        let y = ((PIXEL_REWARD_Y + dy as f32) * scale).floor() as u32;
        let Some(pixel) = region
            .pixels
            .get_pixel_checked(x.wrapping_sub(region.x), y.wrapping_sub(region.y))
        else {
            return [0; 3];
        };
        let [r, g, b, _] = pixel.0;
        [r, g, b]
    };
    let fill = sample(9, 9);
    let distance = |dx, dy| {
        fill.into_iter()
            .zip(sample(dx, dy))
            .map(|(a, b)| u32::from(a.abs_diff(b)))
            .sum::<u32>()
    };
    // Parallel lines inside and outside the diagonal, away from its antialiasing.
    let inside = (6..=22).filter(|&x| distance(x, 28 - x) <= 45).count();
    let outside = (6..=30).filter(|&x| distance(x, 38 - x) >= 100).count();
    inside >= 14 && outside >= 20
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    #[test]
    fn markers_follow_centered_slots_at_fractional_scales() {
        for (width, scale, slots) in [(1920, 1.0, 4), (3440, 1.333, 3), (1280, 0.667, 4)] {
            for index in 0..slots {
                let right =
                    width as f32 / 2.0 + (index as f32 + 1.0 - slots as f32 / 2.0) * 240.0 * scale;
                let x = (right - 36.0 * scale).floor() as u32 - 2;
                let y = (220.0 * scale).floor() as u32 - 2;
                let size = (36.0 * scale).ceil() as u32 + 4;
                for marked in [true, false] {
                    let pixels = ImageBuffer::from_fn(size, size, |u, v| {
                        let dx = (right - (x + u) as f32) / scale;
                        let dy = (y + v) as f32 / scale - 220.0;
                        if marked && dx >= 3.0 && dy >= 3.0 && dx + dy <= 33.0 {
                            Rgba([220u8, 182, 70, 255])
                        } else {
                            Rgba([42, 33, 33, 255])
                        }
                    });
                    let region = Region {
                        x,
                        y,
                        pixels: ImageBuffer::from_raw(size, size, pixels.as_raw().as_slice())
                            .unwrap(),
                    };
                    assert_eq!(has_marker(&region, width, scale, slots, index), marked);
                }
            }
        }
    }
}
