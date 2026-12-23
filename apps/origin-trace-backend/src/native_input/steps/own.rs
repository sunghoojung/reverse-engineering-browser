//! Cancelling a box of the browser's own that keeps input from the page. What
//! one of them asks is the researcher's to decide, so none is ever accepted.
use super::*;

impl<D: Desk> Scene<D> {
    /// Presses the box's own Cancel, and Escape when it stays open. The next
    /// question of the same kind can open as soon as this one closes, as for
    /// two downloads, so only the very box that was read is ever cancelled.
    pub fn cancel(
        &mut self,
        dialog: &Dialog<D::Node>,
        on: &D::Node,
        until: Instant,
    ) -> Result<Value> {
        let own = dialog
            .own
            .filter(|own| own.cancels())
            .ok_or_else(|| lost("That dialog cannot be cancelled. Nothing was pressed."))?;
        let pressed = dialog.dismiss.as_ref().is_some_and(Live::press);
        let mut closed = pressed && self.closes(dialog, on, until, Duration::from_millis(1500));
        let mut escaped = false;
        if !closed {
            if !self.desk.in_front() {
                self.desk.raise(on, until)?;
            }
            // Wherever else the focus is, Escape is for that.
            escaped = self.key(&mut None, (ESCAPE, &[]), |scene, focus| {
                focus.within(&dialog.root) && scene.is_open(dialog, on)
            });
            closed = self.closes(dialog, on, until, Duration::from_secs(3));
        }
        let mut result = json!({
            "ok": closed,
            "action": "answer_dialog",
            "kind": dialog.kind.name(),
            "accepted": false,
            "confirmed": closed,
        });
        if closed {
            result["note"] = json!(own.cancelled());
        } else {
            result["unconfirmed"] = json!(if pressed || escaped {
                "Cancel was pressed, but the browser's box is still open. Ask the researcher to close it."
            } else {
                "The browser's box has no Cancel that can be pressed and does not have the keyboard focus, so nothing was pressed. Ask the researcher to close it."
            });
        }
        Ok(result)
    }

    /// Whether the box that was read is open, and not the next one.
    fn is_open(&self, dialog: &Dialog<D::Node>, on: &D::Node) -> bool {
        self.desk.dialog_in(on).is_some_and(|now| {
            let mut cancels = now.dismiss.iter().zip(&dialog.dismiss);
            now.root.same(&dialog.root) && cancels.all(|(now, was)| now.same(was))
        })
    }

    fn closes(
        &self,
        dialog: &Dialog<D::Node>,
        on: &D::Node,
        until: Instant,
        limit: Duration,
    ) -> bool {
        let deadline = self.desk.now() + self.left(until, limit);
        while self.is_open(dialog, on) {
            if self.desk.now() >= deadline {
                return false;
            }
            self.desk.sleep(Duration::from_millis(80));
        }
        true
    }
}
