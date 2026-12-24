//! The browser's own tabs and popup windows, a tab's close button, and what
//! the page in front shows, never anything inside a page.
//!
//! A popup window (`window.open` with a size, as sign-in and payment pages
//! use) has a toolbar and no tab strip. It is listed after the tabs that were
//! open before it, so an agent switches to it, back to its opener and closes
//! it like a tab.
use super::*;

/// Tabs listed, and the bound on a tab index.
pub(super) const TABS: usize = 200;

/// One tab of a tab strip, in strip order.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    /// What the browser calls the tab: its page's title, and at times more
    /// (see `Titles`).
    pub label: String,
    /// Selected in its own window.
    pub selected: bool,
}

fn is_tab<N: Node>(node: &N) -> bool {
    node.role().as_deref() == Some("AXRadioButton")
        && node.subrole().as_deref() == Some("AXTabButton")
}

/// One browser window, read once: its tabs, and the page it shows.
pub struct View<N> {
    pub tabs: Vec<(Tab, N)>,
    /// Without tabs, a toolbar is what tells a popup window from a window
    /// that is not a page's, such as one of developer tools.
    toolbar: bool,
    /// The largest HTTP(S) web area, or else the largest other one.
    page: Option<N>,
    /// What the browser shows where a page would be.
    instead: Option<PageState>,
    address: Option<Address>,
    /// What the browser marks in the address bar, in its own words: that it
    /// blocked a popup, for one.
    marks: Vec<String>,
    /// The whole window was read. A part of one never says what is gone.
    complete: bool,
}

/// Reads a window outside every web page: the tab group with the most tabs
/// is its tab strip. A page's own tab lists are inside its web area, which
/// the search never enters, so they are never taken for browser tabs.
pub fn read_window<N: Node>(window: N, deadline: Option<std::time::Instant>) -> View<N> {
    let mut queue = std::collections::VecDeque::from([(window, 0usize)]);
    let mut visited = 0;
    let mut page: Option<((bool, f64), N)> = None;
    let mut view = View {
        tabs: Vec::new(),
        toolbar: false,
        page: None,
        instead: None,
        address: None,
        marks: Vec::new(),
        complete: true,
    };
    while let Some((node, depth)) = queue.pop_front() {
        visited += 1;
        if visited > 4000 || native_input::expired(deadline) {
            view.complete = false;
            break;
        }
        match node.role().unwrap_or_default().as_str() {
            "AXWebArea" => {
                let web = node.url().is_some_and(|url| is_web(&url));
                let area = node.frame().map_or(0.0, |frame| frame.width * frame.height);
                if page.as_ref().is_none_or(|(best, _)| (web, area) > *best) {
                    page = Some(((web, area), node));
                }
                continue;
            }
            "AXTabGroup" => {
                let tabs = tabs_in(&node);
                if tabs.len() > view.tabs.len() {
                    view.tabs = tabs;
                }
                continue;
            }
            "AXToolbar" => view.toolbar = true,
            "AXGroup" => match node.subrole().as_deref() {
                Some("AXApplicationDialog") => view.instead = view.instead.or(instead(&node)),
                Some("AXApplicationGroup") if view.address.is_none() => {
                    (view.address, view.marks) = address_bar(&node);
                }
                _ => {}
            },
            _ => {}
        }
        if depth < 30 {
            queue.extend(node.children().into_iter().map(|child| (child, depth + 1)));
        }
    }
    view.page = page.map(|(_, node)| node);
    view
}

/// Nodes read of the box in place of a page.
const INSTEAD_NODES: usize = 200;
/// The view class of the marks the browser puts in the address bar.
const MARK_CLASS: &str = "ContentSettingImageView";

/// What a dialog the browser draws in the page's window stands for: "Aw,
/// Snap!", which has only words, a picture and buttons, or a sign-in. Every
/// other one is a dialog over a page (`read_dialog`).
fn instead<N: Node>(dialog: &N) -> Option<PageState> {
    let mut queue = std::collections::VecDeque::from(dialog.children());
    for _ in 0..INSTEAD_NODES {
        let Some(node) = queue.pop_front() else {
            return Some(PageState::Crashed);
        };
        match node.role().as_deref() {
            Some("AXTextField") if node.subrole().as_deref() == Some("AXSecureTextField") => {
                return Some(PageState::SignIn);
            }
            Some("AXTextField") => {}
            Some("AXWebArea" | "AXScrollArea" | "AXPopUpButton" | "AXCheckBox") => return None,
            _ => {}
        }
        queue.extend(node.children());
    }
    None
}

/// The address field and the marks beside it, when `group` is the address bar.
fn address_bar<N: Node>(group: &N) -> (Option<Address>, Vec<String>) {
    let children = group.children();
    let address = children
        .iter()
        .find(|child| child.role().as_deref() == Some("AXTextField"))
        .map(|field| Address {
            text: field.value_text().unwrap_or_default(),
            focused: field.focused() == Some(true),
        });
    let marks = children
        .iter()
        .filter(|child| child.role().as_deref() == Some("AXButton"))
        .filter(|child| child.classes().iter().any(|class| class == MARK_CLASS))
        .map(|child| native_input::clean_name(&child.name()))
        .filter(|name| !name.is_empty())
        .collect();
    (address, marks)
}

impl<N: Node> View<N> {
    pub fn is_popup(&self) -> bool {
        self.tabs.is_empty() && self.toolbar
    }
    /// A window an agent can have in front: with tabs, or a popup.
    pub fn is_listed(&self) -> bool {
        self.toolbar || !self.tabs.is_empty()
    }
    pub fn is_complete(&self) -> bool {
        self.complete
    }
    /// `busy` is whether the tab this window shows loads something, read before
    /// the window was: an old page that is still up then cannot pass for one
    /// that nothing follows.
    pub fn sight(&self, busy: Option<bool>) -> Sight {
        let url = self.page.as_ref().and_then(Node::url);
        let web = url.as_deref().is_some_and(is_web);
        let loaded = web
            .then(|| self.page.as_ref().and_then(Node::loaded))
            .flatten();
        let state = match (url.as_deref(), self.instead) {
            _ if web && loaded == Some(true) && busy.is_none() => PageState::Unknown,
            _ if web && loaded == Some(true) && busy == Some(false) => PageState::Loaded,
            _ if web => PageState::Loading,
            (_, Some(instead)) => instead,
            // An error page and New Tab stay up while the next page is awaited.
            _ if busy == Some(true) => PageState::Loading,
            (Some(url), _) if url.starts_with("chrome-error:") => PageState::NetworkError,
            (Some(url), _) if !url.is_empty() && url != "about:blank" => PageState::BrowserPage,
            _ if busy == Some(false) => PageState::Blank,
            // A new tab is blank until its page arrives.
            _ => PageState::Unknown,
        };
        Sight {
            state,
            loaded,
            busy,
            document: self.page.as_ref().and_then(Node::identity),
            url: url
                .filter(|_| web)
                .map(|url| shown_url(&url, self.address.as_ref(), busy)),
        }
    }
}

/// What the tab that `window` shows is, or `None` when `deadline` came before
/// the whole window was read: a page that was not reached is not a blank tab.
pub fn look<N: Node>(
    window: N,
    busy: Option<bool>,
    deadline: Option<std::time::Instant>,
) -> Option<Sight> {
    let view = read_window(window, deadline);
    view.is_complete().then(|| view.sight(busy))
}

/// What followed a press of Back, Forward or Reload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Followed {
    Navigation,
    /// The page asks before it is left.
    Asked,
    /// Some tab requested a page, and nothing says that it was this one.
    Requested,
    Nothing,
}

/// Adds to a history command's result what followed it. The menu takes a
/// press under a window's box or for a page that ignores it as well, so the
/// press alone says nothing.
pub fn note_followed(result: &mut Value, before: Option<&Sight>, followed: Followed) {
    result["confirmed"] = json!(followed == Followed::Navigation);
    let own = before.is_none_or(|before| before.state == PageState::BrowserPage);
    let reason = match followed {
        Followed::Navigation => return,
        Followed::Asked => {
            "The menu item was pressed, and the page asks before it is left. dialog names it: answer it with browser_action answer_dialog, where accept true goes on."
        }
        Followed::Requested => {
            "The menu item was pressed, and the browser requested a page since, but the tab in front shows no other page and does not load, so another tab can have asked for it. Look with get_browser_snapshot before you go on."
        }
        Followed::Nothing if own && result["action"] == "reload" => {
            "The menu item was pressed. The tab shows one of the browser's own pages, whose loads are not recorded, so whether it loaded again is not known."
        }
        Followed::Nothing => {
            "The menu item was pressed, and no navigation followed: the tab still has the same page, and no page was requested. If the result names a dialog, that can hold the browser. Look with get_browser_snapshot before you go on."
        }
    };
    result["unconfirmed"] = json!(reason);
}

/// Follows a tab from the page it showed to the one it goes to. The old one
/// stays in front until the new one answers.
pub struct Arriving {
    before: Option<Sight>,
    /// The tab has shown something else since.
    left: bool,
}

impl Arriving {
    pub fn after(before: Option<Sight>) -> Self {
        Self {
            before,
            left: false,
        }
    }
    /// What the tab shows of the new page, once `now` says so. `answered` when
    /// its server did a moment ago: a page that loads again can look the same.
    pub fn see(&mut self, now: &Sight, answered: bool) -> Option<PageState> {
        let known = |sight: &Sight| sight.state != PageState::Unknown;
        let other = |before: &Sight| {
            before.moved(now) || known(before) && known(now) && before.state != now.state
        };
        self.left |= self.before.as_ref().is_none_or(other);
        let there = known(now) && now.state != PageState::Loading;
        ((self.left || answered) && there).then_some(now.state)
    }
}

/// Adds to a history command's result what the page it went to shows, and the
/// `dialog` open since. A page that failed did not work, though the browser
/// took the command. Chromium draws a crash as it draws a dialog over a page
/// that shows nothing yet, so an open dialog is not taken for a crash.
pub fn note_arrived(result: &mut Value, state: PageState, dialog: Option<Value>) {
    let state = match state {
        PageState::Crashed if dialog.is_some() => PageState::Loading,
        state => state,
    };
    result["page_state"] = json!(state.name());
    if state.failed() {
        result["ok"] = json!(false);
    }
    if state.stays() {
        result["note"] = json!(state.explained());
    } else if dialog.is_some() {
        result["note"] = json!(
            "A dialog opened with the page, and one of the page's holds it until browser_action answer_dialog answers it. dialog says which it is."
        );
    }
    if let Some(dialog) = dialog {
        result["dialog"] = dialog;
    }
}

/// One entry of the tab list: a tab, or a popup window.
pub struct Entry<N> {
    pub title: String,
    /// Selected in its own window. A popup window always is.
    pub selected: bool,
    /// Selected in the window in front, so the browser tools act on it.
    pub active: bool,
    pub popup: bool,
    /// The window's number in this list.
    pub window: usize,
    /// The page's address, for a selected tab.
    pub url: Option<String>,
    /// Whether it loads something, or `None` when nothing tells, as of a tab
    /// behind another one.
    pub loading: Option<bool>,
    /// The tab, or a popup's window.
    pub node: N,
    pub window_node: N,
}

/// Every tab and popup window of the browser, and what the one in front
/// shows.
pub struct Open<N> {
    pub entries: Vec<Entry<N>>,
    pub sight: Sight,
    /// What the browser marks in the address bar of the one in front.
    pub marks: Vec<String>,
}

/// One window as it was read, and whether the tab it shows loads something.
pub struct Window<N> {
    pub node: N,
    pub view: View<N>,
    pub busy: Option<bool>,
}

/// Lists the windows in the order given. `front` is the one that has the
/// focus.
pub fn open<N: Node>(windows: Vec<Window<N>>, front: usize, titles: &mut Titles) -> Open<N> {
    let mut entries = Vec::new();
    let mut sight = None;
    let mut marks = Vec::new();
    for (number, window) in windows.into_iter().enumerate() {
        let Window {
            node: window,
            view,
            busy,
        } = window;
        let in_front = number == front;
        let shown = view.sight(busy);
        let loading = shown.loading();
        let named = view.page.as_ref().map(Node::name).unwrap_or_default();
        if view.tabs.is_empty() {
            let title = match native_input::clean_name(&named) {
                title if title.is_empty() => native_input::clean_name(window_title(&window.name())),
                title => title,
            };
            entries.push(Entry {
                title,
                selected: true,
                active: in_front,
                popup: true,
                window: number,
                url: shown.url.clone(),
                loading,
                node: window.clone_handle(),
                window_node: window,
            });
        } else {
            for (tab, node) in view.tabs {
                if tab.selected {
                    titles.see(&named, &tab.label);
                }
                entries.push(Entry {
                    title: native_input::clean_name(&titles.of(&tab.label)),
                    selected: tab.selected,
                    active: in_front && tab.selected,
                    popup: false,
                    window: number,
                    url: shown.url.clone().filter(|_| tab.selected),
                    loading: loading.filter(|_| tab.selected),
                    node,
                    window_node: window.clone_handle(),
                });
            }
        }
        if in_front {
            sight = Some(shown);
            marks = view.marks;
        }
    }
    entries.truncate(TABS);
    Open {
        entries,
        sight: sight.unwrap_or(Sight::NONE),
        marks,
    }
}

/// A popup window's title without the browser's name after it.
fn window_title(name: &str) -> &str {
    name.rsplit_once(" - ")
        .filter(|(_, browser)| browser.starts_with("Brave"))
        .map_or(name, |(title, _)| title)
}

/// What an agent is told while a popup window is in front.
const POPUP: &str = "A popup window is in front, as sign-in and payment pages open one, and the browser tools act on it. switch_tab to another index goes back and leaves it open; close_tab closes it.";

impl<N> Open<N> {
    pub fn active(&self) -> Option<usize> {
        self.entries.iter().position(|entry| entry.active)
    }
    /// Which tab is in front, for an action's result.
    pub fn place(&self) -> Value {
        let active = self.active();
        let entry = active.map(|index| &self.entries[index]);
        let popup = entry.is_some_and(|entry| entry.popup);
        let mut place = json!({
            "active_index": active,
            "active_title": entry.map(|entry| entry.title.as_str()),
            "active_popup": popup,
            "tab_count": self.entries.len(),
        });
        if popup {
            place["note"] = json!(POPUP);
        }
        place
    }
    pub fn document(&self) -> Value {
        let mut document = self.place();
        document["ok"] = json!(true);
        document["tabs"] = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut item = json!({
                    "index": index,
                    "title": entry.title,
                    "active": entry.active,
                    "popup": entry.popup,
                    "window": entry.window,
                    "loading": entry.loading,
                });
                if let Some(url) = &entry.url {
                    item["url"] = json!(bounded_url(url));
                }
                item
            })
            .collect();
        document["url"] = json!(self.sight.url.as_deref().map(bounded_url));
        document["loaded"] = json!(self.sight.finished());
        document["page_state"] = json!(self.sight.state.name());
        note_marks(&mut document, &self.marks);
        document
    }
}

/// Adds to an input's result that the tabs changed while it ran, and which is in
/// front. A page or a popup that opened or closed is what a click or a key did,
/// whatever its control shows of it, but only one that was sent whole and is not
/// known to have failed. The tabs also change by a timer of a page.
pub fn note_tabs(result: &mut Value, place: Value) {
    if !place.is_object() {
        return;
    }
    if matches!(result["action"].as_str(), Some("click" | "press")) {
        if result["ok"] == true {
            result["confirmed"] = json!(true);
            if let Some(result) = result.as_object_mut() {
                result.remove("unconfirmed");
            }
        } else {
            add_note(
                result,
                "A tab opened or closed meanwhile, or another one came to the front.",
            );
        }
    }
    result["tabs_changed"] = json!(true);
    note_place(result, place);
}

/// Adds which tab is in front to an action's result.
pub fn note_place(result: &mut Value, place: Value) {
    if let Value::Object(place) = place {
        for (key, value) in place {
            match value.as_str() {
                Some(text) if key == "note" => add_note(result, text),
                _ => result[key.as_str()] = value,
            }
        }
    }
}

/// Adds a sentence to what a result's note says already.
pub fn add_note(result: &mut Value, text: &str) {
    result["note"] = json!(match result["note"].as_str() {
        Some(note) => format!("{note} {text}"),
        None => text.to_owned(),
    });
}

/// Adds what the browser marks in the address bar: the only sign of a popup it
/// blocked, for one.
pub fn note_marks(result: &mut Value, marks: &[String]) {
    if !marks.is_empty() {
        result["browser_marks"] = json!(marks);
    }
}

/// Adds to a result what a page that was just opened shows. One that failed
/// did not work, though its tab is open. `kept` is why the tab it was to
/// replace is still there, or why the new one was not seen.
pub fn note_opened(
    result: &mut Value,
    kept: Option<&str>,
    state: Option<PageState>,
    url: Option<&str>,
) {
    let shown = url.is_some();
    result["page_state"] = json!(state.map(PageState::name));
    result["url"] = json!(url.map(bounded_url));
    result["confirmed"] = json!(shown);
    if state.is_some_and(PageState::failed) {
        result["ok"] = json!(false);
    }
    if shown {
        return;
    }
    result["unconfirmed"] = json!(match (state, kept) {
        (Some(state), _) => format!("A tab opened for the URL. {}", state.explained()),
        (None, Some("dialog_open")) =>
            "A tab opened for the URL, but the page it was to replace asks before it is left and is in front again. Answer it with browser_action answer_dialog: accept true closes that page and shows the new one, accept false keeps both tabs.".to_owned(),
        (None, Some("new_tab_not_seen")) =>
            "The browser took the URL, but its tab was not seen to open. Call get_browser_tabs.".to_owned(),
        (None, Some("accessibility_unavailable" | "unsupported")) =>
            "The browser took the URL, but its tabs could not be read, so what the new one shows is not known.".to_owned(),
        _ => "A tab opened for the URL, but another one is in front now. Call get_browser_tabs.".to_owned(),
    });
}

/// Adds to a result that the page is paused in the debugger.
pub fn note_paused(result: &mut Value) {
    const PAUSED: &str = "A page is paused in the debugger and runs nothing until native_debugger_action resume, so what this action does there is still to come.";
    result["debugger_paused"] = json!(true);
    add_note(result, PAUSED);
}

/// Tabs directly in a tab group or in its groups, such as a tab group's
/// container, never inside a web area.
fn tabs_in<N: Node>(group: &N) -> Vec<(Tab, N)> {
    let mut tabs = Vec::new();
    let mut stack = group
        .children()
        .into_iter()
        .rev()
        .map(|child| (child, 0usize))
        .collect::<Vec<_>>();
    while let Some((node, depth)) = stack.pop() {
        if tabs.len() == TABS {
            break;
        }
        if is_tab(&node) {
            let selected = node
                .value_number()
                .map(|value| value == 1.0)
                .or_else(|| node.checked())
                .unwrap_or(false);
            tabs.push((
                Tab {
                    label: node.name(),
                    selected,
                },
                node,
            ));
            continue;
        }
        if depth < 3 && node.role().as_deref() != Some("AXWebArea") {
            stack.extend(
                node.children()
                    .into_iter()
                    .rev()
                    .map(|child| (child, depth + 1)),
            );
        }
    }
    tabs
}

/// Chromium names a tab's close button with its localized "Close"
/// (`IDS_ACCNAME_CLOSE`). These are that word in Chromium's most used
/// languages; a button named anything else is never taken for it.
const CLOSE_NAMES: [&str; 19] = [
    "Close",
    "Schließen",
    "Fermer",
    "Cerrar",
    "Chiudi",
    "Fechar",
    "Sluiten",
    "Stäng",
    "Luk",
    "Lukk",
    "Sulje",
    "Zamknij",
    "Zavřít",
    "Закрыть",
    "Kapat",
    "閉じる",
    "닫기",
    "关闭",
    "關閉",
];

/// Whether a button inside a tab is its close button: by the close subrole,
/// an identifier that says close, or its accessible name. A tab can hold
/// other buttons, such as the audio indicator, which this never matches.
fn is_close_button<N: Node>(node: &N) -> bool {
    if node.role().as_deref() != Some("AXButton") {
        return false;
    }
    if node.subrole().as_deref() == Some("AXCloseButton")
        || node
            .identifier()
            .is_some_and(|id| id.to_ascii_lowercase().contains("close"))
    {
        return true;
    }
    let name = node.name();
    let name = name.trim();
    CLOSE_NAMES.iter().any(|close| {
        name.eq_ignore_ascii_case(close)
            || name
                .get(..close.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(close))
                && name[close.len()..].starts_with(' ')
    })
}

/// A tab's own close button among the buttons inside the tab element, or
/// none when no button there is identified as one.
pub fn close_button<N: Node>(tab: &N) -> Option<N> {
    let mut stack = tab
        .children()
        .into_iter()
        .map(|child| (child, 0usize))
        .collect::<Vec<_>>();
    while let Some((node, depth)) = stack.pop() {
        if is_close_button(&node) {
            return Some(node);
        }
        if depth < 3 {
            stack.extend(node.children().into_iter().map(|child| (child, depth + 1)));
        }
    }
    None
}
