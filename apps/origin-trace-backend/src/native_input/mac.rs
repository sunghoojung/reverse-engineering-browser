//! The macOS layer: accessibility and Quartz event calls through frameworks
//! loaded at run time, and what the platform-independent parts ask of them.
use super::*;
use std::{
    ffi::{c_ulong, c_void},
    ptr::null,
    sync::OnceLock,
    thread::sleep,
    time::{Duration, Instant},
};

mod aim;
mod dialog;
mod hover;
mod input;
mod snapshot;
mod tabs;
mod typing;
mod watch;

pub use dialog::{dialog, refuse_under_dialog};
pub use input::act;
pub use snapshot::{screen_layout, snapshot};
pub use tabs::{
    act_watching_tabs, answer_dialog, close_tab, history, opened, opening, sight, switch_tab, tabs,
};

type CFTypeRef = *const c_void;
type CFIndex = isize;
const UTF8: u32 = 0x0800_0100;
const AX_POINT: u32 = 1;
const AX_SIZE: u32 = 2;
const AX_RECT: u32 = 3;
const AX_RANGE: u32 = 4;
const NUMBER_SINT64: CFIndex = 4;
const HID_TAP: u32 = 0;
const MOUSE_MOVED: u32 = 5;
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const CLICK_STATE: u32 = 1;
const SCROLL_PIXELS: u32 = 0;
const NUMBER_FLOAT64: CFIndex = 6;
const BACKSPACE: u16 = 51;
const ENTER: u16 = 36;
/// `kCGEventSourceStateCombinedSessionState`: what every app sees.
const SESSION_STATE: i32 = 0;
/// Text read back from one field, in UTF-16 units.
const FIELD_UNITS: CFIndex = 1 << 22;
const AX_SUCCESS: i32 = 0;
const AX_ACTION_UNSUPPORTED: i32 = -25206;
/// `kProcessTransformToUIElementApplication`: registered with the window
/// server, with no Dock icon or menu bar.
const UI_ELEMENT: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}
/// `ProcessSerialNumber`; `{0, 2}` is `kCurrentProcess`.
#[repr(C)]
struct ProcessSerial {
    high: u32,
    low: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CFRange {
    location: CFIndex,
    length: CFIndex,
}
impl CFRange {
    fn value(&self) -> Cf {
        Cf(unsafe { (api().ax_value_create)(AX_RANGE, (self as *const CFRange).cast()) })
    }
}

/// The framework entry points this module uses, resolved with `dlsym`.
struct Api {
    boolean_true: CFTypeRef,
    ax_trusted: unsafe extern "C" fn() -> u8,
    ax_application: unsafe extern "C" fn(i32) -> CFTypeRef,
    ax_system: unsafe extern "C" fn() -> CFTypeRef,
    ax_copy: unsafe extern "C" fn(CFTypeRef, CFTypeRef, *mut CFTypeRef) -> i32,
    ax_parameter: unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef, *mut CFTypeRef) -> i32,
    ax_attributes: unsafe extern "C" fn(CFTypeRef, *mut CFTypeRef) -> i32,
    ax_actions: unsafe extern "C" fn(CFTypeRef, *mut CFTypeRef) -> i32,
    ax_set: unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef) -> i32,
    ax_perform: unsafe extern "C" fn(CFTypeRef, CFTypeRef) -> i32,
    ax_pid: unsafe extern "C" fn(CFTypeRef, *mut i32) -> i32,
    ax_timeout: unsafe extern "C" fn(CFTypeRef, f32) -> i32,
    ax_at: unsafe extern "C" fn(CFTypeRef, f32, f32, *mut CFTypeRef) -> i32,
    ax_value: unsafe extern "C" fn(CFTypeRef, u32, *mut c_void) -> u8,
    ax_value_create: unsafe extern "C" fn(u32, *const c_void) -> CFTypeRef,
    cg_event: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef,
    cg_location: unsafe extern "C" fn(CFTypeRef) -> CGPoint,
    cg_mouse: unsafe extern "C" fn(CFTypeRef, u32, CGPoint, u32) -> CFTypeRef,
    cg_key: unsafe extern "C" fn(CFTypeRef, u16, u8) -> CFTypeRef,
    cg_unicode: unsafe extern "C" fn(CFTypeRef, c_ulong, *const u16),
    cg_scroll: unsafe extern "C" fn(CFTypeRef, u32, u32, i32, ...) -> CFTypeRef,
    cg_field: unsafe extern "C" fn(CFTypeRef, u32, i64),
    cg_flags: unsafe extern "C" fn(CFTypeRef, u64),
    cg_post: unsafe extern "C" fn(u32, CFTypeRef),
    cg_flags_state: unsafe extern "C" fn(i32) -> u64,
    cf_release: unsafe extern "C" fn(CFTypeRef),
    cf_hash: unsafe extern "C" fn(CFTypeRef) -> usize,
    cf_retain: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef,
    cf_equal: unsafe extern "C" fn(CFTypeRef, CFTypeRef) -> u8,
    cf_type: unsafe extern "C" fn(CFTypeRef) -> usize,
    cf_string_type: unsafe extern "C" fn() -> usize,
    cf_array_type: unsafe extern "C" fn() -> usize,
    cf_number_type: unsafe extern "C" fn() -> usize,
    cf_boolean_type: unsafe extern "C" fn() -> usize,
    cf_url_type: unsafe extern "C" fn() -> usize,
    cf_boolean: unsafe extern "C" fn(CFTypeRef) -> u8,
    cf_number: unsafe extern "C" fn(CFTypeRef, CFIndex, *mut c_void) -> u8,
    cf_count: unsafe extern "C" fn(CFTypeRef) -> CFIndex,
    cf_at: unsafe extern "C" fn(CFTypeRef, CFIndex) -> CFTypeRef,
    cf_string: unsafe extern "C" fn(CFTypeRef, *const u8, CFIndex, u32, u8) -> CFTypeRef,
    cf_length: unsafe extern "C" fn(CFTypeRef) -> CFIndex,
    cf_bytes: unsafe extern "C" fn(
        CFTypeRef,
        CFRange,
        u32,
        u8,
        u8,
        *mut u8,
        CFIndex,
        *mut CFIndex,
    ) -> CFIndex,
    cf_url_string: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef,
    transform: unsafe extern "C" fn(*const ProcessSerial, u32) -> i32,
}
// Function pointers and the immortal kCFBooleanTrue constant.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

static API: OnceLock<Option<Api>> = OnceLock::new();

/// A `dlsym` address as the function pointer type `F` it names.
///
/// # Safety
///
/// `F` must be the C signature of the symbol at `pointer`.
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
        let services =
            open("/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices")?;
        let foundation =
            open("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")?;
        let symbol = |name: &str| -> Option<*mut c_void> {
            let name = std::ffi::CString::new(name).ok()?;
            [services, foundation].iter().find_map(|handle| {
                let pointer = libc::dlsym(*handle, name.as_ptr());
                (!pointer.is_null()).then_some(pointer)
            })
        };
        macro_rules! f {
            ($name:literal) => {
                function(symbol($name)?)
            };
        }
        let boolean_true = *(symbol("kCFBooleanTrue")? as *const CFTypeRef);
        Some(Api {
            boolean_true,
            ax_trusted: f!("AXIsProcessTrusted"),
            ax_application: f!("AXUIElementCreateApplication"),
            ax_system: f!("AXUIElementCreateSystemWide"),
            ax_copy: f!("AXUIElementCopyAttributeValue"),
            ax_parameter: f!("AXUIElementCopyParameterizedAttributeValue"),
            ax_attributes: f!("AXUIElementCopyAttributeNames"),
            ax_actions: f!("AXUIElementCopyActionNames"),
            ax_set: f!("AXUIElementSetAttributeValue"),
            ax_perform: f!("AXUIElementPerformAction"),
            ax_pid: f!("AXUIElementGetPid"),
            ax_timeout: f!("AXUIElementSetMessagingTimeout"),
            ax_at: f!("AXUIElementCopyElementAtPosition"),
            ax_value: f!("AXValueGetValue"),
            ax_value_create: f!("AXValueCreate"),
            cg_event: f!("CGEventCreate"),
            cg_location: f!("CGEventGetLocation"),
            cg_mouse: f!("CGEventCreateMouseEvent"),
            cg_key: f!("CGEventCreateKeyboardEvent"),
            cg_unicode: f!("CGEventKeyboardSetUnicodeString"),
            cg_scroll: f!("CGEventCreateScrollWheelEvent"),
            cg_field: f!("CGEventSetIntegerValueField"),
            cg_flags: f!("CGEventSetFlags"),
            cg_post: f!("CGEventPost"),
            cg_flags_state: f!("CGEventSourceFlagsState"),
            cf_release: f!("CFRelease"),
            cf_hash: f!("CFHash"),
            cf_retain: f!("CFRetain"),
            cf_equal: f!("CFEqual"),
            cf_type: f!("CFGetTypeID"),
            cf_string_type: f!("CFStringGetTypeID"),
            cf_array_type: f!("CFArrayGetTypeID"),
            cf_number_type: f!("CFNumberGetTypeID"),
            cf_boolean_type: f!("CFBooleanGetTypeID"),
            cf_url_type: f!("CFURLGetTypeID"),
            cf_boolean: f!("CFBooleanGetValue"),
            cf_number: f!("CFNumberGetValue"),
            cf_count: f!("CFArrayGetCount"),
            cf_at: f!("CFArrayGetValueAtIndex"),
            cf_string: f!("CFStringCreateWithBytes"),
            cf_length: f!("CFStringGetLength"),
            cf_bytes: f!("CFStringGetBytes"),
            cf_url_string: f!("CFURLGetString"),
            transform: f!("TransformProcessType"),
        })
    }
}

/// Only called after `act` has loaded the API.
fn api() -> &'static Api {
    API.get()
        .and_then(Option::as_ref)
        .expect("macOS input API is loaded before use")
}

/// An owned Core Foundation reference.
struct Cf(CFTypeRef);
// Core Foundation retains and releases atomically, and accessibility
// clients may message an element from any thread, so a kept element (a
// snapshot ref, the tab a navigation replaces) can move between the
// blocking tasks that use it.
unsafe impl Send for Cf {}
impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { (api().cf_release)(self.0) }
        }
    }
}
fn cfstr(text: &str) -> Cf {
    Cf(unsafe { (api().cf_string)(null(), text.as_ptr(), text.len() as CFIndex, UTF8, 0) })
}
/// A bounded prefix of a string; an unpaired surrogate becomes `?`.
fn string(value: CFTypeRef) -> Option<String> {
    string_of(value, 4096)
}
fn string_of(value: CFTypeRef, limit: CFIndex) -> Option<String> {
    let a = api();
    unsafe {
        if value.is_null() || (a.cf_type)(value) != (a.cf_string_type)() {
            return None;
        }
        let length = (a.cf_length)(value).min(limit);
        let mut buffer = vec![0u8; length as usize * 4 + 4];
        let mut used: CFIndex = 0;
        (a.cf_bytes)(
            value,
            CFRange {
                location: 0,
                length,
            },
            UTF8,
            b'?',
            0,
            buffer.as_mut_ptr(),
            buffer.len() as CFIndex,
            &mut used,
        );
        buffer.truncate(used.max(0) as usize);
        Some(String::from_utf8_lossy(&buffer).into_owned())
    }
}

/// The members of an array, each retained.
fn members(array: &Cf) -> Vec<Cf> {
    let a = api();
    unsafe {
        if (a.cf_type)(array.0) != (a.cf_array_type)() {
            return Vec::new();
        }
        (0..(a.cf_count)(array.0).min(4096))
            .map(|index| (a.cf_at)(array.0, index))
            .filter(|member| !member.is_null())
            .map(|member| Cf((a.cf_retain)(member)))
            .collect()
    }
}

/// A number value as a double.
fn number(value: CFTypeRef) -> Option<f64> {
    let a = api();
    unsafe {
        if value.is_null() || (a.cf_type)(value) != (a.cf_number_type)() {
            return None;
        }
        let mut number = 0f64;
        ((a.cf_number)(value, NUMBER_FLOAT64, (&mut number as *mut f64).cast()) != 0)
            .then_some(number)
            .filter(|number| number.is_finite())
    }
}

fn center(frame: &Rect) -> (f64, f64) {
    (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0)
}

struct Ax(Cf);
/// A kept accessibility element, for the tab a navigation replaces.
pub struct Handle(Ax);
impl Ax {
    fn retain(&self) -> Ax {
        Ax(Cf(unsafe { (api().cf_retain)((self.0).0) }))
    }
    fn attribute(&self, name: &str) -> Option<Cf> {
        let key = cfstr(name);
        let mut value: CFTypeRef = null();
        let error = unsafe { (api().ax_copy)((self.0).0, key.0, &mut value) };
        (error == 0 && !value.is_null()).then(|| Cf(value))
    }
    fn text(&self, name: &str) -> Option<String> {
        self.attribute(name).and_then(|value| string(value.0))
    }
    fn element(&self, name: &str) -> Option<Ax> {
        self.attribute(name).map(Ax)
    }
    fn elements(&self, name: &str) -> Vec<Ax> {
        self.attribute(name)
            .map(|array| members(&array).into_iter().map(Ax).collect())
            .unwrap_or_default()
    }
    fn set(&self, name: &str, value: CFTypeRef) -> bool {
        let key = cfstr(name);
        unsafe { (api().ax_set)((self.0).0, key.0, value) == 0 }
    }
    fn set_true(&self, name: &str) -> bool {
        self.set(name, api().boolean_true)
    }
    /// Whether the element's attribute or action names include `name`.
    fn lists(
        &self,
        names: unsafe extern "C" fn(CFTypeRef, *mut CFTypeRef) -> i32,
        name: &str,
    ) -> bool {
        let mut array: CFTypeRef = null();
        let error = unsafe { names((self.0).0, &mut array) };
        error == 0
            && !array.is_null()
            && members(&Cf(array))
                .iter()
                .any(|item| string(item.0).as_deref() == Some(name))
    }
    /// The selected range of a field's text, in UTF-16 units.
    fn selection(&self) -> Option<CFRange> {
        let value = self.attribute("AXSelectedTextRange")?;
        let mut range = CFRange::default();
        (unsafe { (api().ax_value)(value.0, AX_RANGE, (&mut range as *mut CFRange).cast()) } != 0)
            .then_some(range)
    }
    fn select(&self, range: CFRange) -> bool {
        let value = range.value();
        !value.0.is_null() && self.set("AXSelectedTextRange", value.0)
    }
    /// An attribute of a part of the element's text.
    fn of_range(&self, name: &str, range: CFRange) -> Option<Cf> {
        let (key, range) = (cfstr(name), range.value());
        if range.0.is_null() {
            return None;
        }
        let mut value: CFTypeRef = null();
        let error = unsafe { (api().ax_parameter)((self.0).0, key.0, range.0, &mut value) };
        (error == 0 && !value.is_null()).then(|| Cf(value))
    }
    /// Where a part of a static text is on screen.
    fn bounds(&self, range: CFRange) -> Option<Rect> {
        let value = self.of_range("AXBoundsForRange", range)?;
        let mut place = CGRect::default();
        (unsafe { (api().ax_value)(value.0, AX_RECT, (&mut place as *mut CGRect).cast()) } != 0)
            .then_some(Rect {
                x: place.origin.x,
                y: place.origin.y,
                width: place.size.width,
                height: place.size.height,
            })
    }
    /// The text of a number field, whose value is a number that was rounded.
    fn number_text(&self) -> Option<String> {
        let length = self.number("AXNumberOfCharacters")? as CFIndex;
        let whole = CFRange {
            location: 0,
            length: length.clamp(0, 4096),
        };
        self.of_range("AXStringForRange", whole)
            .and_then(|text| string(text.0))
            .filter(|text| !text.is_empty())
    }
    /// Whether the page or the browser still has this element.
    fn lives(&self) -> bool {
        self.role().is_some()
    }
    fn perform(&self, action: &str) -> i32 {
        let key = cfstr(action);
        unsafe { (api().ax_perform)((self.0).0, key.0) }
    }
    fn hash(&self) -> u64 {
        unsafe { (api().cf_hash)((self.0).0) as u64 }
    }
    /// A Boolean attribute, which Chromium answers as a Boolean or a
    /// number.
    fn boolean(&self, name: &str) -> Option<bool> {
        let value = self.attribute(name)?;
        let a = api();
        unsafe {
            if (a.cf_type)(value.0) == (a.cf_boolean_type)() {
                return Some((a.cf_boolean)(value.0) != 0);
            }
        }
        number(value.0).map(|number| number != 0.0)
    }
    fn number(&self, name: &str) -> Option<f64> {
        self.attribute(name).and_then(|value| number(value.0))
    }
    fn pid(&self) -> Option<i32> {
        let mut pid = 0;
        (unsafe { (api().ax_pid)((self.0).0, &mut pid) } == 0).then_some(pid)
    }
    fn same(&self, other: &Ax) -> bool {
        unsafe { (api().cf_equal)((self.0).0, (other.0).0) != 0 }
    }
    /// Whether `ancestor` is this element or encloses it.
    fn within(&self, ancestor: &Ax) -> bool {
        let mut current = self.retain();
        for _ in 0..96 {
            if current.same(ancestor) {
                return true;
            }
            match current.element("AXParent") {
                Some(parent) => current = parent,
                None => return false,
            }
        }
        false
    }
}
impl Node for Ax {
    fn role(&self) -> Option<String> {
        self.text("AXRole")
    }
    fn subrole(&self) -> Option<String> {
        self.text("AXSubrole")
    }
    fn name(&self) -> String {
        ["AXTitle", "AXDescription", "AXPlaceholderValue"]
            .iter()
            .find_map(|key| self.text(key).filter(|text| !text.trim().is_empty()))
            .unwrap_or_default()
    }
    fn frame(&self) -> Option<Rect> {
        let position = self.attribute("AXPosition")?;
        let size = self.attribute("AXSize")?;
        let mut point = CGPoint::default();
        let mut extent = CGSize::default();
        unsafe {
            if (api().ax_value)(position.0, AX_POINT, (&mut point as *mut CGPoint).cast()) == 0
                || (api().ax_value)(size.0, AX_SIZE, (&mut extent as *mut CGSize).cast()) == 0
            {
                return None;
            }
        }
        Some(Rect {
            x: point.x,
            y: point.y,
            width: extent.width,
            height: extent.height,
        })
    }
    fn checked(&self) -> Option<bool> {
        let value = self.attribute("AXValue")?;
        let a = api();
        unsafe {
            if (a.cf_type)(value.0) == (a.cf_boolean_type)() {
                return Some((a.cf_boolean)(value.0) != 0);
            }
            if (a.cf_type)(value.0) == (a.cf_number_type)() {
                let mut number = 0i64;
                if (a.cf_number)(value.0, NUMBER_SINT64, (&mut number as *mut i64).cast()) != 0 {
                    return Some(number == 1);
                }
            }
        }
        None
    }
    fn url(&self) -> Option<String> {
        let value = self.attribute("AXURL")?;
        let a = api();
        unsafe {
            if (a.cf_type)(value.0) == (a.cf_url_type)() {
                // Get rule: the string belongs to the URL.
                return string((a.cf_url_string)(value.0));
            }
        }
        string(value.0)
    }
    fn clone_handle(&self) -> Self {
        self.retain()
    }
    fn value_text(&self) -> Option<String> {
        self.text("AXValue").or_else(|| {
            (self.role().as_deref() == Some("AXIncrementor"))
                .then(|| self.number_text())
                .flatten()
        })
    }
    fn value_number(&self) -> Option<f64> {
        self.number("AXValue").or_else(|| {
            self.boolean("AXValue")
                .map(|value| if value { 1.0 } else { 0.0 })
        })
    }
    fn limit(&self) -> Option<f64> {
        self.number("AXMaxValue")
    }
    fn value_shown(&self) -> Option<String> {
        self.text("AXValueDescription")
    }
    /// Chromium exposes a heading's level as the 0-based disclosure level.
    fn level(&self) -> Option<u32> {
        self.number("AXDisclosureLevel")
            .filter(|level| (0.0..9.0).contains(level))
            .map(|level| level as u32 + 1)
    }
    fn enabled(&self) -> Option<bool> {
        self.boolean("AXEnabled")
    }
    fn focused(&self) -> Option<bool> {
        self.boolean("AXFocused")
    }
    fn loaded(&self) -> Option<bool> {
        self.boolean("AXLoaded")
    }
    fn key_equivalent(&self) -> Option<(String, i64)> {
        let character = self.text("AXMenuItemCmdChar")?;
        // A mask that could not be read (an accessibility timeout) is no
        // key equivalent, never 0, which means Command alone.
        let modifiers = self.number("AXMenuItemCmdModifiers")? as i64;
        Some((character, modifiers))
    }
    fn identifier(&self) -> Option<String> {
        self.text("AXIdentifier")
    }
    fn dom_id(&self) -> Option<String> {
        self.text("AXDOMIdentifier")
    }
    fn classes(&self) -> Vec<String> {
        self.attribute("AXDOMClassList")
            .map(|list| members(&list))
            .unwrap_or_default()
            .iter()
            .filter_map(|class| string(class.0))
            .collect()
    }
    fn children(&self) -> Vec<Self> {
        self.elements("AXChildren")
    }
    fn selected(&self) -> Option<bool> {
        self.boolean("AXSelected")
    }
    /// Chromium answers "not expanded" for every element, so only one that
    /// lists the attribute has a closed state.
    fn expanded(&self) -> Option<bool> {
        self.boolean("AXExpanded")
            .filter(|open| *open || self.lists(api().ax_attributes, "AXExpanded"))
    }
    fn modal(&self) -> bool {
        self.boolean("AXModal") == Some(true)
    }
    fn default_button(&self) -> Option<Self> {
        self.element("AXDefaultButton")
    }
    fn cancel_button(&self) -> Option<Self> {
        self.element("AXCancelButton")
    }
}

fn system() -> Ax {
    Ax(Cf(unsafe { (api().ax_system)() }))
}

/// What is left of `most` before an action's deadline.
fn left(until: Instant, most: Duration) -> Duration {
    most.min(until.saturating_duration_since(Instant::now()))
}

/// The answer when an action's deadline passed before a step could finish.
/// `done` says what was or was not sent.
fn out_of_time(done: &str) -> Error {
    Error::new(
        408,
        format!(
            "The browser answered too slowly for this action to finish within its 25 seconds. {done}"
        )
        .trim_end(),
    )
    .with_code(Code::Timeout)
}

/// Adds to a failure of a step before the first event that nothing was sent,
/// unless it says so itself.
fn unsent(error: Error) -> Error {
    let said = ["o input was sent", "othing was sent"]
        .iter()
        .any(|said| error.message.contains(said));
    if said {
        error
    } else {
        error.with_note(" No input was sent.")
    }
}

/// One input at a time on this machine: it moves the shared pointer.
struct InputLock(std::fs::File);
impl InputLock {
    /// Waits for another session's input to finish, but never past the
    /// action's own deadline.
    fn acquire_until(deadline: Instant) -> Result<Self> {
        use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
        let path = format!("/tmp/origin-trace-input-{}.lock", unsafe { libc::getuid() });
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Self(file));
            }
            if Instant::now() >= deadline {
                return Err(Error::new(
                    503,
                    "Another session is sending input. Retry explicitly; no input was sent.",
                )
                .with_code(Code::ResourceLimit));
            }
            sleep(Duration::from_millis(100));
        }
    }
}
impl Drop for InputLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn application(pid: i32) -> Ax {
    Ax(Cf(unsafe { (api().ax_application)(pid) }))
}

fn browser(pid: i32) -> Result<(Ax, Ax)> {
    let app = application(pid);
    // Chromium builds its web accessibility tree only for a client that
    // reads the application's role. It refuses AXManualAccessibility, which
    // is Electron's request.
    let _ = app.role();
    // For such a client alone it leaves out what is checked and which
    // controls can be pressed, and ignores a press sent to one. It adds them
    // for a client that asks for this attribute, as a screen reader does. It
    // answers the request with an error and carries it out all the same.
    if app.boolean("AXEnhancedUserInterface") != Some(true) {
        app.set_true("AXEnhancedUserInterface");
    }
    // A dialog is a window of its own and takes the focus. The page and the
    // tabs are in the main window behind it.
    let focused = app.element("AXFocusedWindow");
    let standard = focused
        .as_ref()
        .is_some_and(|window| window.subrole().as_deref() == Some("AXStandardWindow"));
    let window = if standard {
        focused
    } else {
        app.element("AXMainWindow").or(focused)
    };
    let window = window
        .or_else(|| tabs::elsewhere(pid))
        .ok_or_else(|| lost("The capture browser has no open window."))?;
    Ok((app, window))
}

/// The first controls of a page, enough to tell whether one can be pressed.
fn pressable(page: &Ax, deadline: Instant) -> Option<bool> {
    let (listing, nodes) = collect(page.retain(), Some(deadline))?;
    let mut found = None;
    for (element, node) in listing.elements.iter().zip(&nodes) {
        if ["button", "link", "checkbox", "radio", "popup"].contains(&element.role)
            && !element.state.disabled
        {
            if node.lists(api().ax_actions, "AXPress") {
                return Some(true);
            }
            found = Some(false);
        }
    }
    found
}

/// Waits, once per browser, until the page's controls carry the state that
/// `browser` asked for: Chromium takes about two seconds to add it. A page
/// without controls has no state to wait for.
fn await_state(pid: i32, page: &Ax, until: Option<Instant>) {
    static READY: std::sync::Mutex<Option<i32>> = std::sync::Mutex::new(None);
    let ready = || {
        READY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    };
    if *ready() == Some(pid) {
        return;
    }
    let limit = Instant::now() + Duration::from_secs(5);
    let deadline = until.map_or(limit, |until| until.min(limit));
    loop {
        match pressable(page, deadline) {
            None => return,
            Some(true) => break,
            // Not asked again: a control whose state never comes says so.
            Some(false) if Instant::now() >= limit => break,
            Some(false) if Instant::now() >= deadline => return,
            Some(false) => sleep(left(deadline, Duration::from_millis(200))),
        }
    }
    *ready() = Some(pid);
}

/// The tab's web page. Its tree can take a moment to appear the first
/// time it is requested, so it is looked for up to three seconds, never past
/// an action's deadline `until`. A tab that shows something else for longer
/// than a page takes to replace it is not waited for.
fn page(app: &Ax, window: &Ax, until: Option<Instant>) -> Result<Ax> {
    let limit = Instant::now() + Duration::from_secs(3);
    let deadline = until.map_or(limit, |until| until.min(limit));
    let other = Instant::now() + Duration::from_millis(800);
    loop {
        if let Some(page) = find_page(window.retain(), Some(deadline)) {
            return Ok(page);
        }
        if until.is_some_and(|until| Instant::now() >= until) {
            return Err(out_of_time(""));
        }
        let state = crate::browser_page::read_window(window.retain(), Some(deadline))
            .sight(tabs::busy(app, deadline))
            .state;
        let waits = state == crate::browser_page::PageState::Loading;
        if Instant::now() >= if waits { deadline } else { other.min(deadline) } {
            return Err(lost(state.explained()));
        }
        sleep(Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())));
    }
}

/// The page's controls, read for up to four seconds and never past `until`.
/// A listing cut short by the deadline is not resolved against, so a name
/// is never matched in part of the page.
fn controls(page: &Ax, until: Instant) -> Result<(Listing, Vec<Ax>)> {
    let listing = collect(
        page.retain(),
        Some((Instant::now() + Duration::from_secs(4)).min(until)),
    );
    if Instant::now() >= until {
        return Err(out_of_time(""));
    }
    listing.ok_or_else(|| lost("The page has no position on screen."))
}

/// Whether this browser is the app in front. While its tab shows no page,
/// macOS cannot say which app has the focus, and only the browser itself says
/// that it is in front.
fn focused_app(pid: i32) -> bool {
    match system()
        .element("AXFocusedApplication")
        .and_then(|focused| focused.pid())
    {
        Some(front) => front == pid,
        None => application(pid).boolean("AXFrontmost") == Some(true),
    }
}

/// The keyboard focus is in this browser and inside its page, not in the
/// address bar, a browser dialog or a menu.
fn focus_in_page(pid: i32, page: &Ax) -> bool {
    focused_app(pid)
        && system()
            .element("AXFocusedUIElement")
            .is_some_and(|focused| focused.pid() == Some(pid) && focused.within(page))
}

/// The topmost element at a screen point, across all applications.
fn hit(point: (f64, f64)) -> Option<Ax> {
    let mut value: CFTypeRef = null();
    let error =
        unsafe { (api().ax_at)((system().0).0, point.0 as f32, point.1 as f32, &mut value) };
    (error == 0 && !value.is_null()).then(|| Ax(Cf(value)))
}

/// Brings the capture browser to the front and confirms it has the focus,
/// trying at most three times and never past `until`.
fn activate(app: &Ax, window: &Ax, pid: i32, until: Instant) -> Result<()> {
    for _ in 0..3 {
        if Instant::now() >= until {
            return Err(out_of_time(""));
        }
        app.set_true("AXFrontmost");
        let _ = window.perform("AXRaise");
        sleep(left(until, Duration::from_millis(250)));
        if focused_app(pid) {
            return Ok(());
        }
    }
    Err(lost(
        "The capture browser could not be brought to the front: another app keeps the focus. Ask the researcher to leave that app, then try again.",
    ))
}

/// The window server, which takes an action's events.
struct Quartz;
impl hands::Screen for Quartz {
    fn post(&mut self, event: &hands::Event) {
        use hands::What;
        let at = |(x, y): (f64, f64)| CGPoint { x, y };
        unsafe {
            let made = match &event.what {
                What::Key { code, down, text } => {
                    let made = (api().cg_key)(null(), *code, u8::from(*down));
                    if !text.is_empty() && !made.is_null() {
                        (api().cg_unicode)(made, text.len() as c_ulong, text.as_ptr());
                    }
                    made
                }
                What::Button { down, point, click } => {
                    let kind = if *down { LEFT_DOWN } else { LEFT_UP };
                    let made = (api().cg_mouse)(null(), kind, at(*point), 0);
                    if !made.is_null() {
                        (api().cg_field)(made, CLICK_STATE, *click);
                    }
                    made
                }
                What::Move { point } => (api().cg_mouse)(null(), MOUSE_MOVED, at(*point), 0),
                What::Wheel { dx, dy } => (api().cg_scroll)(null(), SCROLL_PIXELS, 2, -*dy, -*dx),
            };
            if !made.is_null() {
                // Always set: an event made without flags takes the ones that
                // are on at that moment.
                (api().cg_flags)(made, event.flags);
                (api().cg_post)(HID_TAP, made);
                (api().cf_release)(made);
            }
        }
    }
    fn flags(&self) -> u64 {
        unsafe { (api().cg_flags_state)(SESSION_STATE) }
    }
    fn pause(&mut self, milliseconds: u64) {
        sleep(Duration::from_millis(milliseconds));
    }
}
type Hands = hands::Hands<Quartz>;

fn pointer() -> (f64, f64) {
    unsafe {
        let event = (api().cg_event)(null());
        if event.is_null() {
            return (0.0, 0.0);
        }
        let point = (api().cg_location)(event);
        (api().cf_release)(event);
        (point.x, point.y)
    }
}

/// Registers this helper with the window server, once. Until a process is
/// registered, macOS answers no system-wide focus question, so every focus
/// check before an input would fail. Registering as a UI element also keeps a
/// later screenshot from registering it as a second Origin Trace in the Dock.
fn register() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        let current = ProcessSerial { high: 0, low: 2 };
        unsafe { (api().transform)(&current, UI_ELEMENT) };
    });
}

/// Loads the frameworks and checks Accessibility before any browser call.
fn ready() -> Result<()> {
    if API.get_or_init(load).is_none() {
        return Err(Error::conflict(
            "The macOS accessibility frameworks could not be loaded. Nothing was sent to the browser.",
        )
        .with_code(Code::DependencyUnavailable));
    }
    if unsafe { (api().ax_trusted)() } == 0 {
        return Err(untrusted());
    }
    register();
    unsafe {
        (api().ax_timeout)((system().0).0, 1.0);
    }
    Ok(())
}
