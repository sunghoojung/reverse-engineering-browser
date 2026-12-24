//! What the steps of an input ask of the browser, answered through macOS.
use super::dialog::{covers, open_dialogs};
use super::*;
use crate::browser_page::{Dialog, Own, read_dialog};
use crate::native_input::steps::{Desk, Showing, refs::Kept};

impl Live for Ax {
    fn same(&self, other: &Self) -> bool {
        unsafe { (api().cf_equal)((self.0).0, (other.0).0) != 0 }
    }
    fn parent(&self) -> Option<Self> {
        self.element("AXParent")
    }
    fn selection(&self) -> Option<(usize, usize)> {
        let value = self.attribute("AXSelectedTextRange")?;
        let mut range = CFRange::default();
        (unsafe { (api().ax_value)(value.0, AX_RANGE, (&mut range as *mut CFRange).cast()) } != 0)
            .then_some((range.location.max(0) as usize, range.length.max(0) as usize))
    }
    fn select(&self, length: usize) {
        let whole = CFRange {
            location: 0,
            length: length as CFIndex,
        };
        let value = whole.value();
        if !value.0.is_null() {
            self.set("AXSelectedTextRange", value.0);
        }
    }
    fn character(&self, at: usize) -> Option<Rect> {
        let character = CFRange {
            location: at as CFIndex,
            length: 1,
        };
        let value = self.of_range("AXBoundsForRange", character)?;
        let mut place = CGRect::default();
        (unsafe { (api().ax_value)(value.0, AX_RECT, (&mut place as *mut CGRect).cast()) } != 0)
            .then_some(Rect {
                x: place.origin.x,
                y: place.origin.y,
                width: place.size.width,
                height: place.size.height,
            })
    }
    fn reveal(&self) -> bool {
        self.perform("AXScrollToVisible") != AX_ACTION_UNSUPPORTED
    }
    fn press(&self) -> bool {
        self.perform("AXPress") == AX_SUCCESS
    }
    fn take_focus(&self) {
        self.set_true("AXFocused");
    }
}

/// The capture browser and the window an input is for.
pub(super) struct Mac {
    pub pid: i32,
    pub app: Ax,
    pub window: Ax,
}

impl Desk for Mac {
    type Node = Ax;
    type Screen = Quartz;

    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep(&self, time: Duration) {
        sleep(time);
    }
    fn pointer(&self) -> (f64, f64) {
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
    fn owns(&self, node: &Ax) -> bool {
        node.pid() == Some(self.pid)
    }
    fn hit(&self, point: (f64, f64)) -> Option<Ax> {
        let mut value: CFTypeRef = null();
        let error =
            unsafe { (api().ax_at)((system().0).0, point.0 as f32, point.1 as f32, &mut value) };
        (error == 0 && !value.is_null()).then(|| Ax(Cf(value)))
    }
    fn in_front(&self) -> bool {
        focused_app(self.pid)
    }
    fn focused(&self) -> Option<Ax> {
        system().element("AXFocusedUIElement")
    }
    fn busy(&self) -> Option<bool> {
        let deadline = Instant::now() + Duration::from_secs(1);
        tabs::busy(&self.app, &self.window, true, deadline)
    }
    fn dialogs(&self) -> Vec<(Dialog<Ax>, Ax)> {
        open_dialogs(&self.app, &self.window)
    }
    fn dialog_in(&self, window: &Ax) -> Option<Dialog<Ax>> {
        // A sheet is part of the window it holds; the others are windows.
        read_dialog(window, &[]).filter(|dialog| {
            matches!(dialog.own, Some(Own::Sheet { .. }))
                || self
                    .app
                    .elements("AXWindows")
                    .iter()
                    .any(|open| open.same(window))
        })
    }
    fn raise(&self, window: &Ax, until: Instant) -> Result<()> {
        activate(&self.app, window, self.pid, until)
    }
    fn covers(&self, dialog: &Dialog<Ax>, on: &Ax) -> bool {
        covers(dialog, on, &self.window)
    }
    fn kept(&self, number: u64) -> Result<Kept<Ax>> {
        super::snapshot::kept(self.pid, number)
    }
    fn again(
        &self,
        number: u64,
        page: &Ax,
        place: Option<Rect>,
        until: Instant,
    ) -> Result<Kept<Ax>> {
        super::snapshot::again(self.pid, number, page, place, until)
    }
    fn ref_of(&self, node: &Ax) -> Option<u64> {
        super::snapshot::ref_of(self.pid, node)
    }
    fn showing(&self, page: &Ax, until: Instant) -> Result<Showing> {
        super::snapshot::showing(self, page, until)
    }
}
