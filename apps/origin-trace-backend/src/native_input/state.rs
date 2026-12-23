//! What a control is and the state it shows: which nodes are options of a
//! list, and whether a control is checked, selected, expanded or disabled.
use super::*;

/// The composite control a node sits in, which its own role does not say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Within {
    #[default]
    Page,
    /// A list box, whose options the browser reports as plain text.
    ListBox,
    OpenSelect,
    /// A closed select still reports its chosen option, which is its value
    /// and not something to act on.
    ClosedSelect,
    /// A date or time field, whose parts are its value and not fields of their
    /// own.
    DateField,
}

impl Within {
    /// What the children of a node with this role sit in.
    pub fn child<N: Node>(self, node: &N, role: &str, subrole: Option<&str>) -> Self {
        match role {
            // A list of content, such as `ul`, has a subrole.
            "AXList" if subrole.is_none() => Self::ListBox,
            "AXPopUpButton" if node.expanded() == Some(true) => Self::OpenSelect,
            "AXPopUpButton" => Self::ClosedSelect,
            "AXDateField" | "AXTimeField" => Self::DateField,
            // The list of a select and the groups of options in a list.
            "AXMenu" | "AXGroup" => self,
            _ => Self::Page,
        }
    }

    /// The short role of a control, or `None` for a node that is not one.
    pub fn control(self, role: &str, subrole: Option<&str>) -> Option<&'static str> {
        match (self, role) {
            (Self::ListBox, "AXStaticText") => Some(OPTION),
            (Self::ClosedSelect, "AXMenuItem") | (Self::DateField, "AXIncrementor") => None,
            _ => short_role(role, subrole),
        }
    }
}

/// A control's name. An option's is its text, which the browser reports as
/// its value.
pub(crate) fn control_name<N: Node>(node: &N, role: &str) -> String {
    clean_name(&whole_name(node, role))
}
/// The same as the page has it, uncut.
pub(crate) fn whole_name<N: Node>(node: &N, role: &str) -> String {
    let name = node.name();
    if name.trim().is_empty() && matches!(role, OPTION | "menuitem") {
        return node.value_text().unwrap_or(name);
    }
    name
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    No,
    Yes,
    Mixed,
    /// The browser did not say, which is not the same as unchecked.
    Unknown,
}

/// The state of one control. A part that does not apply to it is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub checked: Option<Checked>,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub disabled: bool,
}

impl State {
    pub(crate) fn read<N: Node>(node: &N, role: &str, within: Within) -> Self {
        let checked = || match node.value_number() {
            Some(1.0) => Checked::Yes,
            Some(2.0) => Checked::Mixed,
            Some(_) => Checked::No,
            None => match node.checked() {
                Some(true) => Checked::Yes,
                Some(false) => Checked::No,
                None => Checked::Unknown,
            },
        };
        Self {
            checked: match role {
                "checkbox" | "switch" | "radio" | "tab" => Some(checked()),
                // Only a menu item that can be checked has a number.
                "menuitem" => Some(checked()).filter(|checked| *checked != Checked::Unknown),
                _ => None,
            },
            selected: match role {
                "tab" | OPTION => node.selected(),
                "menuitem" if within == Within::OpenSelect => node.selected(),
                _ => None,
            },
            expanded: match role {
                "button" | "link" | "popup" | "combobox" | "menubutton" | "menuitem"
                | "disclosure" => node.expanded(),
                _ => None,
            },
            disabled: node.enabled() == Some(false),
        }
    }

    /// Adds the parts that apply to a control's JSON.
    pub fn write(&self, item: &mut Value) {
        match self.checked {
            None => {}
            Some(Checked::Unknown) => item["checked"] = Value::Null,
            Some(checked) => {
                item["checked"] = json!(checked == Checked::Yes);
                if checked == Checked::Mixed {
                    item["mixed"] = json!(true);
                }
            }
        }
        if let Some(selected) = self.selected {
            item["selected"] = json!(selected);
        }
        if let Some(expanded) = self.expanded {
            item["expanded"] = json!(expanded);
        }
        if self.disabled {
            item["disabled"] = json!(true);
        }
    }

    /// Whether a click shows in this state at all.
    pub(crate) fn shows_a_click(&self) -> bool {
        self.checked
            .is_some_and(|checked| checked != Checked::Unknown)
            || self.selected.is_some()
            || self.expanded.is_some()
    }

    /// Whether a click that found `before` took effect: the state changed,
    /// or a choice that a second click keeps is still the chosen one.
    pub(crate) fn answers(&self, before: &Self, role: &str) -> bool {
        self != before
            || matches!(role, "radio" | "tab" | OPTION)
                && (self.checked == Some(Checked::Yes) || self.selected == Some(true))
    }
}
