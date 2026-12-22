//! A screenshot of the capture browser's page for an agent: the window of the
//! process that holds the session profile, cropped to the page viewport that
//! the accessibility tree reports, scaled to a bounded width, optionally with
//! the latest snapshot's refs drawn on it, and encoded as JPEG or PNG within
//! a byte bound.
//!
//! The pixels are captured content, so the operation is a content read. macOS
//! must grant Screen Recording to the app that started the session; without
//! it nothing is captured. Like `native_input`, the frameworks are loaded at
//! run time only when a screenshot is taken.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
use crate::{
    error::{Code, Error, Result},
    native_input::{Rect, ScreenLayout},
};

pub const WIDTH_DEFAULT: u32 = 1024;
pub const WIDTH_MIN: u32 = 320;
pub const WIDTH_MAX: u32 = 1920;
/// The encoded image is at most this many bytes, about 1.4 MB as base64.
pub const MAX_BYTES: usize = 1024 * 1024;
const JPEG_QUALITIES: [f64; 3] = [0.7, 0.5, 0.35];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Jpeg,
    Png,
}
impl Format {
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotRequest {
    pub max_width: u32,
    pub format: Format,
    pub refs: bool,
}

impl ShotRequest {
    pub fn parse(query: &crate::app::Query) -> Result<Self> {
        query.only(&["max_width", "format", "refs"], &[])?;
        let default = WIDTH_DEFAULT.to_string();
        let max_width = query.number("max_width", Some(&default), 32, true)? as u32;
        if !(WIDTH_MIN..=WIDTH_MAX).contains(&max_width) {
            return Err(Error::bad(format!(
                "max_width must be between {WIDTH_MIN} and {WIDTH_MAX}"
            )));
        }
        let format = match query.one("format")? {
            None | Some("jpeg") => Format::Jpeg,
            Some("png") => Format::Png,
            Some(_) => return Err(Error::bad("format must be jpeg or png")),
        };
        Ok(Self {
            max_width,
            format,
            refs: query.flag("refs")?,
        })
    }
}

/// An encoded screenshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// The output size for a source image: at most `max_width` wide, aspect kept,
/// never enlarged.
pub fn fit(width: u32, height: u32, max_width: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let target = width.min(max_width);
    let scaled = (u64::from(height) * u64::from(target)).div_ceil(u64::from(width));
    (target, scaled.clamp(1, u64::from(u32::MAX)) as u32)
}

/// A 3 by 5 cell font for the ref numbers drawn on a screenshot, so no text
/// framework is needed. Each row is three bits, left to right.
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// The lit cells of a number's label as (column, row) from its top-left,
/// with one blank column between digits, and the label's size in cells.
pub fn label_cells(number: u64) -> (Vec<(u32, u32)>, u32, u32) {
    let digits = number.to_string();
    let mut cells = Vec::new();
    for (index, digit) in digits.bytes().enumerate() {
        let glyph = DIGITS[usize::from(digit - b'0')];
        for (row, bits) in glyph.iter().enumerate() {
            for column in 0..3u32 {
                if bits & (0b100 >> column) != 0 {
                    cells.push((index as u32 * 4 + column, row as u32));
                }
            }
        }
    }
    (cells, digits.len() as u32 * 4 - 1, 5)
}

/// The area two boxes share.
fn shared(a: &Rect, b: &Rect) -> f64 {
    let width = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let height = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    width.max(0.0) * height.max(0.0)
}

/// Where each box's label of the given size goes in an image `width` by
/// `height`, both counted down from the top-left: against the outside of its
/// box, so the text of the control stays readable, and off the other boxes,
/// the labels and the page's `texts` where there is room. Only a box that
/// leaves no room around it has its label inside.
pub fn place_labels(
    boxes: &[(Rect, f64, f64)],
    texts: &[Rect],
    width: f64,
    height: f64,
) -> Vec<Rect> {
    let mut placed: Vec<Rect> = Vec::with_capacity(boxes.len());
    for (index, (frame, label_width, label_height)) in boxes.iter().enumerate() {
        let (left, top) = (frame.x, frame.y);
        let (right, bottom) = (left + frame.width, top + frame.height);
        let (end, foot) = (right - label_width, bottom - label_height);
        let middle = left + (frame.width - label_width) / 2.0;
        let in_image = |(x, y): (f64, f64)| Rect {
            x: x.clamp(0.0, (width - label_width).max(0.0)),
            y: y.clamp(0.0, (height - label_height).max(0.0)),
            width: *label_width,
            height: *label_height,
        };
        let outside = [
            (left, top - label_height),
            (end, top - label_height),
            (middle, top - label_height),
            (left, bottom),
            (end, bottom),
            (middle, bottom),
            (left - label_width, top),
            (right, top),
            (left - label_width, foot),
            (right, foot),
        ];
        // Text usually starts at the left.
        let inside = [(end, top), (end, foot), (left, foot), (left, top)];
        let spots = outside
            .map(in_image)
            .into_iter()
            .filter(|spot| shared(spot, frame) == 0.0)
            .chain(inside.map(in_image));
        let mut best: Option<(f64, Rect)> = None;
        for spot in spots {
            // Its own box counts most: that is the text it names.
            let covered = boxes
                .iter()
                .enumerate()
                .map(|(other, (frame, ..))| {
                    shared(&spot, frame) * if other == index { 3.0 } else { 1.0 }
                })
                .chain(placed.iter().map(|label| shared(&spot, label) * 2.0))
                .chain(texts.iter().map(|text| shared(&spot, text)))
                .sum::<f64>();
            if best.as_ref().is_none_or(|(least, _)| covered < *least) {
                best = Some((covered, spot));
            }
            if covered == 0.0 {
                break;
            }
        }
        placed.extend(best.map(|(_, spot)| spot));
    }
    placed
}

fn denied() -> Error {
    let named = crate::native_input::grant_subject();
    Error::conflict(format!(
        "macOS has not granted Screen Recording to the app that started this session{named}, so no screenshot was taken. Grant it in System Settings > Privacy & Security > Screen & System Audio Recording: Origin Trace for app sessions, or the terminal or T3 Code app for sessions started from reb-api. Then quit and reopen that app and retry. Browser control also needs Accessibility for the same app.",
    ))
    .with_code(Code::DependencyUnavailable)
}

/// Refuses before anything else is read when macOS has not granted Screen
/// Recording.
pub fn granted() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        mac::granted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(
            Error::conflict("Screenshots are available only on macOS. Nothing was captured.")
                .with_code(Code::DependencyUnavailable),
        )
    }
}

/// Captures the page of the capture browser `pid`, with the refs of `layout`
/// drawn on it.
pub fn capture(pid: i32, layout: &ScreenLayout, request: &ShotRequest) -> Result<Shot> {
    #[cfg(target_os = "macos")]
    {
        mac::capture(pid, layout, request)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, layout, request);
        Err(
            Error::conflict("Screenshots are available only on macOS. Nothing was captured.")
                .with_code(Code::DependencyUnavailable),
        )
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::{ffi::c_void, ptr::null, sync::OnceLock};

    type CFTypeRef = *const c_void;
    type CFIndex = isize;
    const UTF8: u32 = 0x0800_0100;
    const NUMBER_SINT64: CFIndex = 4;
    const NUMBER_FLOAT64: CFIndex = 6;
    const ON_SCREEN_ONLY: u32 = 1;
    const EXCLUDE_DESKTOP: u32 = 16;
    const INCLUDING_WINDOW: u32 = 8;
    const IGNORE_FRAMING: u32 = 1;
    const NOMINAL_RESOLUTION: u32 = 16;
    const ALPHA_NONE_SKIP_LAST: u32 = 5;
    const INTERPOLATION_HIGH: i32 = 3;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    struct Api {
        preflight: unsafe extern "C" fn() -> bool,
        window_list: unsafe extern "C" fn(u32, u32) -> CFTypeRef,
        window_image: unsafe extern "C" fn(CGRect, u32, u32, u32) -> CFTypeRef,
        rect_from_dictionary: unsafe extern "C" fn(CFTypeRef, *mut CGRect) -> bool,
        image_width: unsafe extern "C" fn(CFTypeRef) -> usize,
        image_height: unsafe extern "C" fn(CFTypeRef) -> usize,
        device_rgb: unsafe extern "C" fn() -> CFTypeRef,
        bitmap: unsafe extern "C" fn(
            *mut c_void,
            usize,
            usize,
            usize,
            usize,
            CFTypeRef,
            u32,
        ) -> CFTypeRef,
        bitmap_image: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef,
        interpolation: unsafe extern "C" fn(CFTypeRef, i32),
        draw_image: unsafe extern "C" fn(CFTypeRef, CGRect, CFTypeRef),
        fill_color: unsafe extern "C" fn(CFTypeRef, f64, f64, f64, f64),
        stroke_color: unsafe extern "C" fn(CFTypeRef, f64, f64, f64, f64),
        line_width: unsafe extern "C" fn(CFTypeRef, f64),
        fill_rect: unsafe extern "C" fn(CFTypeRef, CGRect),
        stroke_rect: unsafe extern "C" fn(CFTypeRef, CGRect),
        context_release: unsafe extern "C" fn(CFTypeRef),
        destination: unsafe extern "C" fn(CFTypeRef, CFTypeRef, usize, CFTypeRef) -> CFTypeRef,
        add_image: unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef),
        finalize: unsafe extern "C" fn(CFTypeRef) -> bool,
        quality_key: CFTypeRef,
        owner_key: CFTypeRef,
        layer_key: CFTypeRef,
        bounds_key: CFTypeRef,
        number_key: CFTypeRef,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
        release: unsafe extern "C" fn(CFTypeRef),
        type_of: unsafe extern "C" fn(CFTypeRef) -> usize,
        number_type: unsafe extern "C" fn() -> usize,
        dictionary_type: unsafe extern "C" fn() -> usize,
        number_value: unsafe extern "C" fn(CFTypeRef, CFIndex, *mut c_void) -> u8,
        number_create: unsafe extern "C" fn(CFTypeRef, CFIndex, *const c_void) -> CFTypeRef,
        array_count: unsafe extern "C" fn(CFTypeRef) -> CFIndex,
        array_at: unsafe extern "C" fn(CFTypeRef, CFIndex) -> CFTypeRef,
        dictionary_get: unsafe extern "C" fn(CFTypeRef, CFTypeRef) -> CFTypeRef,
        dictionary_create: unsafe extern "C" fn(
            CFTypeRef,
            *const CFTypeRef,
            *const CFTypeRef,
            CFIndex,
            *const c_void,
            *const c_void,
        ) -> CFTypeRef,
        data_create: unsafe extern "C" fn(CFTypeRef, CFIndex) -> CFTypeRef,
        data_length: unsafe extern "C" fn(CFTypeRef) -> CFIndex,
        data_bytes: unsafe extern "C" fn(CFTypeRef) -> *const u8,
        string_create: unsafe extern "C" fn(CFTypeRef, *const u8, CFIndex, u32, u8) -> CFTypeRef,
    }
    // Function pointers and immortal framework constants.
    unsafe impl Send for Api {}
    unsafe impl Sync for Api {}

    static API: OnceLock<Option<Api>> = OnceLock::new();

    unsafe fn function<F: Copy>(pointer: *mut c_void) -> F {
        assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
        unsafe { std::mem::transmute_copy::<*mut c_void, F>(&pointer) }
    }

    fn load() -> Option<Api> {
        unsafe {
            let open = |path: &str| {
                let path = std::ffi::CString::new(path).ok()?;
                let handle = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
                (!handle.is_null()).then_some(handle)
            };
            let graphics = open("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")?;
            let image = open("/System/Library/Frameworks/ImageIO.framework/ImageIO")?;
            let foundation =
                open("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")?;
            let symbol = |name: &str| -> Option<*mut c_void> {
                let name = std::ffi::CString::new(name).ok()?;
                [graphics, image, foundation].iter().find_map(|handle| {
                    let pointer = libc::dlsym(*handle, name.as_ptr());
                    (!pointer.is_null()).then_some(pointer)
                })
            };
            macro_rules! f {
                ($name:literal) => {
                    function(symbol($name)?)
                };
            }
            let constant = |name: &str| -> Option<CFTypeRef> {
                let value = *(symbol(name)? as *const CFTypeRef);
                (!value.is_null()).then_some(value)
            };
            Some(Api {
                preflight: f!("CGPreflightScreenCaptureAccess"),
                window_list: f!("CGWindowListCopyWindowInfo"),
                window_image: f!("CGWindowListCreateImage"),
                rect_from_dictionary: f!("CGRectMakeWithDictionaryRepresentation"),
                image_width: f!("CGImageGetWidth"),
                image_height: f!("CGImageGetHeight"),
                device_rgb: f!("CGColorSpaceCreateDeviceRGB"),
                bitmap: f!("CGBitmapContextCreate"),
                bitmap_image: f!("CGBitmapContextCreateImage"),
                interpolation: f!("CGContextSetInterpolationQuality"),
                draw_image: f!("CGContextDrawImage"),
                fill_color: f!("CGContextSetRGBFillColor"),
                stroke_color: f!("CGContextSetRGBStrokeColor"),
                line_width: f!("CGContextSetLineWidth"),
                fill_rect: f!("CGContextFillRect"),
                stroke_rect: f!("CGContextStrokeRect"),
                context_release: f!("CGContextRelease"),
                destination: f!("CGImageDestinationCreateWithData"),
                add_image: f!("CGImageDestinationAddImage"),
                finalize: f!("CGImageDestinationFinalize"),
                quality_key: constant("kCGImageDestinationLossyCompressionQuality")?,
                owner_key: constant("kCGWindowOwnerPID")?,
                layer_key: constant("kCGWindowLayer")?,
                bounds_key: constant("kCGWindowBounds")?,
                number_key: constant("kCGWindowNumber")?,
                key_callbacks: symbol("kCFTypeDictionaryKeyCallBacks")?,
                value_callbacks: symbol("kCFTypeDictionaryValueCallBacks")?,
                release: f!("CFRelease"),
                type_of: f!("CFGetTypeID"),
                number_type: f!("CFNumberGetTypeID"),
                dictionary_type: f!("CFDictionaryGetTypeID"),
                number_value: f!("CFNumberGetValue"),
                number_create: f!("CFNumberCreate"),
                array_count: f!("CFArrayGetCount"),
                array_at: f!("CFArrayGetValueAtIndex"),
                dictionary_get: f!("CFDictionaryGetValue"),
                dictionary_create: f!("CFDictionaryCreate"),
                data_create: f!("CFDataCreateMutable"),
                data_length: f!("CFDataGetLength"),
                data_bytes: f!("CFDataGetBytePtr"),
                string_create: f!("CFStringCreateWithBytes"),
            })
        }
    }

    fn api() -> &'static Api {
        API.get()
            .and_then(Option::as_ref)
            .expect("macOS screenshot API is loaded before use")
    }

    /// An owned Core Foundation or Core Graphics reference.
    struct Owned(CFTypeRef);
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { (api().release)(self.0) }
            }
        }
    }
    /// A bitmap context, released with its own function.
    struct Context(CFTypeRef);
    impl Drop for Context {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { (api().context_release)(self.0) }
            }
        }
    }

    fn cfstr(text: &str) -> Owned {
        Owned(unsafe {
            (api().string_create)(null(), text.as_ptr(), text.len() as CFIndex, UTF8, 0)
        })
    }

    fn integer(dictionary: CFTypeRef, key: CFTypeRef) -> Option<i64> {
        let a = api();
        unsafe {
            let value = (a.dictionary_get)(dictionary, key);
            if value.is_null() || (a.type_of)(value) != (a.number_type)() {
                return None;
            }
            let mut number = 0i64;
            ((a.number_value)(value, NUMBER_SINT64, (&mut number as *mut i64).cast()) != 0)
                .then_some(number)
        }
    }

    /// The on-screen, normal-layer window of `pid` that holds the page.
    fn window(pid: i32, viewport: &Rect) -> Option<u32> {
        let a = api();
        let list = Owned(unsafe { (a.window_list)(ON_SCREEN_ONLY | EXCLUDE_DESKTOP, 0) });
        if list.0.is_null() {
            return None;
        }
        let center = (
            viewport.x + viewport.width / 2.0,
            viewport.y + viewport.height / 2.0,
        );
        let count = unsafe { (a.array_count)(list.0) }.min(4096);
        for index in 0..count {
            let entry = unsafe { (a.array_at)(list.0, index) };
            if entry.is_null() || unsafe { (a.type_of)(entry) } != unsafe { (a.dictionary_type)() }
            {
                continue;
            }
            if integer(entry, a.owner_key) != Some(i64::from(pid))
                || integer(entry, a.layer_key) != Some(0)
            {
                continue;
            }
            let bounds = unsafe { (a.dictionary_get)(entry, a.bounds_key) };
            let mut rect = CGRect::default();
            if bounds.is_null() || !unsafe { (a.rect_from_dictionary)(bounds, &mut rect) } {
                continue;
            }
            let inside = center.0 >= rect.x
                && center.1 >= rect.y
                && center.0 < rect.x + rect.width
                && center.1 < rect.y + rect.height;
            if inside && let Some(number) = integer(entry, a.number_key) {
                return u32::try_from(number).ok();
            }
        }
        None
    }

    /// Scales the page image into a new bitmap and draws the ref labels.
    fn render(source: CFTypeRef, width: u32, height: u32, layout: &ScreenLayout) -> Option<Owned> {
        let a = api();
        let space = Owned(unsafe { (a.device_rgb)() });
        let context = Context(unsafe {
            (a.bitmap)(
                std::ptr::null_mut(),
                width as usize,
                height as usize,
                8,
                0,
                space.0,
                ALPHA_NONE_SKIP_LAST,
            )
        });
        if context.0.is_null() {
            return None;
        }
        let (w, h) = (f64::from(width), f64::from(height));
        unsafe {
            (a.interpolation)(context.0, INTERPOLATION_HIGH);
            (a.draw_image)(
                context.0,
                CGRect {
                    x: 0.0,
                    y: 0.0,
                    width: w,
                    height: h,
                },
                source,
            );
        }
        let scale = w / layout.viewport.width.max(1.0);
        let cell = if width >= 1024 { 2.0 } else { 1.5 };
        let scaled = |frame: &Rect| Rect {
            x: frame.x * scale,
            y: frame.y * scale,
            width: frame.width * scale,
            height: frame.height * scale,
        };
        let boxes = layout
            .refs
            .iter()
            .map(|(number, frame)| {
                let (_, columns, rows) = label_cells(*number);
                (
                    scaled(frame),
                    (f64::from(columns) + 2.0) * cell,
                    (f64::from(rows) + 2.0) * cell,
                )
            })
            .collect::<Vec<_>>();
        let texts = layout.texts.iter().map(scaled).collect::<Vec<_>>();
        let labels = place_labels(&boxes, &texts, w, h);
        // Core Graphics counts y up from the bottom.
        let flipped = |rect: &Rect| CGRect {
            x: rect.x,
            y: h - rect.y - rect.height,
            width: rect.width,
            height: rect.height,
        };
        for (((number, _), (frame, ..)), label) in layout.refs.iter().zip(&boxes).zip(&labels) {
            let (cells, ..) = label_cells(*number);
            unsafe {
                (a.stroke_color)(context.0, 0.92, 0.44, 0.57, 1.0);
                (a.line_width)(context.0, 2.0);
                (a.stroke_rect)(context.0, flipped(frame));
                (a.fill_color)(context.0, 0.92, 0.44, 0.57, 1.0);
                (a.fill_rect)(context.0, flipped(label));
                (a.fill_color)(context.0, 1.0, 1.0, 1.0, 1.0);
                for (column, row) in cells {
                    let lit = Rect {
                        x: label.x + (f64::from(column) + 1.0) * cell,
                        y: label.y + (f64::from(row) + 1.0) * cell,
                        width: cell,
                        height: cell,
                    };
                    (a.fill_rect)(context.0, flipped(&lit));
                }
            }
        }
        let image = Owned(unsafe { (a.bitmap_image)(context.0) });
        (!image.0.is_null()).then_some(image)
    }

    fn encode(image: CFTypeRef, format: Format, quality: f64) -> Option<Vec<u8>> {
        let a = api();
        let data = Owned(unsafe { (a.data_create)(null(), 0) });
        let kind = cfstr(match format {
            Format::Jpeg => "public.jpeg",
            Format::Png => "public.png",
        });
        let destination = Owned(unsafe { (a.destination)(data.0, kind.0, 1, null()) });
        if data.0.is_null() || destination.0.is_null() {
            return None;
        }
        let properties = match format {
            Format::Jpeg => {
                let value = Owned(unsafe {
                    (a.number_create)(null(), NUMBER_FLOAT64, (&quality as *const f64).cast())
                });
                let keys = [a.quality_key];
                let values = [value.0];
                Owned(unsafe {
                    (a.dictionary_create)(
                        null(),
                        keys.as_ptr(),
                        values.as_ptr(),
                        1,
                        a.key_callbacks,
                        a.value_callbacks,
                    )
                })
            }
            Format::Png => Owned(null()),
        };
        unsafe {
            (a.add_image)(destination.0, image, properties.0);
            if !(a.finalize)(destination.0) {
                return None;
            }
            let length = (a.data_length)(data.0).max(0) as usize;
            let bytes = (a.data_bytes)(data.0);
            if bytes.is_null() {
                return None;
            }
            Some(std::slice::from_raw_parts(bytes, length).to_vec())
        }
    }

    pub fn granted() -> Result<()> {
        if API.get_or_init(load).is_none() {
            return Err(Error::conflict(
                "The macOS screen capture frameworks could not be loaded on this macOS. Nothing was captured.",
            )
            .with_code(Code::DependencyUnavailable));
        }
        if !unsafe { (api().preflight)() } {
            return Err(denied());
        }
        Ok(())
    }

    pub fn capture(pid: i32, layout: &ScreenLayout, request: &ShotRequest) -> Result<Shot> {
        granted()?;
        let viewport = layout.viewport;
        let a = api();
        let window = window(pid, &viewport).ok_or_else(|| {
            Error::conflict(
                "The capture browser's window is not on screen, so no screenshot was taken. Bring it back from the Dock or another Space.",
            )
            .with_code(Code::TargetUnavailable)
        })?;
        let source = Owned(unsafe {
            (a.window_image)(
                CGRect {
                    x: viewport.x,
                    y: viewport.y,
                    width: viewport.width,
                    height: viewport.height,
                },
                INCLUDING_WINDOW,
                window,
                IGNORE_FRAMING | NOMINAL_RESOLUTION,
            )
        });
        if source.0.is_null() {
            return Err(denied());
        }
        let (source_width, source_height) = unsafe {
            (
                (a.image_width)(source.0) as u32,
                (a.image_height)(source.0) as u32,
            )
        };
        let mut max_width = request.max_width;
        loop {
            let (width, height) = fit(source_width, source_height, max_width);
            if width == 0 {
                return Err(Error::conflict("The page has no visible area to capture.")
                    .with_code(Code::TargetUnavailable));
            }
            let image = render(source.0, width, height, layout)
                .ok_or_else(|| Error::new(500, "The screenshot could not be drawn"))?;
            let qualities: &[f64] = match request.format {
                Format::Jpeg => &JPEG_QUALITIES,
                Format::Png => &[1.0],
            };
            for quality in qualities {
                let bytes = encode(image.0, request.format, *quality)
                    .ok_or_else(|| Error::new(500, "The screenshot could not be encoded"))?;
                if bytes.len() <= MAX_BYTES {
                    return Ok(Shot {
                        media_type: request.format.media_type(),
                        bytes,
                        width,
                        height,
                    });
                }
            }
            if width <= WIDTH_MIN {
                return Err(Error::conflict(format!(
                    "The screenshot stays above {MAX_BYTES} bytes even at {WIDTH_MIN} pixels wide. Use format jpeg."
                ))
                .with_code(Code::ResourceLimit));
            }
            max_width = (width * 3 / 4).max(WIDTH_MIN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshots_fit_the_width_and_keep_the_aspect() {
        assert_eq!(fit(1600, 1000, 1024), (1024, 640));
        assert_eq!(fit(800, 600, 1024), (800, 600));
        assert_eq!(fit(1000, 1, 320), (320, 1));
        assert_eq!(fit(0, 10, 320), (0, 0));
    }

    #[test]
    fn ref_labels_are_drawn_digit_by_digit() {
        let (cells, columns, rows) = label_cells(1);
        assert_eq!((columns, rows), (3, 5));
        assert_eq!(cells.len(), 8);
        assert!(cells.contains(&(1, 0)) && cells.contains(&(0, 4)));
        let (cells, columns, _) = label_cells(10);
        assert_eq!(columns, 7);
        // The zero starts after one blank column.
        assert!(cells.contains(&(4, 0)) && !cells.iter().any(|(column, _)| *column == 3));
    }

    #[test]
    fn labels_stay_off_the_text_of_the_controls_they_name() {
        let rect = |x: f64, y: f64, width: f64, height: f64| Rect {
            x,
            y,
            width,
            height,
        };
        let beside = |boxes: &[Rect], texts: &[Rect]| {
            let boxes = boxes
                .iter()
                .map(|frame| (*frame, 18.0, 14.0))
                .collect::<Vec<_>>();
            place_labels(&boxes, texts, 400.0, 300.0)
        };
        let place = |boxes: &[Rect]| beside(boxes, &[]);
        // Above its box where there is room, below it at the page's top.
        assert_eq!(
            place(&[rect(50.0, 100.0, 60.0, 20.0)]),
            [rect(50.0, 86.0, 18.0, 14.0)]
        );
        assert_eq!(
            place(&[rect(50.0, 0.0, 60.0, 20.0)]),
            [rect(50.0, 20.0, 18.0, 14.0)]
        );
        // A checkbox under a heading, with its own words to its right: the
        // label goes below.
        assert_eq!(
            beside(
                &[rect(50.0, 100.0, 16.0, 16.0)],
                &[rect(50.0, 80.0, 90.0, 18.0), rect(68.0, 99.0, 60.0, 18.0)]
            ),
            [rect(50.0, 116.0, 18.0, 14.0)]
        );
        // A tight column of controls, then a tight row, a control as small
        // as its label and one at each edge: no label is on any box.
        let boxes = [
            rect(50.0, 40.0, 60.0, 18.0),
            rect(50.0, 60.0, 60.0, 18.0),
            rect(50.0, 80.0, 60.0, 18.0),
            rect(200.0, 100.0, 40.0, 20.0),
            rect(242.0, 100.0, 40.0, 20.0),
            rect(284.0, 100.0, 40.0, 20.0),
            rect(150.0, 200.0, 13.0, 13.0),
            rect(0.0, 280.0, 60.0, 20.0),
            rect(390.0, 200.0, 10.0, 20.0),
        ];
        let labels = place(&boxes);
        assert_eq!(labels.len(), boxes.len());
        for (index, label) in labels.iter().enumerate() {
            assert!(
                boxes.iter().all(|frame| shared(label, frame) == 0.0),
                "{index}"
            );
            assert!(
                labels[..index]
                    .iter()
                    .all(|other| shared(label, other) == 0.0),
                "{index}"
            );
            assert!(label.x >= 0.0 && label.x + label.width <= 400.0);
            assert!(label.y >= 0.0 && label.y + label.height <= 300.0);
        }
        // A box as large as the page has no outside; its corner is used.
        assert_eq!(
            place(&[rect(0.0, 0.0, 400.0, 300.0)]),
            [rect(382.0, 0.0, 18.0, 14.0)]
        );
    }

    #[test]
    fn screenshot_requests_are_bounded() {
        let parse = |raw: &str| ShotRequest::parse(&crate::app::Query::new(raw));
        assert_eq!(
            parse("").unwrap(),
            ShotRequest {
                max_width: WIDTH_DEFAULT,
                format: Format::Jpeg,
                refs: false
            }
        );
        assert_eq!(
            parse("format=png&refs=1&max_width=320").unwrap().format,
            Format::Png
        );
        for bad in [
            "max_width=100",
            "max_width=4000",
            "format=gif",
            "refs=yes",
            "x=1",
        ] {
            assert_eq!(parse(bad).unwrap_err().status, 400, "{bad}");
        }
    }
}
