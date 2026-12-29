#![allow(unsafe_code)]

use std::ptr::{self, NonNull};

use cosmic_text::{CacheKey, CacheKeyFlags, FontSystem, SwashImage, fontdb};
use objc2_core_foundation::{
    CFArray, CFData, CFNumber, CFRetained, CFString, CFURL, CGAffineTransform,
    CGPoint, CGRect, CGSize, Type as _,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGTextDrawingMode, kCGColorSpaceSRGB,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorFromData,
    CTFontManagerCreateFontDescriptorsFromData,
    CTFontManagerCreateFontDescriptorsFromURL, CTFontOrientation,
    kCTFontNameAttribute,
};
use rustc_hash::FxHashMap;

use super::{empty_mask_image, trim_alpha_mask, variable_weight};

/// Padding around the geometric glyph bounds so CoreGraphics font smoothing
/// dilation never clips at the edge of the bitmap context.
const SMOOTHING_PAD: i32 = 2;

/// Cap the `CTFont` instance cache so dynamic font-size animations do not grow
/// without bound.
const MAX_CACHED_FONTS: usize = 256;

/// `tan(14°)`, matching `cosmic-text`'s `FAKE_ITALIC` skew angle.
const FAKE_ITALIC_SLANT: f64 = 0.249_328_002_843_180_68;

/// `'wght'` OpenType axis tag as a 32-bit integer for CoreText variation keys.
const WGHT_TAG: i32 = i32::from_be_bytes(*b"wght");

/// Maximum glyph bitmap dimension we will rasterize in a single CoreGraphics
/// surface; larger glyphs fall back to `swash`.
const MAX_GLYPH_EXTENT: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FontInstanceKey {
    font_id: fontdb::ID,
    weight: u16,
    size_bits: u32,
    fake_italic: bool,
}

/// CoreText + CoreGraphics glyph rasterizer with macOS font smoothing.
pub(crate) struct CoreTextRasterizer {
    descriptors: FxHashMap<fontdb::ID, Option<CFRetained<CTFontDescriptor>>>,
    fonts: FxHashMap<FontInstanceKey, Option<CFRetained<CTFont>>>,
    color_space: Option<CFRetained<CGColorSpace>>,
    linearize_lut: [u8; 256],
    rgba_scratch: Vec<u8>,
    mask_scratch: Vec<u8>,
}

impl CoreTextRasterizer {
    pub(crate) fn new() -> Self {
        // CoreGraphics only enables font smoothing on RGB bitmap contexts and
        // outputs sRGB-encoded black-on-white coverage. Linearizing the raw
        // alpha with `MaskGamma::platform().gamma` lets `MaskGamma` reproduce
        // native CoreGraphics weight on both dark and light backgrounds.
        let color_space =
            unsafe { CGColorSpace::with_name(Some(kCGColorSpaceSRGB)) }
                .or_else(CGColorSpace::new_device_rgb);

        let gamma = f64::from(crate::text::MaskGamma::platform().gamma);
        let mut linearize_lut = [0u8; 256];
        for (i, slot) in linearize_lut.iter_mut().enumerate() {
            let a_cg = i as f64 / 255.0;
            let a_lin = 1.0 - (1.0 - a_cg).powf(gamma);
            *slot = (a_lin * 255.0).round().clamp(0.0, 255.0) as u8;
        }

        Self {
            descriptors: FxHashMap::default(),
            fonts: FxHashMap::default(),
            color_space,
            linearize_lut,
            rgba_scratch: Vec::new(),
            mask_scratch: Vec::new(),
        }
    }

    pub(crate) fn rasterize(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<SwashImage> {
        let color_space = self.color_space.as_ref()?.clone();
        let font_size = f32::from_bits(cache_key.font_size_bits);
        let fake_italic = cache_key.flags.contains(CacheKeyFlags::FAKE_ITALIC);

        let ct_font = self.get_or_create_ct_font(
            font_system,
            cache_key.font_id,
            cache_key.font_weight.0,
            font_size,
            fake_italic,
        )?;

        let glyph = cache_key.glyph_id;
        let mut bbox = CGRect::ZERO;

        let bounds = unsafe {
            ct_font.bounding_rects_for_glyphs(
                CTFontOrientation::Default,
                NonNull::from(&glyph),
                &mut bbox,
                1,
            )
        };

        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            return Some(empty_mask_image());
        }

        let sub_x = f64::from(cache_key.x_bin.as_float());
        let sub_y = f64::from(cache_key.y_bin.as_float());

        let min_x = (bounds.origin.x + sub_x).floor() as i32 - SMOOTHING_PAD;
        let max_x = (bounds.origin.x + bounds.size.width + sub_x).ceil() as i32
            + SMOOTHING_PAD;
        let min_y = (bounds.origin.y + sub_y).floor() as i32 - SMOOTHING_PAD;
        let max_y = (bounds.origin.y + bounds.size.height + sub_y).ceil()
            as i32
            + SMOOTHING_PAD;

        let width = usize::try_from(max_x - min_x).ok()?;
        let height = usize::try_from(max_y - min_y).ok()?;

        if width == 0
            || height == 0
            || width > MAX_GLYPH_EXTENT
            || height > MAX_GLYPH_EXTENT
        {
            return None;
        }

        let bytes_per_row = width * 4;
        self.rgba_scratch.clear();
        self.rgba_scratch.resize(bytes_per_row * height, 0xFF);

        let bitmap_info = CGImageAlphaInfo::NoneSkipFirst.0
            | if cfg!(target_endian = "little") {
                CGImageByteOrderInfo::Order32Little.0
            } else {
                CGImageByteOrderInfo::Order32Big.0
            };

        let context = unsafe {
            CGBitmapContextCreate(
                self.rgba_scratch.as_mut_ptr().cast(),
                width,
                height,
                8,
                bytes_per_row,
                Some(&color_space),
                bitmap_info,
            )
        }?;

        CGContext::set_allows_antialiasing(Some(&context), true);
        CGContext::set_should_antialias(Some(&context), true);
        CGContext::set_allows_font_smoothing(Some(&context), true);
        CGContext::set_should_smooth_fonts(Some(&context), true);
        CGContext::set_allows_font_subpixel_positioning(Some(&context), true);
        CGContext::set_should_subpixel_position_fonts(Some(&context), true);
        CGContext::set_allows_font_subpixel_quantization(Some(&context), false);
        CGContext::set_should_subpixel_quantize_fonts(Some(&context), false);
        CGContext::set_text_drawing_mode(
            Some(&context),
            CGTextDrawingMode::Fill,
        );

        // Fill white, draw black glyph: CoreGraphics applies full font
        // smoothing dilation in RGBX contexts on white background.
        CGContext::set_rgb_fill_color(Some(&context), 1.0, 1.0, 1.0, 1.0);
        CGContext::fill_rect(
            Some(&context),
            CGRect::new(
                CGPoint::ZERO,
                CGSize::new(width as f64, height as f64),
            ),
        );
        CGContext::set_rgb_fill_color(Some(&context), 0.0, 0.0, 0.0, 1.0);

        let position =
            CGPoint::new(sub_x - f64::from(min_x), sub_y - f64::from(min_y));

        unsafe {
            ct_font.draw_glyphs(
                NonNull::from(&glyph),
                NonNull::from(&position),
                1,
                &context,
            );
        }

        // Convert BGRA/XRGB white-background pixels into a single-channel
        // coverage mask. In little-endian `NoneSkipFirst | Order32Little`,
        // bytes are `[B, G, R, X]`; in big-endian, `[X, R, G, B]`.
        self.mask_scratch.clear();
        self.mask_scratch.reserve(width * height);

        for px in self.rgba_scratch.as_chunks::<4>().0 {
            let (r, g, b) = if cfg!(target_endian = "little") {
                (u16::from(px[2]), u16::from(px[1]), u16::from(px[0]))
            } else {
                (u16::from(px[1]), u16::from(px[2]), u16::from(px[3]))
            };
            let gray = ((r + g + b + 1) / 3) as usize;
            self.mask_scratch.push(self.linearize_lut[255 - gray]);
        }

        Some(trim_alpha_mask(
            &self.mask_scratch,
            width,
            height,
            min_x,
            max_y,
        ))
    }

    fn get_or_create_ct_font(
        &mut self,
        font_system: &mut FontSystem,
        font_id: fontdb::ID,
        weight: u16,
        font_size: f32,
        fake_italic: bool,
    ) -> Option<CFRetained<CTFont>> {
        let key = FontInstanceKey {
            font_id,
            weight,
            size_bits: font_size.to_bits(),
            fake_italic,
        };

        if let Some(cached) = self.fonts.get(&key) {
            return cached.clone();
        }

        if self.fonts.len() >= MAX_CACHED_FONTS {
            self.fonts.clear();
        }

        let base_descriptor =
            self.get_or_create_descriptor(font_system, font_id)?;
        let varied_weight = font_system
            .get_font(font_id, fontdb::Weight(weight))
            .and_then(|font| variable_weight(&font, weight));

        let descriptor = if let Some(wght) = varied_weight {
            let axis_key = CFNumber::new_i32(WGHT_TAG);
            unsafe {
                base_descriptor.copy_with_variation(&axis_key, f64::from(wght))
            }
        } else {
            base_descriptor
        };

        let matrix = CGAffineTransform {
            a: 1.0,
            b: 0.0,
            c: if fake_italic { FAKE_ITALIC_SLANT } else { 0.0 },
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        };

        let matrix_ptr = if fake_italic {
            ptr::from_ref(&matrix)
        } else {
            ptr::null()
        };

        let ct_font = unsafe {
            CTFont::with_font_descriptor(
                &descriptor,
                f64::from(font_size),
                matrix_ptr,
            )
        };

        let _ = self.fonts.insert(key, Some(ct_font.clone()));
        Some(ct_font)
    }

    fn get_or_create_descriptor(
        &mut self,
        font_system: &mut FontSystem,
        font_id: fontdb::ID,
    ) -> Option<CFRetained<CTFontDescriptor>> {
        if let Some(cached) = self.descriptors.get(&font_id) {
            return cached.clone();
        }

        let face_info = font_system.db().face(font_id).cloned();
        let descriptor = face_info.and_then(|face| {
            // Prefer file URL for on-disk system fonts (including `.ttc`
            // collections like PingFang.ttc) so CoreText maps the file instead
            // of copying multi-megabyte font blobs.
            let array: Option<CFRetained<CFArray>> = match &face.source {
                fontdb::Source::File(path) => CFURL::from_file_path(path)
                    .and_then(|url| unsafe {
                        CTFontManagerCreateFontDescriptorsFromURL(&url)
                    }),
                fontdb::Source::Binary(_)
                | fontdb::Source::SharedFile(_, _) => None,
            };

            let array = array.or_else(|| {
                let font = font_system.get_font(font_id, face.weight)?;
                let cf_data = CFData::from_bytes(font.data());
                Some(unsafe {
                    CTFontManagerCreateFontDescriptorsFromData(&cf_data)
                })
            });

            if let Some(array) = array
                && let Some(desc) = select_descriptor(
                    &array,
                    face.index,
                    &face.post_script_name,
                )
            {
                return Some(desc);
            }

            if face.index == 0 {
                let font = font_system.get_font(font_id, face.weight)?;
                let cf_data = CFData::from_bytes(font.data());
                return unsafe {
                    CTFontManagerCreateFontDescriptorFromData(&cf_data)
                };
            }

            None
        });

        let _ = self.descriptors.insert(font_id, descriptor.clone());
        descriptor
    }
}

fn select_descriptor(
    array: &CFArray,
    index: u32,
    post_script_name: &str,
) -> Option<CFRetained<CTFontDescriptor>> {
    // `.ttc` collections can be returned in a different order than `fontdb`'s
    // table index, so match by PostScript name first when multiple faces exist.
    if !post_script_name.is_empty() && array.count() > 1 {
        for i in 0..array.count() {
            if let Some(desc) = descriptor_at_index(array, i as u32)
                && let Some(attr) =
                    unsafe { desc.attribute(kCTFontNameAttribute) }
                && let Ok(name) = attr.downcast::<CFString>()
                && name.to_string() == post_script_name
            {
                return Some(desc);
            }
        }
    }

    descriptor_at_index(array, index)
}

fn descriptor_at_index(
    array: &CFArray,
    index: u32,
) -> Option<CFRetained<CTFontDescriptor>> {
    let idx = isize::try_from(index).ok()?;
    if idx < 0 || idx >= array.count() {
        return None;
    }

    let raw = unsafe { array.value_at_index(idx) };
    let ptr = NonNull::new(raw.cast::<CTFontDescriptor>().cast_mut())?;
    let desc_ref: &CTFontDescriptor = unsafe { ptr.as_ref() };
    Some(desc_ref.retain())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::MaskGamma;
    use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping, Weight};

    #[test]
    fn matches_direct_coregraphics_srgb_ink_on_dark_and_light() {
        let mut fs = FontSystem::new();
        let mut buf = Buffer::new(&mut fs, Metrics::new(28.0, 34.0));
        buf.set_size(&mut fs, Some(400.0), Some(100.0));
        buf.set_text(
            &mut fs,
            "Hello 0123456789 中文",
            &Attrs::new()
                .family(Family::SansSerif)
                .weight(Weight::NORMAL),
            Shaping::Advanced,
            None,
        );
        buf.shape_until_scroll(&mut fs, false);

        let mut ct = CoreTextRasterizer::new();
        let srgb_space =
            unsafe { CGColorSpace::with_name(Some(kCGColorSpaceSRGB)) }
                .expect("sRGB color space");
        let mg = MaskGamma::platform();

        let mut cg_dark = 0.0f64;
        let mut cg_light = 0.0f64;
        let mut our_dark = 0.0f64;
        let mut our_light = 0.0f64;

        for run in buf.layout_runs() {
            for glyph in run.glyphs {
                let p = glyph.physical((0.0, 0.0), 1.0);
                let Some(img) = ct.rasterize(&mut fs, p.cache_key) else {
                    continue;
                };
                if img.placement.width == 0 {
                    continue;
                }

                for &m in &img.data {
                    let a = f32::from(m) / 255.0;
                    our_dark += f64::from(mg.adjust_coverage(a, 1.0));
                    our_light += f64::from(mg.adjust_coverage(a, 0.0));
                }

                let font = ct
                    .get_or_create_ct_font(
                        &mut fs,
                        p.cache_key.font_id,
                        p.cache_key.font_weight.0,
                        f32::from_bits(p.cache_key.font_size_bits),
                        false,
                    )
                    .expect("CTFont");
                let w = img.placement.width as usize + 8;
                let h = img.placement.height as usize + 8;
                let bitmap_info = CGImageAlphaInfo::NoneSkipFirst.0
                    | CGImageByteOrderInfo::Order32Little.0;

                for (is_dark, acc) in
                    [(true, &mut cg_dark), (false, &mut cg_light)]
                {
                    let mut px = vec![0u8; w * h * 4];
                    let ctx = unsafe {
                        CGBitmapContextCreate(
                            px.as_mut_ptr().cast(),
                            w,
                            h,
                            8,
                            w * 4,
                            Some(&srgb_space),
                            bitmap_info,
                        )
                    }
                    .expect("bitmap context");
                    CGContext::set_allows_antialiasing(Some(&ctx), true);
                    CGContext::set_should_antialias(Some(&ctx), true);
                    CGContext::set_allows_font_smoothing(Some(&ctx), true);
                    CGContext::set_should_smooth_fonts(Some(&ctx), true);
                    CGContext::set_allows_font_subpixel_positioning(
                        Some(&ctx),
                        true,
                    );
                    CGContext::set_should_subpixel_position_fonts(
                        Some(&ctx),
                        true,
                    );
                    CGContext::set_allows_font_subpixel_quantization(
                        Some(&ctx),
                        false,
                    );
                    CGContext::set_should_subpixel_quantize_fonts(
                        Some(&ctx),
                        false,
                    );

                    let (bg, fg) =
                        if is_dark { (0.0, 1.0) } else { (1.0, 0.0) };
                    CGContext::set_rgb_fill_color(Some(&ctx), bg, bg, bg, 1.0);
                    CGContext::fill_rect(
                        Some(&ctx),
                        CGRect::new(
                            CGPoint::ZERO,
                            CGSize::new(w as f64, h as f64),
                        ),
                    );
                    CGContext::set_rgb_fill_color(Some(&ctx), fg, fg, fg, 1.0);
                    let pos = CGPoint::new(
                        4.0 - f64::from(img.placement.left),
                        4.0 - f64::from(
                            img.placement.top - img.placement.height as i32,
                        ),
                    );
                    unsafe {
                        font.draw_glyphs(
                            NonNull::from(&p.cache_key.glyph_id),
                            NonNull::from(&pos),
                            1,
                            &ctx,
                        );
                    }
                    for chunk in px.as_chunks::<4>().0 {
                        let g = (f64::from(chunk[0])
                            + f64::from(chunk[1])
                            + f64::from(chunk[2]))
                            / (3.0 * 255.0);
                        *acc += if is_dark { g } else { 1.0 - g };
                    }
                }
            }
        }

        let dark_ratio = our_dark / cg_dark;
        let light_ratio = our_light / cg_light;
        assert!(
            (0.95..=1.05).contains(&dark_ratio),
            "dark ink drifted from CoreGraphics: our={our_dark:.1} cg={cg_dark:.1}"
        );
        assert!(
            (0.95..=1.05).contains(&light_ratio),
            "light ink drifted from CoreGraphics: our={our_light:.1} cg={cg_light:.1}"
        );
    }
}
