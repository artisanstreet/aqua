pub mod canvas;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeBitmap {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeGlyph {
    Gray(NativeBitmap),
    SubpixelRgb(NativeBitmap),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorTextParams {
    pub gamma: f32,
    pub enhanced_contrast: f32,
    pub grayscale_enhanced_contrast: f32,
    pub clear_type_level: f32,
    pub subpixel_rgb: bool,
    pub subpixel_bgr: bool,
}

impl Default for MonitorTextParams {
    fn default() -> Self {
        Self {
            gamma: 1.8,
            enhanced_contrast: 0.5,
            grayscale_enhanced_contrast: 1.0,
            clear_type_level: 1.0,
            subpixel_rgb: false,
            subpixel_bgr: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextBlend {
    Corrected(MonitorTextParams),
    InkMatched,
    Exact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubpixelLayout {
    Rgb,
    Bgr,
    VerticalRgb,
    VerticalBgr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Smoothing {
    Aliased,
    Grayscale,
    Subpixel(SubpixelLayout),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hinting {
    None,
    Slight,
    Medium,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LcdFilter {
    None,
    Default,
    Light,
    Legacy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSettings {
    pub smoothing: Smoothing,
    pub hinting: Hinting,
    pub lcd_filter: LcdFilter,
}

impl Default for TextSettings {
    fn default() -> Self {
        Self {
            smoothing: Smoothing::Grayscale,
            hinting: Hinting::Slight,
            lcd_filter: LcdFilter::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopText {
    pub smoothing: Option<Smoothing>,
    pub hinting: Option<Hinting>,
}

impl TextSettings {
    pub fn on_desktop(self, desktop: DesktopText) -> Self {
        Self {
            smoothing: desktop.smoothing.unwrap_or(self.smoothing),
            hinting: desktop.hinting.unwrap_or(self.hinting),
            lcd_filter: self.lcd_filter,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Ink {
    #[default]
    Any,
    Band(u8),
}

impl Ink {
    pub fn variant(self) -> u8 {
        match self {
            Self::Any => 0,
            Self::Band(band) => band + 1,
        }
    }

    pub fn from_variant(variant: u8) -> Self {
        match variant {
            0 => Self::Any,
            band => Self::Band(band - 1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Variation {
    pub tag: [u8; 4],
    pub value: f32,
}

#[derive(Clone, Copy)]
pub struct NativeRasterRequest<'a> {
    pub face: &'a crate::FaceBytes,
    pub glyph_id: u16,
    pub size_px: f32,
    pub subpixel_x: f32,
    pub prefer_subpixel: bool,
    pub ink: Ink,
    pub variations: &'a [Variation],
}

#[cfg(windows)]
mod platform {
    use std::collections::HashMap;
    use std::mem::ManuallyDrop;

    use windows::core::{IUnknown, Interface};
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::DirectWrite::*;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};

    use super::{
        Ink, MonitorTextParams, NativeBitmap, NativeGlyph, NativeRasterRequest, TextBlend,
        Variation,
    };

    type VariedKey = ((usize, u32), Vec<([u8; 4], u32)>);

    pub struct Impl {
        factory: IDWriteFactory5,
        loader: IDWriteInMemoryFontFileLoader,
        faces: HashMap<(usize, u32), (IDWriteFontFace, IDWriteFontFile, crate::FaceBytes)>,
        varied: HashMap<VariedKey, IDWriteFontFace>,
        params: MonitorTextParams,
    }

    impl Impl {
        pub fn new() -> Option<Self> {
            unsafe {
                let factory: IDWriteFactory5 =
                    DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
                let loader = factory.CreateInMemoryFontFileLoader().ok()?;
                factory.RegisterFontFileLoader(&loader).ok()?;
                let params = query_monitor_params(&factory, None).unwrap_or_default();
                Some(Self {
                    factory,
                    loader,
                    faces: HashMap::new(),
                    varied: HashMap::new(),
                    params,
                })
            }
        }

        pub fn blend(&self) -> TextBlend {
            TextBlend::Corrected(self.params)
        }

        pub fn follow_desktop(&mut self, _desktop: super::DesktopText) -> bool {
            false
        }

        pub fn ink(&self, _luminance: f32) -> Ink {
            Ink::Any
        }

        pub fn refresh_window(&mut self, hwnd: isize) -> bool {
            let Some(params) = (unsafe { query_monitor_params(&self.factory, Some(hwnd)) }) else {
                return false;
            };
            let changed = params != self.params;
            self.params = params;
            changed
        }

        fn face(&mut self, bytes: &crate::FaceBytes) -> Option<IDWriteFontFace> {
            let data = bytes.bytes();
            let face_index = bytes.index();
            let key = (data.as_ptr() as usize, face_index);
            if let Some((face, _, _)) = self.faces.get(&key) {
                return Some(face.clone());
            }
            unsafe {
                let file = self
                    .loader
                    .CreateInMemoryFontFileReference(
                        &self.factory,
                        data.as_ptr().cast(),
                        u32::try_from(data.len()).ok()?,
                        None::<&IUnknown>,
                    )
                    .ok()?;
                let mut supported = Default::default();
                let mut file_type = Default::default();
                let mut face_type = Default::default();
                let mut count = 0;
                file.Analyze(
                    &mut supported,
                    &mut file_type,
                    Some(&mut face_type),
                    &mut count,
                )
                .ok()?;
                if !supported.as_bool() || face_index >= count {
                    return None;
                }
                let face = self
                    .factory
                    .CreateFontFace(
                        face_type,
                        &[Some(file.clone())],
                        face_index,
                        DWRITE_FONT_SIMULATIONS_NONE,
                    )
                    .ok()?;
                self.faces.insert(key, (face.clone(), file, bytes.clone()));
                Some(face)
            }
        }

        fn varied_face(
            &mut self,
            bytes: &crate::FaceBytes,
            variations: &[Variation],
        ) -> Option<IDWriteFontFace> {
            let base = self.face(bytes)?;
            let face_key = (bytes.bytes().as_ptr() as usize, bytes.index());
            let key = match variations {
                [] => return Some(base),
                variations => (
                    face_key,
                    variations
                        .iter()
                        .map(|variation| (variation.tag, variation.value.to_bits()))
                        .collect(),
                ),
            };
            if let Some(face) = self.varied.get(&key) {
                return Some(face.clone());
            }
            let (_, file, _) = self.faces.get(&face_key)?;
            let axes: Vec<DWRITE_FONT_AXIS_VALUE> = variations
                .iter()
                .map(|variation| DWRITE_FONT_AXIS_VALUE {
                    axisTag: DWRITE_FONT_AXIS_TAG(u32::from_le_bytes(variation.tag)),
                    value: variation.value,
                })
                .collect();
            let face: IDWriteFontFace = unsafe {
                let factory: IDWriteFactory6 = self.factory.cast().ok()?;
                let resource = factory.CreateFontResource(file, bytes.index()).ok()?;
                resource
                    .CreateFontFace(DWRITE_FONT_SIMULATIONS_NONE, &axes)
                    .ok()?
                    .cast()
                    .ok()?
            };
            self.varied.insert(key, face.clone());
            Some(face)
        }

        pub fn rasterize(&mut self, req: &NativeRasterRequest<'_>) -> Option<NativeGlyph> {
            let face = self.varied_face(req.face, req.variations)?;
            let use_subpixel = req.prefer_subpixel
                && self.params.subpixel_rgb
                && self.params.clear_type_level > 0.0;
            let aa_mode = if use_subpixel {
                DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE
            } else {
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE
            };
            let texture_type = if use_subpixel {
                DWRITE_TEXTURE_CLEARTYPE_3x1
            } else {
                DWRITE_TEXTURE_ALIASED_1x1
            };
            let glyph_id = req.glyph_id;
            let advance = req.size_px;
            unsafe {
                let mut run = DWRITE_GLYPH_RUN {
                    fontFace: ManuallyDrop::new(Some(face)),
                    fontEmSize: req.size_px,
                    glyphCount: 1,
                    glyphIndices: &glyph_id,
                    glyphAdvances: &advance,
                    ..Default::default()
                };
                let analysis = self.factory.CreateGlyphRunAnalysis(
                    &run,
                    None,
                    DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
                    DWRITE_MEASURING_MODE_NATURAL,
                    DWRITE_GRID_FIT_MODE_ENABLED,
                    aa_mode,
                    req.subpixel_x,
                    0.0,
                );
                ManuallyDrop::drop(&mut run.fontFace);
                let analysis = analysis.ok()?;
                let bounds = analysis.GetAlphaTextureBounds(texture_type).ok()?;
                let width = u32::try_from((bounds.right - bounds.left).max(0)).ok()?;
                let height = u32::try_from((bounds.bottom - bounds.top).max(0)).ok()?;
                if width == 0 || height == 0 {
                    return None;
                }
                let bpp = if use_subpixel { 3usize } else { 1usize };
                let mut data = vec![0u8; width as usize * height as usize * bpp];
                analysis
                    .CreateAlphaTexture(texture_type, &bounds, &mut data)
                    .ok()?;
                if use_subpixel {
                    let level = self.params.clear_type_level.clamp(0.0, 1.0);
                    for rgb in data.as_chunks_mut::<3>().0 {
                        if self.params.subpixel_bgr {
                            rgb.swap(0, 2);
                        }
                        if level < 1.0 {
                            let gray =
                                (f32::from(rgb[0]) + f32::from(rgb[1]) + f32::from(rgb[2])) / 3.0;
                            for channel in rgb {
                                *channel =
                                    (gray + (f32::from(*channel) - gray) * level).round() as u8;
                            }
                        }
                    }
                }
                let bitmap = NativeBitmap {
                    left: bounds.left,
                    top: -bounds.top,
                    width,
                    height,
                    data,
                };
                Some(if use_subpixel {
                    NativeGlyph::SubpixelRgb(bitmap)
                } else {
                    NativeGlyph::Gray(bitmap)
                })
            }
        }
    }

    impl Drop for Impl {
        fn drop(&mut self) {
            self.varied.clear();
            self.faces.clear();
            unsafe {
                let _ = self.factory.UnregisterFontFileLoader(&self.loader);
            }
        }
    }

    unsafe fn query_monitor_params(
        factory: &IDWriteFactory5,
        window: Option<isize>,
    ) -> Option<MonitorTextParams> {
        unsafe {
            let hmonitor = match window {
                Some(hwnd) => windows::Win32::Graphics::Gdi::MonitorFromWindow(
                    windows::Win32::Foundation::HWND(hwnd as *mut _),
                    windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
                ),
                None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
            };
            let raw = factory.CreateMonitorRenderingParams(hmonitor).ok()?;
            let params: IDWriteRenderingParams1 = raw.cast().ok()?;
            let geometry = params.GetPixelGeometry();
            Some(MonitorTextParams {
                gamma: params.GetGamma(),
                enhanced_contrast: params.GetEnhancedContrast(),
                grayscale_enhanced_contrast: params.GetGrayscaleEnhancedContrast(),
                clear_type_level: params.GetClearTypeLevel(),
                subpixel_rgb: geometry != DWRITE_PIXEL_GEOMETRY_FLAT,
                subpixel_bgr: geometry == DWRITE_PIXEL_GEOMETRY_BGR,
            })
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::collections::HashMap;
    use std::ffi::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};

    use libloading::{Library, Symbol};

    use super::{
        DesktopText, Hinting, Ink, LcdFilter, NativeBitmap, NativeGlyph, NativeRasterRequest,
        Smoothing, SubpixelLayout, TextBlend, TextSettings, Variation,
    };

    type FtError = c_int;
    type FtLibrary = *mut c_void;
    type FtFace = *mut c_void;

    const FT_LOAD_DEFAULT: i32 = 0;
    const FT_LOAD_NO_HINTING: i32 = 1 << 1;
    const FT_LOAD_TARGET_LIGHT: i32 = 1 << 16;
    const FT_LOAD_TARGET_MONO: i32 = 2 << 16;
    const FT_LOAD_TARGET_LCD: i32 = 3 << 16;
    const FT_RENDER_MODE_NORMAL: u32 = 0;
    const FT_RENDER_MODE_MONO: u32 = 2;
    const FT_RENDER_MODE_LCD: u32 = 3;
    const FT_PIXEL_MODE_MONO: c_uchar = 1;
    const FT_PIXEL_MODE_GRAY: c_uchar = 2;
    const FT_PIXEL_MODE_LCD: c_uchar = 5;
    const FT_ERR_UNIMPLEMENTED_FEATURE: FtError = 7;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Channels {
        Rgb,
        Bgr,
    }

    struct Mode {
        load: i32,
        render: u32,
        channels: Channels,
    }

    fn hinted(hinting: Hinting, strong: i32) -> i32 {
        match hinting {
            Hinting::None => FT_LOAD_NO_HINTING,
            Hinting::Slight => FT_LOAD_TARGET_LIGHT,
            Hinting::Medium | Hinting::Full => strong,
        }
    }

    fn mode(settings: TextSettings, prefer_subpixel: bool) -> Mode {
        let smoothing = match (settings.smoothing, prefer_subpixel) {
            (Smoothing::Subpixel(_), false)
            | (
                Smoothing::Subpixel(SubpixelLayout::VerticalRgb | SubpixelLayout::VerticalBgr),
                true,
            ) => Smoothing::Grayscale,
            (smoothing, _) => smoothing,
        };
        match smoothing {
            Smoothing::Aliased => Mode {
                load: match settings.hinting {
                    Hinting::None => FT_LOAD_NO_HINTING | FT_LOAD_TARGET_MONO,
                    Hinting::Slight | Hinting::Medium | Hinting::Full => FT_LOAD_TARGET_MONO,
                },
                render: FT_RENDER_MODE_MONO,
                channels: Channels::Rgb,
            },
            Smoothing::Grayscale => Mode {
                load: FT_LOAD_DEFAULT | hinted(settings.hinting, FT_LOAD_DEFAULT),
                render: FT_RENDER_MODE_NORMAL,
                channels: Channels::Rgb,
            },
            Smoothing::Subpixel(layout) => Mode {
                load: FT_LOAD_DEFAULT | hinted(settings.hinting, FT_LOAD_TARGET_LCD),
                render: FT_RENDER_MODE_LCD,
                channels: match layout {
                    SubpixelLayout::Bgr | SubpixelLayout::VerticalBgr => Channels::Bgr,
                    SubpixelLayout::Rgb | SubpixelLayout::VerticalRgb => Channels::Rgb,
                },
            },
        }
    }

    fn lcd_filter(filter: LcdFilter) -> c_int {
        match filter {
            LcdFilter::None => 0,
            LcdFilter::Default => 1,
            LcdFilter::Light => 2,
            LcdFilter::Legacy => 16,
        }
    }

    #[repr(C)]
    struct FtBitmap {
        rows: c_uint,
        width: c_uint,
        pitch: c_int,
        buffer: *const c_uchar,
        num_grays: u16,
        pixel_mode: c_uchar,
        palette_mode: c_uchar,
        palette: *mut c_void,
    }

    #[repr(C)]
    struct FtGlyphMetrics {
        width: c_long,
        height: c_long,
        hori_bearing_x: c_long,
        hori_bearing_y: c_long,
        hori_advance: c_long,
        vert_bearing_x: c_long,
        vert_bearing_y: c_long,
        vert_advance: c_long,
    }

    #[repr(C)]
    struct FtVector {
        x: c_long,
        y: c_long,
    }

    #[repr(C)]
    struct FtGlyphSlotRec {
        library: FtLibrary,
        face: FtFace,
        next: *mut FtGlyphSlotRec,
        glyph_index: c_uint,
        generic_data: *mut c_void,
        generic_finalizer: *mut c_void,
        metrics: FtGlyphMetrics,
        linear_hori_advance: c_long,
        linear_vert_advance: c_long,
        advance: FtVector,
        format: u32,
        bitmap: FtBitmap,
        bitmap_left: c_int,
        bitmap_top: c_int,
    }

    #[repr(C)]
    struct FtFaceRecPrefix {
        num_faces: c_long,
        face_index: c_long,
        face_flags: c_long,
        style_flags: c_long,
        num_glyphs: c_long,
        family_name: *mut c_char,
        style_name: *mut c_char,
        num_fixed_sizes: c_int,
        available_sizes: *mut c_void,
        num_charmaps: c_int,
        charmaps: *mut c_void,
        generic_data: *mut c_void,
        generic_finalizer: *mut c_void,
        bbox: [c_long; 4],
        units_per_em: u16,
        ascender: i16,
        descender: i16,
        height: i16,
        max_advance_width: i16,
        max_advance_height: i16,
        underline_position: i16,
        underline_thickness: i16,
        glyph: *mut FtGlyphSlotRec,
    }

    #[repr(C)]
    struct FtVarAxis {
        name: *const c_char,
        minimum: c_long,
        default: c_long,
        maximum: c_long,
        tag: c_ulong,
        strid: c_uint,
    }

    #[repr(C)]
    struct FtMmVar {
        num_axis: c_uint,
        num_designs: c_uint,
        num_namedstyles: c_uint,
        axis: *const FtVarAxis,
        namedstyle: *const c_void,
    }

    struct FtApi {
        _lib: Library,
        init: unsafe extern "C" fn(*mut FtLibrary) -> FtError,
        done: unsafe extern "C" fn(FtLibrary) -> FtError,
        new_memory_face:
            unsafe extern "C" fn(FtLibrary, *const u8, c_long, c_long, *mut FtFace) -> FtError,
        done_face: unsafe extern "C" fn(FtFace) -> FtError,
        set_char_size: unsafe extern "C" fn(FtFace, c_long, c_long, c_uint, c_uint) -> FtError,
        set_transform: unsafe extern "C" fn(FtFace, *const c_void, *const FtVector),
        load_glyph: unsafe extern "C" fn(FtFace, c_uint, i32) -> FtError,
        render_glyph: unsafe extern "C" fn(*mut FtGlyphSlotRec, u32) -> FtError,
        get_mm_var: unsafe extern "C" fn(FtFace, *mut *mut FtMmVar) -> FtError,
        done_mm_var: unsafe extern "C" fn(FtLibrary, *mut FtMmVar) -> FtError,
        set_var_design_coordinates: unsafe extern "C" fn(FtFace, c_uint, *const c_long) -> FtError,
        set_lcd_filter: unsafe extern "C" fn(FtLibrary, c_int) -> FtError,
    }

    impl FtApi {
        fn load() -> Option<Self> {
            unsafe {
                let lib = Library::new("libfreetype.so.6").ok()?;
                let init: Symbol<unsafe extern "C" fn(*mut FtLibrary) -> FtError> =
                    lib.get(b"FT_Init_FreeType\0").ok()?;
                let done: Symbol<unsafe extern "C" fn(FtLibrary) -> FtError> =
                    lib.get(b"FT_Done_FreeType\0").ok()?;
                let new_memory_face: Symbol<
                    unsafe extern "C" fn(
                        FtLibrary,
                        *const u8,
                        c_long,
                        c_long,
                        *mut FtFace,
                    ) -> FtError,
                > = lib.get(b"FT_New_Memory_Face\0").ok()?;
                let done_face: Symbol<unsafe extern "C" fn(FtFace) -> FtError> =
                    lib.get(b"FT_Done_Face\0").ok()?;
                let set_char_size: Symbol<
                    unsafe extern "C" fn(FtFace, c_long, c_long, c_uint, c_uint) -> FtError,
                > = lib.get(b"FT_Set_Char_Size\0").ok()?;
                let load_glyph: Symbol<unsafe extern "C" fn(FtFace, c_uint, i32) -> FtError> =
                    lib.get(b"FT_Load_Glyph\0").ok()?;
                let render_glyph: Symbol<
                    unsafe extern "C" fn(*mut FtGlyphSlotRec, u32) -> FtError,
                > = lib.get(b"FT_Render_Glyph\0").ok()?;
                let (
                    init,
                    done,
                    new_memory_face,
                    done_face,
                    set_char_size,
                    load_glyph,
                    render_glyph,
                ) = (
                    *init,
                    *done,
                    *new_memory_face,
                    *done_face,
                    *set_char_size,
                    *load_glyph,
                    *render_glyph,
                );
                let set_transform = *lib.get(b"FT_Set_Transform\0").ok()?;
                let get_mm_var = *lib.get(b"FT_Get_MM_Var\0").ok()?;
                let done_mm_var = *lib.get(b"FT_Done_MM_Var\0").ok()?;
                let set_var_design_coordinates =
                    *lib.get(b"FT_Set_Var_Design_Coordinates\0").ok()?;
                let set_lcd_filter = *lib.get(b"FT_Library_SetLcdFilter\0").ok()?;
                Some(Self {
                    set_lcd_filter,
                    set_transform,
                    get_mm_var,
                    done_mm_var,
                    set_var_design_coordinates,
                    _lib: lib,
                    init,
                    done,
                    new_memory_face,
                    done_face,
                    set_char_size,
                    load_glyph,
                    render_glyph,
                })
            }
        }
    }

    struct LoadedFace {
        face: FtFace,
        axes: Vec<([u8; 4], c_long)>,
        _owner: crate::FaceBytes,
    }

    unsafe fn decode_bitmap(
        bmp: &FtBitmap,
        left: i32,
        top: i32,
        channels: Channels,
    ) -> Option<NativeGlyph> {
        if bmp.buffer.is_null() || bmp.rows == 0 || bmp.width == 0 {
            return None;
        }
        let rows = usize::try_from(bmp.rows).ok()?;
        let width = usize::try_from(bmp.width).ok()?;
        let row_bytes = match bmp.pixel_mode {
            FT_PIXEL_MODE_MONO => width.div_ceil(8),
            FT_PIXEL_MODE_GRAY => width,
            FT_PIXEL_MODE_LCD if bmp.width.is_multiple_of(3) => width,
            _ => return None,
        };
        let abs_pitch = usize::try_from(bmp.pitch.unsigned_abs()).ok()?;
        if row_bytes == 0 || row_bytes > abs_pitch {
            return None;
        }
        let total_bytes = rows.checked_mul(abs_pitch)?;
        if total_bytes > isize::MAX as usize {
            return None;
        }
        let mut raw = Vec::with_capacity(rows);
        for y in 0..rows {
            let src_row = if bmp.pitch < 0 { rows - 1 - y } else { y };
            let offset = src_row.checked_mul(abs_pitch)?;
            let row = unsafe { std::slice::from_raw_parts(bmp.buffer.add(offset), row_bytes) };
            raw.push(row);
        }
        let bitmap = |width: u32, data: Vec<u8>| NativeBitmap {
            left,
            top,
            width,
            height: bmp.rows,
            data,
        };
        match bmp.pixel_mode {
            FT_PIXEL_MODE_MONO => Some(NativeGlyph::Gray(bitmap(
                bmp.width,
                raw.iter()
                    .flat_map(|row| {
                        (0..width).map(move |x| match row[x / 8] & (0x80 >> (x % 8)) {
                            0 => 0,
                            _ => 255,
                        })
                    })
                    .collect(),
            ))),
            FT_PIXEL_MODE_GRAY => Some(NativeGlyph::Gray(bitmap(bmp.width, raw.concat()))),
            FT_PIXEL_MODE_LCD => {
                let mut data: Vec<u8> = raw.concat();
                if channels == Channels::Bgr {
                    data.as_chunks_mut::<3>()
                        .0
                        .iter_mut()
                        .for_each(|pixel| pixel.swap(0, 2));
                }
                Some(NativeGlyph::SubpixelRgb(bitmap(bmp.width / 3, data)))
            }
            _ => None,
        }
    }

    pub struct Impl {
        api: FtApi,
        library: FtLibrary,
        faces: HashMap<(usize, u32), LoadedFace>,
        configured: TextSettings,
        settings: TextSettings,
    }

    impl Impl {
        pub fn new() -> Option<Self> {
            let api = FtApi::load()?;
            let mut library: FtLibrary = std::ptr::null_mut();
            if unsafe { (api.init)(&mut library) } != 0 || library.is_null() {
                return None;
            }
            let configured = crate::fontconfig::text_settings().unwrap_or_else(|error| {
                eprintln!("aqua: text settings fall back to defaults: {error}");
                TextSettings::default()
            });
            let rasterizer = Self {
                api,
                library,
                faces: HashMap::new(),
                configured,
                settings: configured,
            };
            rasterizer.apply_lcd_filter();
            Some(rasterizer)
        }

        pub fn blend(&self) -> TextBlend {
            TextBlend::Exact
        }

        pub fn follow_desktop(&mut self, desktop: DesktopText) -> bool {
            let settings = self.configured.on_desktop(desktop);
            let changed = settings != self.settings;
            self.settings = settings;
            self.apply_lcd_filter();
            changed
        }

        fn apply_lcd_filter(&self) {
            let filter = lcd_filter(self.settings.lcd_filter);
            match unsafe { (self.api.set_lcd_filter)(self.library, filter) } {
                0 | FT_ERR_UNIMPLEMENTED_FEATURE => {}
                error => eprintln!("aqua: FreeType refused LCD filter {filter}: error {error}"),
            }
        }

        pub fn ink(&self, _luminance: f32) -> Ink {
            Ink::Any
        }

        fn face(&mut self, bytes: &crate::FaceBytes) -> Option<FtFace> {
            let data = bytes.bytes();
            let face_index = bytes.index();
            let key = (data.as_ptr() as usize, face_index);
            if let Some(loaded) = self.faces.get(&key) {
                return Some(loaded.face);
            }
            let mut face: FtFace = std::ptr::null_mut();
            let err = unsafe {
                (self.api.new_memory_face)(
                    self.library,
                    data.as_ptr(),
                    data.len() as c_long,
                    face_index as c_long,
                    &mut face,
                )
            };
            if err != 0 || face.is_null() {
                return None;
            }
            let axes = self.axes(face);
            self.faces.insert(
                key,
                LoadedFace {
                    face,
                    axes,
                    _owner: bytes.clone(),
                },
            );
            Some(face)
        }

        fn axes(&self, face: FtFace) -> Vec<([u8; 4], c_long)> {
            let mut master: *mut FtMmVar = std::ptr::null_mut();
            if unsafe { (self.api.get_mm_var)(face, &mut master) } != 0 || master.is_null() {
                return Vec::new();
            }
            let axes = unsafe {
                let record = &*master;
                std::slice::from_raw_parts(record.axis, record.num_axis as usize)
                    .iter()
                    .map(|axis| {
                        let tag = u32::try_from(axis.tag)
                            .expect("invariant: OpenType axis tags are 32-bit");
                        (tag.to_be_bytes(), axis.default)
                    })
                    .collect()
            };
            unsafe {
                (self.api.done_mm_var)(self.library, master);
            }
            axes
        }

        fn vary(&self, bytes: &crate::FaceBytes, variations: &[Variation]) -> Option<()> {
            let key = (bytes.bytes().as_ptr() as usize, bytes.index());
            let loaded = self.faces.get(&key)?;
            if loaded.axes.is_empty() {
                return Some(());
            }
            let coords: Vec<c_long> = loaded
                .axes
                .iter()
                .map(|(tag, default)| {
                    variations
                        .iter()
                        .find(|variation| variation.tag == *tag)
                        .map_or(*default, |variation| {
                            (variation.value * 65536.0).round() as c_long
                        })
                })
                .collect();
            let count = c_uint::try_from(coords.len()).ok()?;
            match unsafe {
                (self.api.set_var_design_coordinates)(loaded.face, count, coords.as_ptr())
            } {
                0 => Some(()),
                _ => None,
            }
        }

        pub fn rasterize(&mut self, req: &NativeRasterRequest<'_>) -> Option<NativeGlyph> {
            let face = self.face(req.face)?;
            self.vary(req.face, req.variations)?;
            let size_26_6 = (req.size_px * 64.0).round() as c_long;
            if unsafe { (self.api.set_char_size)(face, 0, size_26_6, 72, 72) } != 0 {
                return None;
            }
            let offset = FtVector {
                x: (req.subpixel_x * 64.0).round() as c_long,
                y: 0,
            };
            unsafe {
                (self.api.set_transform)(face, std::ptr::null(), &offset);
            }
            let mode = mode(self.settings, req.prefer_subpixel);
            if unsafe { (self.api.load_glyph)(face, c_uint::from(req.glyph_id), mode.load) } != 0 {
                return None;
            }
            let slot = unsafe { (*(face as *const FtFaceRecPrefix)).glyph };
            if slot.is_null() {
                return None;
            }
            if unsafe { (self.api.render_glyph)(slot, mode.render) } != 0 {
                return None;
            }
            unsafe {
                let slot_ref = &*slot;
                decode_bitmap(
                    &slot_ref.bitmap,
                    slot_ref.bitmap_left,
                    slot_ref.bitmap_top,
                    mode.channels,
                )
            }
        }
    }

    impl Drop for Impl {
        fn drop(&mut self) {
            for (_, loaded) in self.faces.drain() {
                unsafe {
                    let _ = (self.api.done_face)(loaded.face);
                }
            }
            unsafe {
                let _ = (self.api.done)(self.library);
            }
        }
    }

    #[allow(dead_code)]
    const _UNUSED: c_ulong = 0;

    #[cfg(test)]
    mod tests {
        use super::*;

        fn make_bitmap(
            rows: c_uint,
            width: c_uint,
            pitch: c_int,
            pixel_mode: c_uchar,
            buf: &[u8],
        ) -> FtBitmap {
            FtBitmap {
                rows,
                width,
                pitch,
                buffer: buf.as_ptr(),
                num_grays: 256,
                pixel_mode,
                palette_mode: 0,
                palette: std::ptr::null_mut(),
            }
        }

        #[test]
        fn rejects_unsupported_pixel_modes() {
            let buf = [0xffu8; 64];
            for mode in [0u8, 3, 4, 6, 7, 255] {
                let bmp = make_bitmap(2, 4, 4, mode, &buf);
                let result = unsafe { decode_bitmap(&bmp, 0, 0, Channels::Rgb) };
                assert!(result.is_none(), "pixel_mode {mode} should be rejected");
            }
        }

        #[test]
        fn rejects_zero_or_undersized_pitch() {
            let buf = [0xffu8; 64];
            let zero_pitch = make_bitmap(2, 4, 0, FT_PIXEL_MODE_GRAY, &buf);
            assert!(unsafe { decode_bitmap(&zero_pitch, 0, 0, Channels::Rgb) }.is_none());

            let short_pitch = make_bitmap(2, 8, 4, FT_PIXEL_MODE_GRAY, &buf);
            assert!(unsafe { decode_bitmap(&short_pitch, 0, 0, Channels::Rgb) }.is_none());

            let short_neg_pitch = make_bitmap(2, 8, -4, FT_PIXEL_MODE_GRAY, &buf);
            assert!(unsafe { decode_bitmap(&short_neg_pitch, 0, 0, Channels::Rgb) }.is_none());
        }

        #[test]
        fn decodes_negative_pitch_bottom_up() {
            // 2 rows, width 3, pitch -4 (1 byte padding per row).
            // FreeType stores the bottom row at buffer[0..4] and top row at buffer[4..8].
            let buf = [10, 20, 30, 99, 1, 2, 3, 88];
            let bmp = make_bitmap(2, 3, -4, FT_PIXEL_MODE_GRAY, &buf);
            let Some(NativeGlyph::Gray(decoded)) =
                (unsafe { decode_bitmap(&bmp, 1, 2, Channels::Rgb) })
            else {
                panic!("expected gray glyph");
            };
            assert_eq!(decoded.width, 3);
            assert_eq!(decoded.height, 2);
            assert_eq!(decoded.left, 1);
            assert_eq!(decoded.top, 2);
            assert_eq!(decoded.data, vec![1, 2, 3, 10, 20, 30]);
        }

        #[test]
        fn rejects_non_multiple_of_three_lcd_width() {
            let buf = [0x80u8; 32];
            let bmp = make_bitmap(2, 5, 6, FT_PIXEL_MODE_LCD, &buf);
            assert!(unsafe { decode_bitmap(&bmp, 0, 0, Channels::Rgb) }.is_none());
        }

        #[test]
        fn decodes_lcd_with_bgr_channel_swap() {
            let buf = [1, 2, 3, 4, 5, 6, 99, 99];
            let bmp = make_bitmap(1, 6, 8, FT_PIXEL_MODE_LCD, &buf);
            let Some(NativeGlyph::SubpixelRgb(decoded)) =
                (unsafe { decode_bitmap(&bmp, 0, 0, Channels::Bgr) })
            else {
                panic!("expected subpixel glyph");
            };
            assert_eq!(decoded.width, 2);
            assert_eq!(decoded.height, 1);
            assert_eq!(decoded.data, vec![3, 2, 1, 6, 5, 4]);
        }
    }
}

#[cfg(target_vendor = "apple")]
#[path = "raster/core_text.rs"]
mod platform;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[path = "raster/browser.rs"]
mod platform;

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_vendor = "apple",
    all(target_arch = "wasm32", target_os = "unknown")
)))]
mod platform {
    use super::{Ink, MonitorTextParams, NativeGlyph, NativeRasterRequest, TextBlend};

    pub struct Impl;

    impl Impl {
        pub fn new() -> Option<Self> {
            None
        }

        pub fn blend(&self) -> TextBlend {
            TextBlend::Corrected(MonitorTextParams::default())
        }

        pub fn follow_desktop(&mut self, _desktop: super::DesktopText) -> bool {
            false
        }

        pub fn ink(&self, _luminance: f32) -> Ink {
            Ink::Any
        }

        pub fn rasterize(&mut self, _req: &NativeRasterRequest<'_>) -> Option<NativeGlyph> {
            None
        }
    }
}

pub struct NativeRasterizer {
    inner: Option<platform::Impl>,
}

impl Default for NativeRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeRasterizer {
    #[cfg(windows)]
    pub fn refresh_window(&mut self, hwnd: isize) -> bool {
        self.inner
            .as_mut()
            .is_some_and(|inner| inner.refresh_window(hwnd))
    }
    pub fn new() -> Self {
        Self {
            inner: platform::Impl::new(),
        }
    }

    pub fn blend(&self) -> TextBlend {
        self.inner.as_ref().map_or_else(
            || TextBlend::Corrected(MonitorTextParams::default()),
            platform::Impl::blend,
        )
    }

    pub fn ink(&self, luminance: f32) -> Ink {
        self.inner
            .as_ref()
            .map_or(Ink::Any, |inner| inner.ink(luminance))
    }

    pub fn follow_desktop(&mut self, desktop: DesktopText) -> bool {
        self.inner
            .as_mut()
            .is_some_and(|inner| inner.follow_desktop(desktop))
    }

    pub fn rasterize(&mut self, req: &NativeRasterRequest<'_>) -> Option<NativeGlyph> {
        self.inner.as_mut()?.rasterize(req)
    }
}
