//! Resting the pointer on something, and what the page shows for it: a menu or
//! a hint that opens under the pointer.
use super::input::{Scene, place, report, within};
use super::snapshot::showing;
use super::*;
use crate::browser_page::{add_note, appeared, ref_name};

/// When the page is looked at again, from when the pointer arrived. Menus and
/// hints often wait for a moment before they open.
const LOOKS: [Duration; 3] = [
    Duration::from_millis(400),
    Duration::from_millis(900),
    Duration::from_millis(1800),
];

impl Scene {
    pub(super) fn hover_action(&mut self, target: Target, until: Instant) -> Result<Value> {
        let mut result = json!({"ok": true, "action": "hover"});
        let mut mark = self.target(target, &mut result, until).map_err(unsent)?;
        if matches!(
            within(&mark.node),
            Within::ClosedSelect | Within::OpenSelect
        ) {
            return Err(unsent(lost(
                "That is an option of a select, which macOS draws apart from the page.",
            )));
        }
        // Scrolled first, so that nothing else counts as having appeared.
        self.reach(&mut mark, until).map_err(unsent)?;
        let look = |scene: &Self| showing(scene.pid, &scene.app, &scene.window, &scene.page, until);
        let before = look(self).map_err(unsent)?;
        let point = self.aim(&mut mark, until).map_err(unsent)?;
        place(&mut result, point, self.viewport()?);
        let arrived = Instant::now();
        let mut new = Vec::new();
        for wait in LOOKS {
            sleep(left(until, wait.saturating_sub(arrived.elapsed())));
            new = appeared(&before, &look(self)?);
            if !new.is_empty() || Instant::now() >= until {
                break;
            }
        }
        let (controls, texts): (Vec<_>, Vec<_>) =
            new.iter().partition(|(_, node)| node.kind.actionable());
        result["appeared"] = controls
            .iter()
            .map(|(number, node)| {
                json!({"ref": ref_name(*number), "role": node.kind.role(), "name": node.name})
            })
            .collect();
        result["texts_appeared"] = json!(texts.len());
        report(
            &mut result,
            if new.is_empty() {
                Err("The pointer lies on it, and no new link, control or text was seen. What is only drawn differently shows in get_browser_screenshot.".into())
            } else {
                Ok(())
            },
        );
        if let Some(note) = mark.note() {
            add_note(&mut result, note);
        }
        Ok(result)
    }
}
