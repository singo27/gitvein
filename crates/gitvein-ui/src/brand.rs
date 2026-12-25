//! Embedded GitVein brand icon assets (zero runtime disk I/O).

use std::sync::{Arc, LazyLock};

use gpui::{Image, ImageFormat};

const APP_ICON_64_PNG: &[u8] = include_bytes!("../../../assets/icon/png/64x64.png");
const APP_ICON_128_PNG: &[u8] = include_bytes!("../../../assets/icon/png/128x128.png");

/// Monochrome `currentColor` vector brand mark bytes for GPUI `svg().data(...)`.
pub const APP_ICON_MONO_SVG: &[u8] = include_bytes!("../../../assets/icon/GitVein-mono.svg");

static APP_ICON_SMALL: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        APP_ICON_64_PNG.to_vec(),
    ))
});

static APP_ICON_LARGE: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        APP_ICON_128_PNG.to_vec(),
    ))
});

/// Crisp 64×64 embedded app icon suitable for titlebar and compact badges (16–32px HiDPI).
pub fn app_icon_small() -> Arc<Image> {
    Arc::clone(&APP_ICON_SMALL)
}

/// Crisp 128×128 embedded app icon suitable for About cards and empty-state emblems (48–64px HiDPI).
pub fn app_icon_large() -> Arc<Image> {
    Arc::clone(&APP_ICON_LARGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

    #[test]
    fn embedded_brand_assets_are_valid() {
        assert!(APP_ICON_64_PNG.starts_with(PNG_SIGNATURE));
        assert!(APP_ICON_128_PNG.starts_with(PNG_SIGNATURE));
        assert!(APP_ICON_MONO_SVG.starts_with(b"<?xml") || APP_ICON_MONO_SVG.starts_with(b"<svg"));
        assert_eq!(app_icon_small().format(), ImageFormat::Png);
        assert_eq!(app_icon_large().format(), ImageFormat::Png);
    }
}
