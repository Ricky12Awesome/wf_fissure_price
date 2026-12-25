//! Pictures of what the HUD saw, kept for `--debug-dir`.
use std::collections::VecDeque;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use image::{DynamicImage, RgbImage};
use log::{debug, warn};

use super::screen::Title;

const MAX_PICTURES: u32 = 500;
/// The last minute at the normal interval.
const MAX_TITLES: usize = 120;

pub struct Recorder {
    dir: PathBuf,
    /// Tells apart several runs in the same directory.
    run: u64,
    pictures: u32,
    titles: VecDeque<RgbImage>,
    last_text: String,
    writers: Vec<JoinHandle<()>>,
}

impl Recorder {
    pub fn new(dir: PathBuf) -> Self {
        debug!("Saving debug pictures to {}", dir.display());
        Self {
            dir,
            run: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_secs()),
            pictures: 0,
            titles: VecDeque::new(),
            last_text: String::new(),
            writers: vec![],
        }
    }

    pub fn title(&mut self, title: Title) {
        // Scenery reads as a few random letters.
        if title.text != self.last_text && lib::ocr::normalize_string(&title.text).len() >= 8 {
            debug!("Screen title: {:?}", title.text);
        }
        self.last_text = title.text;
        if self.titles.len() == MAX_TITLES {
            self.titles.pop_front();
        }
        self.titles.push_back(title.image);
    }

    /// The last minute of titles in one picture, the newest at the bottom.
    pub fn save_titles(&mut self, reason: &str) {
        let titles = std::mem::take(&mut self.titles);
        let width = titles.iter().map(|title| title.width()).max();
        let height = titles.iter().map(|title| title.height() + 2).sum();
        let Some(width) = width else {
            debug!("No screen titles to save ({reason}), the layer sent none since the last ones");
            return;
        };
        let mut sheet = RgbImage::new(width, height);
        let mut y = 0;
        for title in &titles {
            image::imageops::replace(&mut sheet, title, 0, y);
            y += i64::from(title.height()) + 2;
        }
        self.save(&format!("titles-{reason}"), sheet.into());
    }

    pub fn save(&mut self, name: &str, picture: DynamicImage) {
        self.pictures += 1;
        if self.pictures > MAX_PICTURES {
            if self.pictures == MAX_PICTURES + 1 {
                warn!("Saved {MAX_PICTURES} debug pictures, not saving any more");
            }
            return;
        }
        let name = format!("{}-{:03}-{name}.png", self.run, self.pictures);
        debug!("Saving debug picture {name}");
        let path = self.dir.join(name);
        // Compressing a picture takes longer than the HUD may be late.
        self.writers.retain(|writer| !writer.is_finished());
        self.writers.push(std::thread::spawn(move || {
            if let Err(error) = picture.save(&path) {
                warn!("Cannot save debug picture {}: {error}", path.display());
            }
        }));
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        for writer in self.writers.drain(..) {
            let _ = writer.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_saved_as_one_picture_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = Recorder::new(dir.path().to_owned());
        recorder.save_titles("empty");
        for i in 0..MAX_TITLES as u32 + 5 {
            recorder.title(Title {
                text: String::new(),
                image: RgbImage::from_pixel(8 + i % 2, 4, image::Rgb([i as u8; 3])),
            });
        }
        recorder.save_titles("closed");
        recorder.save_titles("again");
        drop(recorder);
        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        let name = files[0].file_name().into_string().unwrap();
        assert!(name.ends_with("-001-titles-closed.png"), "{name}");
        let sheet = image::open(files[0].path()).unwrap().to_rgb8();
        assert_eq!(sheet.dimensions(), (9, MAX_TITLES as u32 * 6));
        assert_eq!(sheet.get_pixel(0, 0).0, [5; 3], "the oldest are dropped");
        assert_eq!(
            sheet.get_pixel(0, sheet.height() - 3).0,
            [MAX_TITLES as u8 + 4; 3]
        );
    }
}
