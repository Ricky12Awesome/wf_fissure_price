pub use ::overlay::*;
use femtovg::{Canvas, ImageFlags, ImageId, ImageSource, Paint, Path, Renderer};
use image::DynamicImage;
use lib::theme::Theme;
use lib::wfinfo::Item;

#[derive(Debug)]
pub struct Overlay<'a> {
    pub scale: f32,
    pub items: Vec<Option<Item>>,
    pub theme: &'a Theme,
}

/// Upload the static reward panel once per overlay, even on animated backends.
pub(crate) struct Panel {
    pub pixels: DynamicImage,
    pub texture: Option<ImageId>,
}

impl<T: Renderer> OverlayRenderer<T> for Panel {
    fn setup(&mut self, canvas: &mut Canvas<T>, _: &OverlayTime) -> Result<(), Error> {
        self.texture =
            Some(canvas.create_image(ImageSource::try_from(&self.pixels)?, ImageFlags::empty())?);
        Ok(())
    }

    fn draw(&mut self, canvas: &mut Canvas<T>, _: &OverlayTime) -> Result<(), Error> {
        let (w, h) = (canvas.width() as f32, canvas.height() as f32);
        let mut rect = Path::new();
        rect.rect(0.0, 0.0, w, h);
        let paint = Paint::image(self.texture.expect("panel setup"), 0.0, 0.0, w, h, 0.0, 1.0);
        canvas.fill_path(&rect, &paint);
        Ok(())
    }
}
