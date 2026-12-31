#![allow(unsafe_code)]

use std::ffi::{
    CStr, c_char, c_int, c_long, c_short, c_uint, c_ulong, c_ushort, c_void,
};
use std::ptr;

use cosmic_text::{
    CacheKey, CacheKeyFlags, FontSystem, Placement, SwashContent, SwashImage,
    fontdb,
};
use rustc_hash::FxHashMap;

use super::empty_mask_image;

type FtError = c_int;
type FtLong = c_long;
type FtUlong = c_ulong;
type FtFixed = c_long;
type FtPos = c_long;
type FtInt = c_int;
type FtUint = c_uint;
type FtShort = c_short;
type FtUshort = c_ushort;

type FtLibrary = *mut c_void;
type FtFace = *mut FtFaceRec;
type FtGlyphSlot = *mut FtGlyphSlotRec;

const FT_LOAD_DEFAULT: i32 = 0x0;
const FT_LOAD_NO_HINTING: i32 = 1 << 1;
const FT_LOAD_TARGET_LIGHT: i32 = (1 & 15) << 16;
const FT_RENDER_MODE_NORMAL: c_uint = 0;
const FT_PIXEL_MODE_MONO: u8 = 1;
const FT_PIXEL_MODE_GRAY: u8 = 2;

/// `tan(14°)` in 16.16 fixed point, matching `cosmic-text`'s `FAKE_ITALIC`.
const FAKE_ITALIC_XY_FIXED: FtFixed = 16_340;

#[repr(C)]
struct FtGeneric {
    data: *mut c_void,
    finalizer: Option<unsafe extern "C" fn(*mut c_void)>,
}

#[repr(C)]
struct FtBBox {
    x_min: FtPos,
    y_min: FtPos,
    x_max: FtPos,
    y_max: FtPos,
}

#[repr(C)]
struct FtVector {
    x: FtPos,
    y: FtPos,
}

#[repr(C)]
struct FtMatrix {
    xx: FtFixed,
    xy: FtFixed,
    yx: FtFixed,
    yy: FtFixed,
}

#[repr(C)]
struct FtGlyphMetrics {
    width: FtPos,
    height: FtPos,
    hori_bearing_x: FtPos,
    hori_bearing_y: FtPos,
    hori_advance: FtPos,
    vert_bearing_x: FtPos,
    vert_bearing_y: FtPos,
    vert_advance: FtPos,
}

#[repr(C)]
struct FtBitmap {
    rows: c_uint,
    width: c_uint,
    pitch: c_int,
    buffer: *mut u8,
    num_grays: c_ushort,
    pixel_mode: u8,
    palette_mode: u8,
    palette: *mut c_void,
}

/// Prefix of FreeType's `FT_FaceRec_` up through `glyph` (ABI-stable across
/// FreeType 2.x).
#[repr(C)]
struct FtFaceRec {
    num_faces: FtLong,
    face_index: FtLong,
    face_flags: FtLong,
    style_flags: FtLong,
    num_glyphs: FtLong,
    family_name: *mut c_char,
    style_name: *mut c_char,
    num_fixed_sizes: FtInt,
    available_sizes: *mut c_void,
    num_charmaps: FtInt,
    charmaps: *mut c_void,
    generic: FtGeneric,
    bbox: FtBBox,
    units_per_em: FtUshort,
    ascender: FtShort,
    descender: FtShort,
    height: FtShort,
    max_advance_width: FtShort,
    max_advance_height: FtShort,
    underline_position: FtShort,
    underline_thickness: FtShort,
    glyph: FtGlyphSlot,
}

/// Prefix of FreeType's `FT_GlyphSlotRec_` up through `bitmap_top` (ABI-stable
/// across FreeType 2.x).
#[repr(C)]
struct FtGlyphSlotRec {
    library: FtLibrary,
    face: FtFace,
    next: FtGlyphSlot,
    glyph_index: FtUint,
    generic: FtGeneric,
    metrics: FtGlyphMetrics,
    linear_hori_advance: FtFixed,
    linear_vert_advance: FtFixed,
    advance: FtVector,
    format: c_uint,
    bitmap: FtBitmap,
    bitmap_left: FtInt,
    bitmap_top: FtInt,
}

struct FreeTypeApi {
    _handle: *mut c_void,
    init_freetype: unsafe extern "C" fn(*mut FtLibrary) -> FtError,
    done_freetype: unsafe extern "C" fn(FtLibrary) -> FtError,
    new_memory_face: unsafe extern "C" fn(
        FtLibrary,
        *const u8,
        FtLong,
        FtLong,
        *mut FtFace,
    ) -> FtError,
    done_face: unsafe extern "C" fn(FtFace) -> FtError,
    set_char_size:
        unsafe extern "C" fn(FtFace, FtPos, FtPos, FtUint, FtUint) -> FtError,
    set_transform: unsafe extern "C" fn(FtFace, *mut FtMatrix, *mut FtVector),
    load_glyph: unsafe extern "C" fn(FtFace, FtUint, i32) -> FtError,
    render_glyph: unsafe extern "C" fn(FtGlyphSlot, c_uint) -> FtError,
    set_var_design_coordinates:
        Option<unsafe extern "C" fn(FtFace, FtUint, *const FtFixed) -> FtError>,
    property_set: Option<
        unsafe extern "C" fn(
            FtLibrary,
            *const c_char,
            *const c_char,
            *const c_void,
        ) -> FtError,
    >,
}

impl FreeTypeApi {
    fn load() -> Option<Self> {
        let candidates: [&CStr; 2] = [c"libfreetype.so.6", c"libfreetype.so"];
        let mut handle = ptr::null_mut();

        for soname in candidates {
            handle = unsafe { libc::dlopen(soname.as_ptr(), libc::RTLD_LAZY) };
            if !handle.is_null() {
                break;
            }
        }

        if handle.is_null() {
            return None;
        }

        unsafe {
            let api = (|| -> Option<Self> {
                Some(Self {
                    _handle: handle,
                    init_freetype: load_sym(handle, c"FT_Init_FreeType")?,
                    done_freetype: load_sym(handle, c"FT_Done_FreeType")?,
                    new_memory_face: load_sym(handle, c"FT_New_Memory_Face")?,
                    done_face: load_sym(handle, c"FT_Done_Face")?,
                    set_char_size: load_sym(handle, c"FT_Set_Char_Size")?,
                    set_transform: load_sym(handle, c"FT_Set_Transform")?,
                    load_glyph: load_sym(handle, c"FT_Load_Glyph")?,
                    render_glyph: load_sym(handle, c"FT_Render_Glyph")?,
                    set_var_design_coordinates: load_sym(
                        handle,
                        c"FT_Set_Var_Design_Coordinates",
                    ),
                    property_set: load_sym(handle, c"FT_Property_Set"),
                })
            })();

            if api.is_none() {
                let _ = libc::dlclose(handle);
            }

            api
        }
    }
}

unsafe fn load_sym<T>(handle: *mut c_void, name: &CStr) -> Option<T> {
    let sym = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if sym.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy(&sym) })
    }
}

struct LoadedFace {
    /// Kept alive for the lifetime of `face` because `FT_New_Memory_Face` does
    /// not copy the font buffer.
    _data: Box<[u8]>,
    face: FtFace,
    last_weight: Option<u16>,
}

/// FreeType glyph rasterizer loaded dynamically from `libfreetype.so.6` so
/// Linux builds need no extra `-dev` headers and fall back to `swash` if absent.
pub(crate) struct FreeTypeRasterizer {
    api: Option<FreeTypeApi>,
    library: FtLibrary,
    faces: FxHashMap<fontdb::ID, Option<LoadedFace>>,
}

impl FreeTypeRasterizer {
    pub(crate) fn new() -> Self {
        let Some(api) = FreeTypeApi::load() else {
            return Self {
                api: None,
                library: ptr::null_mut(),
                faces: FxHashMap::default(),
            };
        };

        let mut library = ptr::null_mut();
        if unsafe { (api.init_freetype)(&mut library) } != 0
            || library.is_null()
        {
            return Self {
                api: None,
                library: ptr::null_mut(),
                faces: FxHashMap::default(),
            };
        }

        // Enable stem darkening on CFF / autofitter modules to match Skia's
        // FreeType backend.
        if let Some(property_set) = api.property_set {
            let no_stem_darkening: u8 = 0;
            for module in [c"cff", c"autofitter"] {
                let _ = unsafe {
                    property_set(
                        library,
                        module.as_ptr(),
                        c"no-stem-darkening".as_ptr(),
                        ptr::from_ref(&no_stem_darkening).cast(),
                    )
                };
            }
        }

        Self {
            api: Some(api),
            library,
            faces: FxHashMap::default(),
        }
    }

    pub(crate) fn rasterize(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<SwashImage> {
        if self.api.is_none() || self.library.is_null() {
            return None;
        }

        self.ensure_face(
            font_system,
            cache_key.font_id,
            cache_key.font_weight.0,
        )?;

        let api = self.api.as_ref()?;
        let loaded = self.faces.get_mut(&cache_key.font_id)?.as_mut()?;

        if loaded.last_weight != Some(cache_key.font_weight.0) {
            if let Some(set_var) = api.set_var_design_coordinates
                && let Some(font) = font_system
                    .get_font(cache_key.font_id, cache_key.font_weight)
            {
                let wght_tag = swash::Tag::from_be_bytes(*b"wght");
                let mut coords = Vec::new();
                let mut has_wght = false;

                for axis in font.as_swash().variations() {
                    let value = if axis.tag() == wght_tag {
                        has_wght = true;
                        f32::from(cache_key.font_weight.0)
                            .clamp(axis.min_value(), axis.max_value())
                    } else {
                        axis.default_value()
                    };
                    coords
                        .push((f64::from(value) * 65536.0).round() as FtFixed);
                }

                if has_wght {
                    let _ = unsafe {
                        set_var(
                            loaded.face,
                            coords.len() as FtUint,
                            coords.as_ptr(),
                        )
                    };
                }
            }
            loaded.last_weight = Some(cache_key.font_weight.0);
        }

        let font_size = f32::from_bits(cache_key.font_size_bits);
        let size_26_6 = (f64::from(font_size) * 64.0).round() as FtPos;
        if size_26_6 <= 0 {
            return None;
        }

        if unsafe { (api.set_char_size)(loaded.face, 0, size_26_6, 72, 72) }
            != 0
        {
            return None;
        }

        let mut delta = FtVector {
            x: (f64::from(cache_key.x_bin.as_float()) * 64.0).round() as FtPos,
            y: (f64::from(cache_key.y_bin.as_float()) * 64.0).round() as FtPos,
        };

        let fake_italic = cache_key.flags.contains(CacheKeyFlags::FAKE_ITALIC);
        let mut matrix = FtMatrix {
            xx: 0x10000,
            xy: if fake_italic { FAKE_ITALIC_XY_FIXED } else { 0 },
            yx: 0,
            yy: 0x10000,
        };

        unsafe {
            (api.set_transform)(
                loaded.face,
                if fake_italic {
                    &mut matrix
                } else {
                    ptr::null_mut()
                },
                &mut delta,
            );
        }

        let load_flags =
            if cache_key.flags.contains(CacheKeyFlags::DISABLE_HINTING) {
                FT_LOAD_NO_HINTING
            } else {
                FT_LOAD_DEFAULT | FT_LOAD_TARGET_LIGHT
            };

        if unsafe {
            (api.load_glyph)(
                loaded.face,
                FtUint::from(cache_key.glyph_id),
                load_flags,
            )
        } != 0
        {
            return None;
        }

        let slot = unsafe { (*loaded.face).glyph };
        if slot.is_null() {
            return None;
        }

        if unsafe { (api.render_glyph)(slot, FT_RENDER_MODE_NORMAL) } != 0 {
            return None;
        }

        let bitmap = unsafe { &(*slot).bitmap };
        let width = bitmap.width as usize;
        let height = bitmap.rows as usize;

        if width == 0 || height == 0 {
            return Some(empty_mask_image());
        }

        if bitmap.buffer.is_null() {
            return None;
        }

        let pitch = bitmap.pitch;
        let mut data = Vec::with_capacity(width * height);

        match bitmap.pixel_mode {
            FT_PIXEL_MODE_GRAY => {
                for y in 0..height {
                    let row_offset = if pitch >= 0 {
                        y * (pitch as usize)
                    } else {
                        (height - 1 - y) * ((-pitch) as usize)
                    };
                    let row = unsafe {
                        std::slice::from_raw_parts(
                            bitmap.buffer.add(row_offset),
                            width,
                        )
                    };
                    data.extend_from_slice(row);
                }
            }
            FT_PIXEL_MODE_MONO => {
                for y in 0..height {
                    let row_offset = if pitch >= 0 {
                        y * (pitch as usize)
                    } else {
                        (height - 1 - y) * ((-pitch) as usize)
                    };
                    let row = unsafe {
                        std::slice::from_raw_parts(
                            bitmap.buffer.add(row_offset),
                            width.div_ceil(8),
                        )
                    };
                    for x in 0..width {
                        let bit = (row[x / 8] >> (7 - (x % 8))) & 1;
                        data.push(if bit != 0 { 255 } else { 0 });
                    }
                }
            }
            _ => return None,
        }

        let mut image = SwashImage::new();
        image.content = SwashContent::Mask;
        image.placement = Placement {
            left: unsafe { (*slot).bitmap_left },
            top: unsafe { (*slot).bitmap_top },
            width: bitmap.width,
            height: bitmap.rows,
        };
        image.data = data;
        Some(image)
    }

    fn ensure_face(
        &mut self,
        font_system: &mut FontSystem,
        font_id: fontdb::ID,
        weight: u16,
    ) -> Option<()> {
        if self.faces.contains_key(&font_id) {
            return self.faces.get(&font_id)?.as_ref().map(|_| ());
        }

        let api = self.api.as_ref()?;
        let face_index = font_system.db().face(font_id)?.index;
        let font = font_system.get_font(font_id, fontdb::Weight(weight))?;

        let data: Box<[u8]> = font.data().to_vec().into_boxed_slice();
        let len = FtLong::try_from(data.len()).ok()?;
        let face_index = FtLong::try_from(face_index).ok()?;
        let mut face = ptr::null_mut();

        let status = unsafe {
            (api.new_memory_face)(
                self.library,
                data.as_ptr(),
                len,
                face_index,
                &mut face,
            )
        };

        let loaded = if status == 0 && !face.is_null() {
            Some(LoadedFace {
                _data: data,
                face,
                last_weight: None,
            })
        } else {
            None
        };

        let ok = loaded.is_some();
        let _ = self.faces.insert(font_id, loaded);
        ok.then_some(())
    }
}

impl Drop for FreeTypeRasterizer {
    fn drop(&mut self) {
        if let Some(api) = &self.api {
            for loaded in self.faces.values().flatten() {
                let _ = unsafe { (api.done_face)(loaded.face) };
            }
            self.faces.clear();

            if !self.library.is_null() {
                let _ = unsafe { (api.done_freetype)(self.library) };
                self.library = ptr::null_mut();
            }

            let _ = unsafe { libc::dlclose(api._handle) };
        }
    }
}
