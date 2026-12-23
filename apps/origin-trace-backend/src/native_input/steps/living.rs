//! Whether an element that is still there is still the control that was named.
//! A list that keeps its elements and changes what they say, as many pages do,
//! makes "Delete" of the next row out of this one's "Save".
use super::aim::{Again, Mark};
use super::*;
use crate::browser_page::{Now, PageNode, reads_now, ref_name};

/// What an element is called in an answer: its role and, for a control, its
/// name, which every level may read. Other text of a page is never in it.
fn called(node: &PageNode) -> String {
    let role = node.kind.role();
    if node.kind.is_text() {
        format!("a {role}")
    } else if node.name.is_empty() {
        format!("a {role} without a name")
    } else {
        format!("the {role} \"{}\"", node.name)
    }
}

/// What has become of the element `number` names since the snapshot.
fn renamed(number: u64, was: &PageNode, now: Option<&PageNode>) -> String {
    let named = ref_name(number);
    let Some(now) = now else {
        return format!("{named} was {} and is no control any more.", called(was));
    };
    if was.kind.is_text() && now.kind == was.kind {
        return format!(
            "{named} is still a {}, but says something else now.",
            was.kind.role()
        );
    }
    let (was_called, is_called) = (called(was), called(now));
    if was_called != is_called {
        format!(
            "{named} was {was_called} and is {is_called} now: the page keeps the element and has changed what it is for."
        )
    } else if was.url != now.url {
        format!("{named} is still {is_called}, but leads to another address now.")
    } else {
        format!("{named} is still {is_called}, but the page has changed what it is.")
    }
}

impl<D: Desk> Scene<D> {
    /// Asks both, and looks for the control again when the page has dropped it
    /// or what told it apart.
    pub(super) fn check(&self, mark: &mut Mark<D::Node>, until: Instant) -> Result<()> {
        if !(self.is_told_apart(mark)? && self.is_itself(mark, false)?) {
            self.find_again(mark, until)?;
        }
        Ok(())
    }

    fn changed(&self, reason: String) -> Error {
        let next = match self.input {
            Input::Click { .. } | Input::Hover { .. } => {
                "Take a new snapshot and use a ref from it, or name the control by role and name (with nth when several match)."
            }
            _ => "Take a new snapshot and use a ref from it.",
        };
        Error::conflict(format!("{reason} {next}")).with_code(Code::StateConflict)
    }

    /// Whether `mark` still is what was named: false when it has left the page,
    /// or no longer has the role and the name that were asked for. What a ref
    /// names and the page has made another control of is refused.
    ///
    /// `clicked` is for a field that a click has just given the focus: some
    /// pages take the placeholder away then, which was all of its name.
    pub(super) fn is_itself(&self, mark: &Mark<D::Node>, clicked: bool) -> Result<bool> {
        match &mark.again {
            Again::Never(_) => Ok(true),
            Again::Named(target) => Ok(role_of(&mark.node)
                .is_some_and(|role| target.names(role, &control_name(&mark.node, role)))),
            Again::Ref(number) => {
                let Some(kept) = &mark.kept else {
                    return Ok(true);
                };
                match reads_now(&mark.node, &kept.was, || within(&mark.node)) {
                    Now::Same => Ok(true),
                    Now::Gone => Ok(false),
                    Now::Other(Some(now))
                        if clicked && now.kind == kept.was.kind && now.name.is_empty() =>
                    {
                        Ok(true)
                    }
                    Now::Other(now) => {
                        Err(self.changed(renamed(*number, &kept.was, now.as_deref())))
                    }
                }
            }
        }
    }

    /// Whether what told the control of a ref from others that read alike still
    /// stands beside it: false when the page has taken that out, and with
    /// something else in its place the ref is refused.
    pub(super) fn is_told_apart(&self, mark: &Mark<D::Node>) -> Result<bool> {
        let Some((kept, number)) = mark.kept.as_ref().zip(mark.number()) else {
            return Ok(true);
        };
        for (was, node) in &kept.beside {
            match reads_now(node, was, || within(node)) {
                Now::Same => {}
                Now::Gone => return Ok(false),
                Now::Other(_) => {
                    return Err(self.changed(format!(
                        "Several controls read like {0}, and what stood beside {0} and told it from them has changed since the snapshot, as when a list shows another row there.",
                        ref_name(number)
                    )));
                }
            }
        }
        Ok(true)
    }
}
