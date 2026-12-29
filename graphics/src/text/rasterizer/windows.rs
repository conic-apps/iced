#![allow(unsafe_code)]

use std::mem::ManuallyDrop;
use std::ptr;

use cosmic_text::{
    CacheKey, CacheKeyFlags, FontSystem, Placement, SwashContent, SwashImage,
    fontdb,
};
use rustc_hash::FxHashMap;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG_WEIGHT,
    DWRITE_FONT_AXIS_VALUE, DWRITE_FONT_SIMULATIONS_NONE, DWRITE_GLYPH_OFFSET,
    DWRITE_GLYPH_RUN, DWRITE_GRID_FIT_MODE_DEFAULT,
    DWRITE_GRID_FIT_MODE_DISABLED, DWRITE_MATRIX,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1,
    DWriteCreateFactory, IDWriteFactory6, IDWriteFontFace, IDWriteFontFile,
    IDWriteInMemoryFontFileLoader,
};
use windows::core::Interface;

use super::{empty_mask_image, variable_weight};

/// `-tan(14°)` for DirectWrite's Y-down coordinate space, matching
/// `cosmic-text`'s `FAKE_ITALIC` slant.
const FAKE_ITALIC_SLANT: f32 = -0.249_328;

/// Maximum glyph bitmap dimension we will rasterize in DirectWrite; larger
/// glyphs fall back to `swash`.
const MAX_GLYPH_EXTENT: usize = 2048;

struct LoadedFontFile {
    /// Kept alive for the lifetime of `font_file` because
    /// `CreateInMemoryFontFileReference` borrows the memory pointer directly.
    _data: Box<[u8]>,
    font_file: IDWriteFontFile,
    face_index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FaceKey {
    font_id: fontdb::ID,
    weight: u16,
}

/// DirectWrite glyph rasterizer matching Skia's Windows backend.
pub(crate) struct DirectWriteRasterizer {
    factory: Option<IDWriteFactory6>,
    loader: Option<IDWriteInMemoryFontFileLoader>,
    files: FxHashMap<fontdb::ID, Option<LoadedFontFile>>,
    faces: FxHashMap<FaceKey, Option<IDWriteFontFace>>,
}

impl DirectWriteRasterizer {
    pub(crate) fn new() -> Self {
        let (factory, loader) = init_directwrite();

        Self {
            factory,
            loader,
            files: FxHashMap::default(),
            faces: FxHashMap::default(),
        }
    }

    pub(crate) fn rasterize(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<SwashImage> {
        let factory = self.factory.as_ref()?.clone();
        let font_face = self.get_or_create_face(
            font_system,
            cache_key.font_id,
            cache_key.font_weight.0,
        )?;

        let font_size = f32::from_bits(cache_key.font_size_bits);
        let glyph_id = cache_key.glyph_id;
        let advance = 0.0_f32;
        let offset = DWRITE_GLYPH_OFFSET {
            advanceOffset: 0.0,
            ascenderOffset: 0.0,
        };

        let glyph_run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(font_face)),
            fontEmSize: font_size,
            glyphCount: 1,
            glyphIndices: &glyph_id,
            glyphAdvances: &advance,
            glyphOffsets: &offset,
            isSideways: false.into(),
            bidiLevel: 0,
        };

        let fake_italic = cache_key.flags.contains(CacheKeyFlags::FAKE_ITALIC);
        let matrix = DWRITE_MATRIX {
            m11: 1.0,
            m12: 0.0,
            m21: if fake_italic { FAKE_ITALIC_SLANT } else { 0.0 },
            m22: 1.0,
            dx: 0.0,
            dy: 0.0,
        };
        let transform = fake_italic.then_some(ptr::from_ref(&matrix));

        let grid_fit =
            if cache_key.flags.contains(CacheKeyFlags::DISABLE_HINTING) {
                DWRITE_GRID_FIT_MODE_DISABLED
            } else {
                DWRITE_GRID_FIT_MODE_DEFAULT
            };

        let analysis = unsafe {
            factory.CreateGlyphRunAnalysis(
                &glyph_run,
                transform,
                DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                grid_fit,
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                cache_key.x_bin.as_float(),
                cache_key.y_bin.as_float(),
            )
        };

        // Release the `ManuallyDrop` font face reference unconditionally.
        let mut glyph_run = glyph_run;
        unsafe {
            ManuallyDrop::drop(&mut glyph_run.fontFace);
        }

        let analysis = analysis.ok()?;
        // Despite the legacy name, `DWRITE_TEXTURE_ALIASED_1x1` is the 1-bpp
        // texture type DirectWrite uses for `DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE`
        // (producing full 8-bit antialiased coverage); querying
        // `DWRITE_TEXTURE_CLEARTYPE_3x1` on a grayscale analysis returns an
        // empty rect.
        let bounds = unsafe {
            analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1)
        }
        .ok()?;

        // DirectWrite can succeed with `i32::MIN` sentinel bounds for
        // out-of-range glyph sizes; fall back to `swash` rather than caching
        // them as empty whitespace.
        if bounds.left == i32::MIN
            || bounds.top == i32::MIN
            || bounds.right == i32::MIN
            || bounds.bottom == i32::MIN
        {
            return None;
        }

        let width =
            usize::try_from(bounds.right.checked_sub(bounds.left)?).ok()?;
        let height =
            usize::try_from(bounds.bottom.checked_sub(bounds.top)?).ok()?;

        if width == 0 || height == 0 {
            return Some(empty_mask_image());
        }

        if width > MAX_GLYPH_EXTENT || height > MAX_GLYPH_EXTENT {
            return None;
        }

        let mut data = vec![0u8; width.checked_mul(height)?];

        unsafe {
            analysis.CreateAlphaTexture(
                DWRITE_TEXTURE_ALIASED_1x1,
                &bounds,
                &mut data,
            )
        }
        .ok()?;

        let mut image = SwashImage::new();
        image.content = SwashContent::Mask;
        image.placement = Placement {
            left: bounds.left,
            // DirectWrite bounds are Y-down relative to the baseline; `top` in
            // `Placement` is distance above the baseline (Y-up).
            top: -bounds.top,
            width: width as u32,
            height: height as u32,
        };
        image.data = data;
        Some(image)
    }

    fn get_or_create_face(
        &mut self,
        font_system: &mut FontSystem,
        font_id: fontdb::ID,
        weight: u16,
    ) -> Option<IDWriteFontFace> {
        let key = FaceKey { font_id, weight };
        if let Some(cached) = self.faces.get(&key) {
            return cached.clone();
        }

        let factory = self.factory.as_ref()?.clone();
        let (font_file, face_index) =
            self.get_or_load_file(font_system, font_id, weight)?;

        let axis_values = font_system
            .get_font(font_id, fontdb::Weight(weight))
            .and_then(|font| variable_weight(&font, weight))
            .map(|value| {
                [DWRITE_FONT_AXIS_VALUE {
                    axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                    value,
                }]
            });

        let axes: &[DWRITE_FONT_AXIS_VALUE] = match &axis_values {
            Some(values) => values.as_slice(),
            None => &[],
        };

        let face = unsafe {
            factory
                .CreateFontFaceReference(
                    &font_file,
                    face_index,
                    DWRITE_FONT_SIMULATIONS_NONE,
                    axes,
                )
                .and_then(|reference| reference.CreateFontFace())
                .and_then(|face5| face5.cast::<IDWriteFontFace>())
                .ok()
        };

        let _ = self.faces.insert(key, face.clone());
        face
    }

    fn get_or_load_file(
        &mut self,
        font_system: &mut FontSystem,
        font_id: fontdb::ID,
        weight: u16,
    ) -> Option<(IDWriteFontFile, u32)> {
        if let Some(cached) = self.files.get(&font_id) {
            return cached
                .as_ref()
                .map(|entry| (entry.font_file.clone(), entry.face_index));
        }

        let factory = self.factory.as_ref()?.clone();
        let loader = self.loader.as_ref()?.clone();
        let face_index = font_system.db().face(font_id)?.index;
        let font = font_system.get_font(font_id, fontdb::Weight(weight))?;

        let data: Box<[u8]> = font.data().to_vec().into_boxed_slice();
        let len = u32::try_from(data.len()).ok()?;

        let font_file = unsafe {
            loader
                .CreateInMemoryFontFileReference(
                    &factory,
                    data.as_ptr().cast(),
                    len,
                    None,
                )
                .ok()
        };

        let loaded = font_file.map(|font_file| LoadedFontFile {
            _data: data,
            font_file,
            face_index,
        });

        let result = loaded
            .as_ref()
            .map(|entry| (entry.font_file.clone(), entry.face_index));
        let _ = self.files.insert(font_id, loaded);
        result
    }
}

impl Drop for DirectWriteRasterizer {
    fn drop(&mut self) {
        self.faces.clear();
        self.files.clear();

        if let (Some(factory), Some(loader)) =
            (self.factory.as_ref(), self.loader.as_ref())
        {
            let _ = unsafe { factory.UnregisterFontFileLoader(loader) };
        }
    }
}

fn init_directwrite() -> (
    Option<IDWriteFactory6>,
    Option<IDWriteInMemoryFontFileLoader>,
) {
    let Ok(factory) = (unsafe {
        DWriteCreateFactory::<IDWriteFactory6>(DWRITE_FACTORY_TYPE_SHARED)
    }) else {
        return (None, None);
    };

    let Ok(loader) = (unsafe { factory.CreateInMemoryFontFileLoader() }) else {
        return (None, None);
    };

    if unsafe { factory.RegisterFontFileLoader(&loader) }.is_err() {
        return (None, None);
    }

    (Some(factory), Some(loader))
}
