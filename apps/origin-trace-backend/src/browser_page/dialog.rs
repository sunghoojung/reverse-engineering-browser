//! The dialog a page opened (alert, confirm, prompt, or the question before
//! leaving), read from its own window, and which of its buttons accept and
//! dismiss it.
//!
//! The first three are drawn by Chromium in a window beside the page's, the
//! last is a macOS alert. A dialog of the browser's own, such as a permission
//! request, a sign-in or a request to open another app, is named and never
//! answered: only a dialog that names a document of the page as its source,
//! with a script dialog's parts and nothing more, counts as the page's.
use super::*;

/// Nodes read of one dialog; a script dialog has about twenty.
const DIALOG_NODES: usize = 400;
const MESSAGE_CHARS: usize = 2000;
/// Nodes searched for the page's frames, whose hosts a dialog can name.
const HOST_NODES: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
    BeforeUnload,
    /// The browser's own, which these tools do not answer.
    Browser,
}
impl DialogKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Alert => "alert",
            Self::Confirm => "confirm",
            Self::Prompt => "prompt",
            Self::BeforeUnload => "beforeunload",
            Self::Browser => "browser",
        }
    }
    /// Opened by the page's script, so it blocks the page until answered.
    pub fn is_from_page(self) -> bool {
        self != Self::Browser
    }
}

pub struct Dialog<N> {
    pub kind: DialogKind,
    /// The dialog's own heading, which names the document it came from.
    pub title: String,
    message: String,
    message_cut: bool,
    default_text: Option<String>,
    pub accept: Option<N>,
    pub dismiss: Option<N>,
    /// A prompt's text field.
    pub field: Option<N>,
    /// A macOS sheet on the browser's window, such as the question where to
    /// save a download. The window takes no click and no key until it closes.
    pub holds_window: bool,
    /// A macOS alert over the whole browser, such as the question about windows
    /// of an earlier crash. No window and no menu takes anything until it
    /// closes.
    pub holds_browser: bool,
}

impl<N> Dialog<N> {
    /// The message and a prompt's proposed answer are page text, so they are
    /// returned only with `page_text`, like a page's other text.
    pub fn document(&self, page_text: bool) -> Value {
        let mut document = json!({"kind": self.kind.name()});
        if !self.title.is_empty() {
            document["title"] = json!(self.title);
        }
        if self.holds_window {
            document["holds_window"] = json!(true);
        }
        if self.holds_browser {
            document["holds_browser"] = json!(true);
        }
        if page_text {
            document["message"] = json!(self.message);
            if self.message_cut {
                document["message_truncated"] = json!(true);
            }
            if let Some(text) = &self.default_text {
                document["default_text"] = json!(text);
            }
        }
        document
    }
}

/// `host:port` of the page and of each of its frames, as a dialog names
/// them.
pub fn page_hosts<N: Node>(page: N, deadline: Option<std::time::Instant>) -> Vec<String> {
    let mut hosts = Vec::new();
    let mut queue = std::collections::VecDeque::from([page]);
    let mut visited = 0;
    while let Some(node) = queue.pop_front() {
        visited += 1;
        if visited > HOST_NODES || native_input::expired(deadline) {
            break;
        }
        if node.role().as_deref() == Some("AXWebArea")
            && let Some(url) = node.url().and_then(|url| url::Url::parse(&url).ok())
            && let Some(host) = url.host_str()
        {
            let host = match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            };
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        queue.extend(node.children());
    }
    hosts
}

/// The parts of a dialog, in its own order.
struct Parts<N> {
    buttons: Vec<N>,
    fields: Vec<N>,
    texts: Vec<String>,
    headings: Vec<String>,
    /// A script dialog's message is always in a scroll area.
    scrolls: bool,
    /// Holds something a script dialog never does.
    foreign: bool,
}

fn parts<N: Node>(root: &N) -> Parts<N> {
    let mut parts = Parts {
        buttons: Vec::new(),
        fields: Vec::new(),
        texts: Vec::new(),
        headings: Vec::new(),
        scrolls: false,
        foreign: false,
    };
    let mut stack = root.children();
    stack.reverse();
    let mut visited = 0;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > DIALOG_NODES {
            parts.foreign = true;
            break;
        }
        match node.role().as_deref() {
            Some("AXButton") => {
                parts.buttons.push(node);
                continue;
            }
            Some("AXTextField") => {
                parts.foreign |= node.subrole().is_some();
                parts.fields.push(node);
                continue;
            }
            Some("AXStaticText") => parts.texts.extend(node.value_text()),
            Some("AXHeading") => {
                parts.headings.push(node.name());
                continue;
            }
            Some("AXScrollArea") => parts.scrolls = true,
            // The box that stops a page from opening more dialogs.
            Some("AXGroup" | "AXCheckBox") => {}
            _ => parts.foreign = true,
        }
        let mut children = node.children();
        children.reverse();
        stack.extend(children);
    }
    parts
}

/// The dialog `window` is or holds, or `None` for any other window. `hosts`
/// are the page's own, from `page_hosts`.
pub fn read_dialog<N: Node>(window: &N, hosts: &[String]) -> Option<Dialog<N>> {
    let children = window.children();
    let subrole = window.subrole();
    if subrole.as_deref() == Some("AXDialog") && window.modal() {
        return Some(app_alert(window));
    }
    if let Some(sheet) = children
        .iter()
        .find(|child| child.role().as_deref() == Some("AXSheet"))
    {
        return Some(Dialog {
            holds_window: true,
            ..browser_dialog(sheet.name(), Vec::new())
        });
    }
    if subrole.as_deref() == Some("AXStandardWindow") {
        return None;
    }
    let root = children.iter().find(|child| {
        matches!(
            child.subrole().as_deref(),
            Some("AXApplicationDialog" | "AXApplicationAlertDialog")
        )
    })?;
    let title = root.name();
    let mut parts = parts(root);
    let from_page = root.subrole().as_deref() == Some("AXApplicationDialog")
        && !parts.foreign
        && parts.scrolls
        && parts.headings == [title.as_str()]
        && hosts.iter().any(|host| title.contains(host.as_str()));
    let kind = match (from_page, parts.buttons.len(), parts.fields.len()) {
        (true, 1, 0) => DialogKind::Alert,
        (true, 2, 0) => DialogKind::Confirm,
        (true, 2, 1) => DialogKind::Prompt,
        _ => return Some(browser_dialog(title, parts.texts)),
    };
    // OK is the last button in the dialog's order and Cancel the one before
    // it, whatever language they are in.
    let accept = parts.buttons.pop();
    let field = parts.fields.pop();
    // A prompt's message is its field's name.
    let message = match &field {
        Some(field) => field.name(),
        None => parts.texts.join(" "),
    };
    let (message, message_cut) = native_input::clean_text(&message, MESSAGE_CHARS);
    Some(Dialog {
        kind,
        title: native_input::clean_name(&title),
        message,
        message_cut,
        default_text: field
            .as_ref()
            .and_then(Node::value_text)
            .map(|text| native_input::clean_text(&text, TEXT_CHARS).0),
        accept,
        dismiss: parts.buttons.pop(),
        field,
        holds_window: false,
        holds_browser: false,
    })
}

/// A macOS alert that holds the whole browser. Chromium asks before leaving
/// a page this way: two buttons, of which macOS names the default and the
/// cancelling one, and two lines of text.
fn app_alert<N: Node>(window: &N) -> Dialog<N> {
    let parts = parts(window);
    match (window.default_button(), window.cancel_button()) {
        (Some(accept), Some(dismiss))
            if parts.buttons.len() == 2 && parts.texts.len() == 2 && parts.fields.is_empty() =>
        {
            let (message, message_cut) =
                native_input::clean_text(&parts.texts.join(" "), MESSAGE_CHARS);
            Dialog {
                kind: DialogKind::BeforeUnload,
                title: String::new(),
                message,
                message_cut,
                default_text: None,
                accept: Some(accept),
                dismiss: Some(dismiss),
                field: None,
                holds_window: false,
                holds_browser: false,
            }
        }
        _ => Dialog {
            holds_browser: true,
            ..browser_dialog(window.name(), parts.texts)
        },
    }
}

/// What it asks is in its texts: a macOS alert has no title but "alert".
fn browser_dialog<N>(title: String, texts: Vec<String>) -> Dialog<N> {
    let (message, message_cut) = native_input::clean_text(&texts.join(" "), MESSAGE_CHARS);
    Dialog {
        kind: DialogKind::Browser,
        title: native_input::clean_name(&title),
        message,
        message_cut,
        default_text: None,
        accept: None,
        dismiss: None,
        field: None,
        holds_window: false,
        holds_browser: false,
    }
}
