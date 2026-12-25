use std::borrow::Cow;

use gpui_kit::assets::{Assets as DefaultAssets, icon_assets};
use gpui_kit::{AssetSource, Result, SharedString};

icon_assets!(
    PageIcons,
    [FileX, Keyboard, Move, Palette, ScanText, TriangleAlert]
);

/// The icons that components use, and the ones that only this window has.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match PageIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => DefaultAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = DefaultAssets.list(path)?;
        paths.extend(PageIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
