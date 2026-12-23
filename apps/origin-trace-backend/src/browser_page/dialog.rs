//! The dialog a page opened (alert, confirm, prompt, or the question before
//! leaving), read from its own window, and which of its buttons accept and
//! dismiss it.
//!
//! The first three are drawn by Chromium in a window beside the page's, the
//! last is a macOS alert. A dialog of the browser's own, such as a permission
//! request, a sign-in or a request to open another app, is named and never
//! accepted: only a dialog that names a document of the page as its source,
//! with a script dialog's parts and nothing more, counts as the page's. What
//! one of the browser's own is (`Own`) says whether the page still takes input
//! and whether it can be cancelled.
use super::*;

/// Nodes read of one dialog; a script dialog has about twenty.
const DIALOG_NODES: usize = 400;
const MESSAGE_CHARS: usize = 2000;
/// Nodes searched for the page's frames, whose hosts a dialog can name.
const HOST_NODES: usize = 4000;
/// Nodes above the web page that is the print preview.
const PRINT_NODES: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
    BeforeUnload,
    /// The browser's own, which these tools never accept.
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

/// What a dialog of the browser's own is, as far as its parts tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Own {
    /// A question beside the page, such as a permission request. The page goes
    /// on and takes input under it.
    Question,
    /// A macOS sheet on the browser's window, such as the question where to
    /// save a download. The window takes no click and no key until it closes.
    Sheet { saves: bool },
    /// A macOS alert over the whole browser, such as the question about windows
    /// of an earlier crash. No window and no menu takes anything until it
    /// closes.
    Alert,
    /// The print preview, which `window.print()` opens over the page.
    Print,
    /// The question for a user name and a password a server asks with.
    SignIn,
    /// Any other, which may hold the page or not.
    Unknown,
}

impl Own {
    /// Whether a click or a key for the page is lost while this is open.
    pub fn blocks_input(self) -> Option<bool> {
        match self {
            Self::Question => Some(false),
            Self::Unknown => None,
            _ => Some(true),
        }
    }
    /// Whether `answer_dialog` with accept false closes it. Refusing a
    /// permission is a decision the browser remembers, so it is not one.
    pub fn cancels(self) -> bool {
        matches!(self, Self::Sheet { .. } | Self::Print | Self::SignIn)
    }
    /// What cancelling it did.
    pub fn cancelled(self) -> &'static str {
        match self {
            Self::Sheet { saves: true } => {
                "The browser's question where to save a file was cancelled, and the download with it. No file was saved."
            }
            Self::Print => "The print preview was closed, and nothing was printed.",
            Self::SignIn => {
                "The sign-in was cancelled. The tab shows what the server sends without one."
            }
            _ => "The browser's own box was cancelled.",
        }
    }
    /// What it is and what to do about it.
    pub fn explained(self) -> &'static str {
        match self {
            Self::Question => {
                "The browser asks the researcher, and the page goes on under it: clicks and keys still reach the page."
            }
            Self::Sheet { saves: true } => {
                "The browser asks where to save a file the page sent, and no click or key reaches the page until this closes. browser_action answer_dialog with accept false cancels it, and the download with it; saving the file is for the researcher."
            }
            Self::Sheet { saves: false } => {
                "The browser has a box of its own on this window, such as the one that picks a file for the page, and no click or key reaches the page until it closes. browser_action answer_dialog with accept false cancels it; answering it is for the researcher."
            }
            Self::Alert => {
                "An alert of the browser's own is over every window, and nothing reaches a page until it closes. browser_action press Escape closes some of them; otherwise ask the researcher to answer it."
            }
            Self::Print => {
                "The page opened the print preview, and no click or key reaches the page until it closes. browser_action answer_dialog with accept false closes it, and nothing is printed."
            }
            Self::SignIn => {
                "The server asks for a user name and a password, and the page does not show until this closes. Signing in is for the researcher. browser_action answer_dialog with accept false goes on without, to the page the server shows then."
            }
            Self::Unknown => {
                "This box is the browser's own. Whether the page takes input under it is not known; ask the researcher to answer it."
            }
        }
    }
}

pub struct Dialog<N> {
    pub kind: DialogKind,
    /// The box itself, which tells it from the next one of its kind.
    pub root: N,
    /// What one of the browser's own is.
    pub own: Option<Own>,
    /// The dialog's own heading, which names the document it came from.
    pub title: String,
    message: String,
    message_cut: bool,
    default_text: Option<String>,
    pub accept: Option<N>,
    pub dismiss: Option<N>,
    /// A prompt's text field.
    pub field: Option<N>,
    /// Where it lies, which the window it lies on repeats.
    frame: Option<Rect>,
}

/// Puts the dialogs that are open at once, in the order the windows came, into
/// the order they matter in: one of the page's, one that keeps input from the
/// page, a question beside it, and any other.
pub fn by_weight<N, W>(open: &mut [(Dialog<N>, W)]) {
    open.sort_by_key(|(dialog, _)| match dialog.own {
        None => 0,
        Some(own) if own.blocks_input() == Some(true) => 1,
        Some(Own::Question) => 2,
        Some(_) => 3,
    });
}

impl<N> Dialog<N> {
    /// The message and a prompt's proposed answer are page text, so they are
    /// returned only with `page_text`, like a page's other text.
    pub fn document(&self, page_text: bool) -> Value {
        let mut document = json!({"kind": self.kind.name()});
        if !self.title.is_empty() {
            document["title"] = json!(self.title);
        }
        match self.own {
            Some(Own::Sheet { .. }) => document["holds_window"] = json!(true),
            Some(Own::Alert) => document["holds_browser"] = json!(true),
            _ => {}
        }
        // One of the page's holds the page until it is answered.
        document["blocks_input"] = json!(self.own.map_or(Some(true), Own::blocks_input));
        if let Some(own) = self.own {
            document["note"] = json!(own.explained());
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
    /// Asks for a password.
    secret: bool,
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
        secret: false,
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
                let subrole = node.subrole();
                parts.secret |= subrole.as_deref() == Some("AXSecureTextField");
                parts.foreign |= subrole.is_some();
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
        // AppKit's name for its save panel. Its title is localized.
        let saves = sheet.identifier().as_deref() == Some("save-panel");
        return Some(Dialog {
            dismiss: sheet.cancel_button(),
            ..browser_dialog(Own::Sheet { saves }, sheet, Vec::new())
        });
    }
    if subrole.as_deref() == Some("AXStandardWindow") {
        return None;
    }
    let Some(root) = children.iter().find(|child| {
        matches!(
            child.subrole().as_deref(),
            Some("AXApplicationDialog" | "AXApplicationAlertDialog")
        )
    }) else {
        return children
            .iter()
            .find(|child| previews_print(*child))
            .map(|root| browser_dialog(Own::Print, root, Vec::new()));
    };
    let title = root.name();
    let mut parts = parts(root);
    let names_a_host = |text: &str| hosts.iter().any(|host| text.contains(host.as_str()));
    // "Open zoom.us?" has the parts of a confirm, and an app can be called
    // what its page's host is. Its button names the app again, and no button
    // of a script dialog names anything.
    let opens_an_app = parts
        .buttons
        .iter()
        .any(|button| names_a_host(&button.name()));
    let from_page = root.subrole().as_deref() == Some("AXApplicationDialog")
        && !parts.foreign
        && parts.scrolls
        && parts.headings == [title.as_str()]
        && names_a_host(&title)
        && !opens_an_app;
    let kind = match (from_page, parts.buttons.len(), parts.fields.len()) {
        (true, 1, 0) => DialogKind::Alert,
        (true, 2, 0) => DialogKind::Confirm,
        (true, 2, 1) => DialogKind::Prompt,
        _ => {
            let own = if root.subrole().as_deref() == Some("AXApplicationAlertDialog") {
                Own::Question
            } else if parts.secret {
                Own::SignIn
            } else {
                Own::Unknown
            };
            // A sign-in's last button signs in, and Cancel is before it.
            let cancel = (own == Own::SignIn && parts.buttons.len() == 2)
                .then(|| parts.buttons.swap_remove(0));
            return Some(Dialog {
                dismiss: cancel,
                ..browser_dialog(own, root, parts.texts)
            });
        }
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
        root: root.clone_handle(),
        own: None,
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
        frame: root.frame(),
    })
}

/// Whether `root` holds the print preview, a page of the browser's own.
fn previews_print<N: Node>(root: &N) -> bool {
    // Tooltips and menus are windows without a name.
    if root.name().trim().is_empty() {
        return false;
    }
    let mut queue = std::collections::VecDeque::from(root.children());
    for _ in 0..PRINT_NODES {
        let Some(node) = queue.pop_front() else {
            return false;
        };
        if node.role().as_deref() != Some("AXWebArea") {
            queue.extend(node.children());
        } else if node
            .url()
            .is_some_and(|url| url.starts_with("chrome://print/"))
        {
            return true;
        }
    }
    false
}

/// Whether a dialog that has a window of its own lies on `window`, which then
/// holds a group of the same name and place outside its page. The print
/// preview and a sign-in hold only the window they lie on.
pub fn lies_on<N: Node>(
    window: N,
    dialog: &Dialog<N>,
    deadline: Option<std::time::Instant>,
) -> bool {
    let mut queue = std::collections::VecDeque::from([(window, 0usize)]);
    let mut visited = 0;
    while let Some((node, depth)) = queue.pop_front() {
        visited += 1;
        if visited > 2000 || native_input::expired(deadline) {
            break;
        }
        let role = node.role();
        if role.as_deref() == Some("AXWebArea") {
            continue;
        }
        if role.as_deref() == Some("AXGroup")
            && node
                .frame()
                .is_some_and(|frame| Some(frame) == dialog.frame)
            && native_input::clean_name(&node.name()) == dialog.title
        {
            return true;
        }
        if depth < 30 {
            queue.extend(node.children().into_iter().map(|child| (child, depth + 1)));
        }
    }
    false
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
                root: window.clone_handle(),
                own: None,
                title: String::new(),
                message,
                message_cut,
                default_text: None,
                accept: Some(accept),
                dismiss: Some(dismiss),
                field: None,
                frame: window.frame(),
            }
        }
        _ => browser_dialog(Own::Alert, window, parts.texts),
    }
}

/// What it asks is in its texts: a macOS alert has no title but "alert".
fn browser_dialog<N: Node>(own: Own, root: &N, texts: Vec<String>) -> Dialog<N> {
    let (message, message_cut) = native_input::clean_text(&texts.join(" "), MESSAGE_CHARS);
    Dialog {
        kind: DialogKind::Browser,
        root: root.clone_handle(),
        own: Some(own),
        title: native_input::clean_name(&root.name()),
        message,
        message_cut,
        default_text: None,
        accept: None,
        dismiss: None,
        field: None,
        frame: root.frame(),
    }
}
