//! Resting the pointer on something, and what the page shows for it: a menu or
//! a hint that opens under the pointer.
use super::*;
use crate::browser_page::{add_note, appeared, ref_name};

/// When the page is looked at again, from when the pointer arrived. Menus and
/// hints often wait for a moment before they open.
const LOOKS: [Duration; 3] = [
    Duration::from_millis(400),
    Duration::from_millis(900),
    Duration::from_millis(1800),
];

impl<D: Desk> Scene<D> {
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
        let look = |scene: &Self| scene.desk.showing(&scene.page, until);
        let before = look(self).map_err(unsent)?;
        self.check(&mut mark, until).map_err(unsent)?;
        let from = self.desk.pointer();
        let mut aimed = self.aim(&mut mark, until);
        if aimed.is_err() && mark.unseen && self.use_surroundings(&mut mark)? {
            aimed = self.aim(&mut mark, until);
        }
        let (point, _) = aimed.map_err(|error| {
            if self.desk.pointer() == from {
                unsent(error)
            } else {
                error.with_note(" The pointer went there, so the page can have answered to it.")
            }
        })?;
        place(&mut result, point, self.viewport()?);
        let arrived = self.desk.now();
        let mut new = Vec::new();
        let mut cut = before.cut;
        for wait in LOOKS {
            let passed = self.desk.now().saturating_duration_since(arrived);
            self.desk
                .sleep(self.left(until, wait.saturating_sub(passed)));
            let after = look(self)?;
            cut |= after.cut;
            new = appeared(&before.nodes, &after.nodes);
            if !new.is_empty() || self.desk.now() >= until {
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
            if cut {
                // Two reads of a page that is cut do not end at the same place.
                Err("The pointer lies on it, but the page is too large to be read to its end, so what is listed as new can have been there before, and something new can be missing. The refs of what was not reached are gone: take a new snapshot before you use one.".into())
            } else if new.is_empty() {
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
