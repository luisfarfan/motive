//! Motive's symbol, drawn from the vector masters in the repository's `brand/` folder (their one owner).
//! Each variant is decoded once; GPUI caches the rendered image by the bytes' hash.

use std::sync::{Arc, LazyLock};

use gpui_kit::*;

static LIGHT: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../brand/logo/motive-symbol-small.svg").to_vec(),
    ))
});
static DARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("../../brand/logo/motive-symbol-small-dark.svg").to_vec(),
    ))
});

/// The symbol at `size` points, in its two-scene small cut, light or dark.
pub fn mark(size: f32, dark: bool) -> impl IntoElement {
    img(if dark { DARK.clone() } else { LIGHT.clone() })
        .size(px(size))
        .flex_shrink_0()
}
