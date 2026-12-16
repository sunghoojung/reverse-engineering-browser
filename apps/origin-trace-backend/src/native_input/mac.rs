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

mod input;
mod snapshot;
mod tabs;

pub use input::act;
pub use snapshot::{screen_layout, snapshot};
pub use tabs::{
    close_tab, history, navigation_finish, navigation_start, page_loaded, switch_tab, tabs,
};

type CFTypeRef = *const c_void;
type CFIndex = isize;
const UTF8: u32 = 0x0800_0100;
const AX_POINT: u32 = 1;
const AX_SIZE: u32 = 2;
const NUMBER_SINT64: CFIndex = 4;
const HID_TAP: u32 = 0;
const MOUSE_MOVED: u32 = 5;
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const CLICK_STATE: u32 = 1;
const SCROLL_PIXELS: u32 = 0;
const ESCAPE: u16 = 53;
const NUMBER_FLOAT64: CFIndex = 6;
const KEY_A: u16 = 0;
const BACKSPACE: u16 = 51;
const ENTER: u16 = 36;
const FLAG_COMMAND: u64 = 0x0010_0000;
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
struct CFRange {
    location: CFIndex,
    length: CFIndex,
}

/// The framework entry points this module uses, resolved with `dlsym`.
struct Api {
    boolean_true: CFTypeRef,
    ax_trusted: unsafe extern "C" fn() -> u8,
    ax_application: unsafe extern "C" fn(i32) -> CFTypeRef,
    ax_system: unsafe extern "C" fn() -> CFTypeRef,
    ax_copy: unsafe extern "C" fn(CFTypeRef, CFTypeRef, *mut CFTypeRef) -> i32,
    ax_set: unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef) -> i32,
    ax_perform: unsafe extern "C" fn(CFTypeRef, CFTypeRef) -> i32,
    ax_pid: unsafe extern "C" fn(CFTypeRef, *mut i32) -> i32,
    ax_timeout: unsafe extern "C" fn(CFTypeRef, f32) -> i32,
    ax_at: unsafe extern "C" fn(CFTypeRef, f32, f32, *mut CFTypeRef) -> i32,
    ax_value: unsafe extern "C" fn(CFTypeRef, u32, *mut c_void) -> u8,
    cg_event: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef,
    cg_location: unsafe extern "C" fn(CFTypeRef) -> CGPoint,
    cg_mouse: unsafe extern "C" fn(CFTypeRef, u32, CGPoint, u32) -> CFTypeRef,
    cg_key: unsafe extern "C" fn(CFTypeRef, u16, u8) -> CFTypeRef,
    cg_unicode: unsafe extern "C" fn(CFTypeRef, c_ulong, *const u16),
    cg_scroll: unsafe extern "C" fn(CFTypeRef, u32, u32, i32, ...) -> CFTypeRef,
    cg_field: unsafe extern "C" fn(CFTypeRef, u32, i64),
    cg_flags: unsafe extern "C" fn(CFTypeRef, u64),
    cg_post: unsafe extern "C" fn(u32, CFTypeRef),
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
            ax_set: f!("AXUIElementSetAttributeValue"),
            ax_perform: f!("AXUIElementPerformAction"),
            ax_pid: f!("AXUIElementGetPid"),
            ax_timeout: f!("AXUIElementSetMessagingTimeout"),
            ax_at: f!("AXUIElementCopyElementAtPosition"),
            ax_value: f!("AXValueGetValue"),
            cg_event: f!("CGEventCreate"),
            cg_location: f!("CGEventGetLocation"),
            cg_mouse: f!("CGEventCreateMouseEvent"),
            cg_key: f!("CGEventCreateKeyboardEvent"),
            cg_unicode: f!("CGEventKeyboardSetUnicodeString"),
            cg_scroll: f!("CGEventCreateScrollWheelEvent"),
            cg_field: f!("CGEventSetIntegerValueField"),
            cg_flags: f!("CGEventSetFlags"),
            cg_post: f!("CGEventPost"),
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
    let a = api();
    unsafe {
        if value.is_null() || (a.cf_type)(value) != (a.cf_string_type)() {
            return None;
        }
        let length = (a.cf_length)(value).min(4096);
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
    fn set_true(&self, name: &str) -> bool {
        let key = cfstr(name);
        unsafe { (api().ax_set)((self.0).0, key.0, api().boolean_true) == 0 }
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
        self.text("AXValue")
    }
    fn value_number(&self) -> Option<f64> {
        self.number("AXValue").or_else(|| {
            self.boolean("AXValue")
                .map(|value| if value { 1.0 } else { 0.0 })
        })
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
    fn children(&self) -> Vec<Self> {
        let Some(array) = self.attribute("AXChildren") else {
            return Vec::new();
        };
        let a = api();
        unsafe {
            if (a.cf_type)(array.0) != (a.cf_array_type)() {
                return Vec::new();
            }
            (0..(a.cf_count)(array.0).min(4096))
                .map(|index| (a.cf_at)(array.0, index))
                .filter(|child| !child.is_null())
                .map(|child| Ax(Cf((a.cf_retain)(child))))
                .collect()
        }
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
        ),
    )
    .with_code(Code::Timeout)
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

fn browser(pid: i32) -> Result<(Ax, Ax)> {
    let app = Ax(Cf(unsafe { (api().ax_application)(pid) }));
    // Chromium builds its web accessibility tree only for a client that
    // reads the application's role. It refuses AXManualAccessibility, which
    // is Electron's request.
    let _ = app.role();
    let window = app
        .element("AXFocusedWindow")
        .or_else(|| app.element("AXMainWindow"))
        .ok_or_else(|| lost("The capture browser has no open window. No input was sent."))?;
    Ok((app, window))
}

/// The tab's web page. Its tree can take a moment to appear the first
/// time it is requested, so it is looked for up to three seconds, never past
/// an action's deadline `until`.
fn page(window: &Ax, until: Option<Instant>) -> Result<Ax> {
    let limit = Instant::now() + Duration::from_secs(3);
    let deadline = until.map_or(limit, |until| until.min(limit));
    loop {
        if let Some(page) = find_page(window.retain(), Some(deadline)) {
            return Ok(page);
        }
        if until.is_some_and(|until| Instant::now() >= until) {
            return Err(out_of_time("No input was sent."));
        }
        if Instant::now() >= deadline {
            return Err(lost(
                "The capture browser's tab shows no HTTP(S) page. Open one with open_url. No input was sent.",
            ));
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
        return Err(out_of_time("No input was sent."));
    }
    listing.ok_or_else(|| lost("The page has no position on screen. No input was sent."))
}

fn focused_app(pid: i32) -> bool {
    system()
        .element("AXFocusedApplication")
        .and_then(|focused| focused.pid())
        == Some(pid)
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
            return Err(out_of_time("No input was sent."));
        }
        app.set_true("AXFrontmost");
        let _ = window.perform("AXRaise");
        sleep(left(until, Duration::from_millis(250)));
        if focused_app(pid) {
            return Ok(());
        }
    }
    Err(lost(
        "The capture browser could not be brought to the front. No input was sent.",
    ))
}

fn post(event: CFTypeRef) {
    if !event.is_null() {
        unsafe {
            (api().cg_post)(HID_TAP, event);
            (api().cf_release)(event);
        }
    }
}
fn mouse(kind: u32, point: (f64, f64), clicks: i64) {
    unsafe {
        let event = (api().cg_mouse)(
            null(),
            kind,
            CGPoint {
                x: point.0,
                y: point.1,
            },
            0,
        );
        if clicks > 0 && !event.is_null() {
            (api().cg_field)(event, CLICK_STATE, clicks);
        }
        post(event);
    }
}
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
fn move_to(point: (f64, f64)) {
    for step in path(pointer(), point, 14) {
        mouse(MOUSE_MOVED, step, 0);
        sleep(Duration::from_millis(12));
    }
}
fn key(code: u16, text: Option<&[u16]>) {
    key_with(code, text, 0);
}
/// A key with modifier flags; only Command-A (select all in a field)
/// uses one.
fn key_with(code: u16, text: Option<&[u16]>, flags: u64) {
    for down in [1u8, 0] {
        unsafe {
            let event = (api().cg_key)(null(), code, down);
            if let Some(text) = text
                && !event.is_null()
            {
                (api().cg_unicode)(event, text.len() as c_ulong, text.as_ptr());
            }
            if flags != 0 && !event.is_null() {
                (api().cg_flags)(event, flags);
            }
            post(event);
        }
        sleep(Duration::from_millis(18));
    }
}

/// The element under `point` must be this browser's and inside `scope`:
/// the named control, or the page for a point click.
fn hits(point: (f64, f64), pid: i32, scope: &Ax) -> bool {
    hit(point).is_some_and(|element| element.pid() == Some(pid) && element.within(scope))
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
