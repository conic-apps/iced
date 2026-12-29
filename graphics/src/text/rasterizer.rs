//! Platform-native glyph rasterization and Skia-equivalent mask gamma
//! adjustment.
//!
//! Shaping and layout stay in `cosmic-text`, while monochrome glyph bitmaps are
//! rasterized through the host OS scaler (CoreGraphics on macOS, DirectWrite on
//! Windows, FreeType on Linux) with `swash` retained for color glyphs, pixel
//! fonts, and fallback.
use cosmic_text::{
    CacheKey, CacheKeyFlags, FontSystem, Placement, SwashCache, SwashContent,
    SwashImage,
};
use rustc_hash::FxHashMap;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(all(unix, not(target_os = "macos")))]
mod linux;

/// Platform-tuned parameters matching Skia's `SkMaskGamma` pre-blend model.
///
/// When blending linear glyph coverage onto an sRGB target (the `web-colors`
/// path), raw alpha blending darkens light text edges on dark backgrounds and
/// over-darkens dark text on light backgrounds. Adjusting the mask coverage by
/// foreground luminance and contrast reproduces Skia's text weight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaskGamma {
    /// Display gamma exponent used for luminance-aware coverage correction.
    pub gamma: f32,
    /// Contrast boost applied to partially covered edge pixels (strongest for
    /// dark text on light backgrounds, matching Skia's `SK_GAMMA_CONTRAST`).
    pub contrast: f32,
}

impl MaskGamma {
    /// Returns the platform defaults matching Skia's native text pipeline.
    pub const fn platform() -> Self {
        #[cfg(target_os = "macos")]
        {
            // CoreGraphics font smoothing bakes an effective ~1.5 gamma curve
            // between dark-on-light and light-on-dark glyphs; `macos.rs`
            // linearizes black-on-white output with the same exponent so dark
            // and light surfaces both match native CoreGraphics / Skia.
            Self {
                gamma: 1.5,
                contrast: 0.0,
            }
        }

        #[cfg(target_os = "windows")]
        {
            // Matches Skia's DirectWrite defaults (`SK_GAMMA_EXPONENT = 1.4`,
            // `SK_GAMMA_CONTRAST = 0.5`).
            Self {
                gamma: 1.4,
                contrast: 0.5,
            }
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            // Matches Skia's Linux FreeType defaults (`SK_GAMMA_EXPONENT = 1.2`,
            // `SK_GAMMA_CONTRAST = 0.2`).
            Self {
                gamma: 1.2,
                contrast: 0.2,
            }
        }
    }

    /// Adjusts a raw linear coverage sample `mask` in `[0.0, 1.0]` for a
    /// foreground color of relative sRGB luminance `luma` in `[0.0, 1.0]`.
    pub fn adjust_coverage(self, mask: f32, luma: f32) -> f32 {
        let a = mask.clamp(0.0, 1.0);
        if a <= 0.0 || a >= 1.0 {
            return a;
        }

        let luma = luma.clamp(0.0, 1.0);
        let contrast = self.contrast * (1.0 - luma);
        let a = (a + contrast * a * (1.0 - a)).clamp(0.0, 1.0);

        let inv_gamma = 1.0 / self.gamma;
        let white_on_black = a.powf(inv_gamma);
        let black_on_white = 1.0 - (1.0 - a).powf(inv_gamma);

        black_on_white + (white_on_black - black_on_white) * luma
    }

    /// Computes relative luminance in `[0.0, 1.0]` from sRGB `[r, g, b]`.
    pub fn srgb_luminance(r: f32, g: f32, b: f32) -> f32 {
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
}

/// A glyph rasterizer backed by the host OS font engine, with `swash` fallback.
pub struct Rasterizer {
    swash: SwashCache,
    color_table_cache: FxHashMap<cosmic_text::fontdb::ID, bool>,
    #[cfg(target_os = "macos")]
    native: macos::CoreTextRasterizer,
    #[cfg(target_os = "windows")]
    native: windows::DirectWriteRasterizer,
    #[cfg(all(unix, not(target_os = "macos")))]
    native: linux::FreeTypeRasterizer,
}

impl Default for Rasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Rasterizer {
    /// Creates a new [`Rasterizer`].
    pub fn new() -> Self {
        Self {
            swash: SwashCache::new(),
            color_table_cache: FxHashMap::default(),
            #[cfg(target_os = "macos")]
            native: macos::CoreTextRasterizer::new(),
            #[cfg(target_os = "windows")]
            native: windows::DirectWriteRasterizer::new(),
            #[cfg(all(unix, not(target_os = "macos")))]
            native: linux::FreeTypeRasterizer::new(),
        }
    }

    /// Rasterizes a single glyph identified by `cache_key`.
    pub fn rasterize(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<SwashImage> {
        let font_size = f32::from_bits(cache_key.font_size_bits);
        if font_size <= 0.0
            || !font_size.is_finite()
            || cache_key.flags.contains(CacheKeyFlags::PIXEL_FONT)
        {
            return self.swash.get_image_uncached(font_system, cache_key);
        }

        if self.has_color_tables(font_system, cache_key)
            && let Some(image) =
                self.swash.get_image_uncached(font_system, cache_key)
            && image.content == SwashContent::Color
        {
            return Some(image);
        }

        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(unix, not(target_os = "macos"))
        ))]
        if let Some(image) = self.native.rasterize(font_system, cache_key) {
            return Some(image);
        }

        self.swash.get_image_uncached(font_system, cache_key)
    }

    fn has_color_tables(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> bool {
        if let Some(&has_color) = self.color_table_cache.get(&cache_key.font_id)
        {
            return has_color;
        }

        let has_color = font_system
            .get_font(cache_key.font_id, cache_key.font_weight)
            .is_some_and(|font| {
                let swash_font = font.as_swash();
                swash_font.color_palettes().len() > 0
                    || swash_font.color_strikes().len() > 0
            });

        let _ = self.color_table_cache.insert(cache_key.font_id, has_color);
        has_color
    }
}

impl std::fmt::Debug for Rasterizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rasterizer").finish_non_exhaustive()
    }
}

/// Builds a 0x0 empty mask [`SwashImage`] for whitespace/invisible glyphs so
/// callers can cache them as skipped instead of re-rasterizing every frame.
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(unix, not(target_os = "macos"))
))]
pub(crate) fn empty_mask_image() -> SwashImage {
    let mut image = SwashImage::new();
    image.content = SwashContent::Mask;
    image.placement = Placement {
        left: 0,
        top: 0,
        width: 0,
        height: 0,
    };
    image
}

/// Trims fully transparent border rows and columns from a tightly packed 1-bpp
/// alpha mask, returning the cropped buffer and adjusted [`Placement`].
#[cfg(target_os = "macos")]
pub(crate) fn trim_alpha_mask(
    data: &[u8],
    width: usize,
    height: usize,
    left: i32,
    top: i32,
) -> SwashImage {
    let mut min_x = width;
    let mut max_x = 0usize;
    let mut min_y = height;
    let mut max_y = 0usize;

    for y in 0..height {
        let row = &data[y * width..(y + 1) * width];
        for (x, &alpha) in row.iter().enumerate() {
            if alpha != 0 {
                min_x = min_x.min(x);
                max_x = max_x.max(x + 1);
                min_y = min_y.min(y);
                max_y = max_y.max(y + 1);
            }
        }
    }

    if min_x >= max_x || min_y >= max_y {
        return empty_mask_image();
    }

    let trimmed_w = max_x - min_x;
    let trimmed_h = max_y - min_y;
    let mut cropped = Vec::with_capacity(trimmed_w * trimmed_h);

    for y in min_y..max_y {
        let start = y * width + min_x;
        cropped.extend_from_slice(&data[start..start + trimmed_w]);
    }

    let mut image = SwashImage::new();
    image.content = SwashContent::Mask;
    image.placement = Placement {
        left: left + min_x as i32,
        top: top - min_y as i32,
        width: trimmed_w as u32,
        height: trimmed_h as u32,
    };
    image.data = cropped;
    image
}

/// Resolves the clamped `wght` variation value if the font exposes a variable
/// weight axis.
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(unix, not(target_os = "macos"))
))]
pub(crate) fn variable_weight(
    font: &cosmic_text::Font,
    weight: u16,
) -> Option<f32> {
    let wght_tag = swash::Tag::from_be_bytes(*b"wght");
    let axis = font.as_swash().variations().find_by_tag(wght_tag)?;
    Some(f32::from(weight).clamp(axis.min_value(), axis.max_value()))
}

#[cfg(test)]
mod tests {
    use super::{MaskGamma, Rasterizer};
    use cosmic_text::{
        Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
    };

    #[test]
    fn mask_gamma_preserves_endpoints_and_lifts_light_text() {
        let mg = MaskGamma {
            gamma: 2.0,
            contrast: 0.0,
        };

        assert_eq!(mg.adjust_coverage(0.0, 1.0), 0.0);
        assert_eq!(mg.adjust_coverage(1.0, 1.0), 1.0);
        assert_eq!(mg.adjust_coverage(0.0, 0.0), 0.0);
        assert_eq!(mg.adjust_coverage(1.0, 0.0), 1.0);

        // White text on dark background lifts 0.5 to sqrt(0.5) ~= 0.707.
        let light = mg.adjust_coverage(0.5, 1.0);
        assert!((light - 0.5_f32.sqrt()).abs() < 1e-4, "light={light}");

        // Black text on light background maps 0.5 to 1 - sqrt(0.5) ~= 0.293.
        let dark = mg.adjust_coverage(0.5, 0.0);
        assert!((dark - (1.0 - 0.5_f32.sqrt())).abs() < 1e-4, "dark={dark}");
    }

    #[test]
    fn native_rasterizer_matches_placement_and_produces_ink() {
        let mut font_system = FontSystem::new();
        let mut buffer =
            Buffer::new(&mut font_system, Metrics::new(28.0, 34.0));
        buffer.set_size(&mut font_system, Some(400.0), Some(100.0));
        buffer.set_text(
            &mut font_system,
            "Hello 123 中文",
            &Attrs::new()
                .family(Family::SansSerif)
                .weight(Weight::NORMAL),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut font_system, false);

        let mut rasterizer = Rasterizer::new();
        let mut swash = SwashCache::new();
        let mut native_ink = 0u64;
        let mut swash_ink = 0u64;
        let mut glyph_count = 0usize;

        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let physical = glyph.physical((0.0, 0.0), 1.0);
                let Some(native_img) =
                    rasterizer.rasterize(&mut font_system, physical.cache_key)
                else {
                    continue;
                };
                let Some(swash_img) = swash
                    .get_image_uncached(&mut font_system, physical.cache_key)
                else {
                    continue;
                };

                if swash_img.placement.width == 0 {
                    continue;
                }

                glyph_count += 1;
                let n_sum: u64 =
                    native_img.data.iter().map(|&a| u64::from(a)).sum();
                let s_sum: u64 =
                    swash_img.data.iter().map(|&a| u64::from(a)).sum();
                native_ink += n_sum;
                swash_ink += s_sum;

                assert!(
                    (native_img.placement.left - swash_img.placement.left)
                        .abs()
                        <= 3,
                    "left mismatch: native={:?} swash={:?}",
                    native_img.placement,
                    swash_img.placement
                );
                assert!(
                    (native_img.placement.top - swash_img.placement.top).abs()
                        <= 3,
                    "top mismatch: native={:?} swash={:?}",
                    native_img.placement,
                    swash_img.placement
                );
            }
        }

        eprintln!(
            "glyphs={glyph_count} native_ink={native_ink} swash_ink={swash_ink} ratio={:.3}",
            native_ink as f64 / swash_ink.max(1) as f64
        );

        assert!(glyph_count > 0);
        assert!(native_ink > 0);
    }
}
