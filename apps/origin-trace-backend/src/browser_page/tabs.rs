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

/// What the tab in front shows. Each state has its own next step, so an
/// agent is never told to open a page when it only has to wait for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageState {
    Loaded,
    /// An HTTP(S) page that has not finished, or nothing yet: the browser
    /// has no document to read until enough of the page has arrived.
    Loading,
    /// The browser's own error page in place of the site.
    NetworkError,
    /// The page's process is gone.
    Crashed,
    /// New Tab, settings and the like.
    BrowserPage,
}
impl PageState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Loaded => "loaded",
            Self::Loading => "loading",
            Self::NetworkError => "network_error",
            Self::Crashed => "crashed",
            Self::BrowserPage => "browser_page",
        }
    }
    /// Stays until the tab is reloaded or navigated.
    pub fn failed(self) -> bool {
        matches!(self, Self::NetworkError | Self::Crashed)
    }
    /// The state, and what to do about it.
    pub fn explained(self) -> &'static str {
        match self {
            Self::Loaded => "The tab shows a loaded page.",
            Self::Loading => {
                "The tab is still loading and shows no page that can be read yet. Wait for it with browser_action wait until load, or start over with reload."
            }
            Self::NetworkError => {
                "The tab shows the browser's own error page in place of the site: its address could not be opened, or its certificate is not trusted; the title says which. Check the address and its server, then use browser_action reload, or navigate to another one."
            }
            Self::Crashed => {
                "The page in this tab crashed. browser_action reload loads it again, and navigate opens another one."
            }
            Self::BrowserPage => {
                "The tab shows one of the browser's own pages, such as New Tab, and no website. Open one with browser_action navigate."
            }
        }
    }
}

/// One browser window, read once: its tabs, and the page it shows.
pub struct View<N> {
    pub tabs: Vec<(Tab, N)>,
    /// Without tabs, a toolbar is what tells a popup window from a window
    /// that is not a page's, such as one of developer tools.
    toolbar: bool,
    /// The largest HTTP(S) web area, or else the largest other one.
    page: Option<N>,
    crashed: bool,
    /// The whole window was read. A part of one never says what is gone.
    complete: bool,
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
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
        crashed: false,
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
            // The browser draws "Aw, Snap!" as a dialog where the page was.
            "AXGroup" if node.subrole().as_deref() == Some("AXApplicationDialog") => {
                view.crashed = true;
            }
            _ => {}
        }
        if depth < 30 {
            queue.extend(node.children().into_iter().map(|child| (child, depth + 1)));
        }
    }
    view.page = page.map(|(_, node)| node);
    view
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
    pub fn sight(&self) -> Sight {
        let url = self.page.as_ref().and_then(Node::url);
        let web = url.as_deref().is_some_and(is_web);
        let state = match (&self.page, url.as_deref()) {
            (Some(page), Some(url)) if is_web(url) => match page.loaded() {
                Some(true) => PageState::Loaded,
                _ => PageState::Loading,
            },
            _ if self.crashed => PageState::Crashed,
            (Some(_), Some(url)) if url.starts_with("chrome-error:") => PageState::NetworkError,
            // A new tab is blank until its page arrives.
            (Some(_), Some(url)) if !url.is_empty() && url != "about:blank" => {
                PageState::BrowserPage
            }
            _ => PageState::Loading,
        };
        Sight {
            state,
            loaded: web
                .then(|| self.page.as_ref().and_then(Node::loaded))
                .flatten(),
            url: url.filter(|_| web),
        }
    }
}

/// What a window's selected tab shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Sight {
    pub state: PageState,
    /// The page's HTTP(S) address.
    pub url: Option<String>,
    /// Whether an HTTP(S) page says it finished loading.
    pub loaded: Option<bool>,
}

impl Sight {
    /// Whether the tab went somewhere between the two reads: it has another
    /// address or one of the browser's own pages, or it had finished loading
    /// and loads again.
    pub fn moved(&self, now: &Self) -> bool {
        let elsewhere = now.url != self.url
            && (now.url.is_some()
                || matches!(now.state, PageState::BrowserPage | PageState::NetworkError));
        elsewhere || self.loaded == Some(true) && now.loaded == Some(false)
    }
}

/// What followed a press of Back, Forward or Reload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Followed {
    Navigation,
    /// The page asks before it is left.
    Asked,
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
        Followed::Nothing if own && result["action"] == "reload" => {
            "The menu item was pressed. The tab shows one of the browser's own pages, whose loads are not recorded, so whether it loaded again is not known."
        }
        Followed::Nothing => {
            "The menu item was pressed, and no navigation followed: the tab shows the same address, and no page was requested. If the result names a dialog, that can hold the browser. Look with get_browser_snapshot before you go on."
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
        let other = |before: &Sight| before.state != now.state || before.moved(now);
        self.left |= self.before.as_ref().is_none_or(other);
        ((self.left || answered) && now.state != PageState::Loading).then_some(now.state)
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
    /// The tab, or a popup's window.
    pub node: N,
    pub window_node: N,
}

/// Every tab and popup window of the browser, and what the one in front
/// shows.
pub struct Open<N> {
    pub entries: Vec<Entry<N>>,
    pub sight: Sight,
}

/// Lists the windows in the order given. `front` is the one that has the
/// focus.
pub fn open<N: Node>(windows: Vec<(N, View<N>)>, front: usize, titles: &mut Titles) -> Open<N> {
    let mut entries = Vec::new();
    let mut sight = None;
    for (number, (window, view)) in windows.into_iter().enumerate() {
        let shown = view.sight();
        let named = view.page.as_ref().map(Node::name).unwrap_or_default();
        let in_front = number == front;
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
                    node,
                    window_node: window.clone_handle(),
                });
            }
        }
        if in_front {
            sight = Some(shown);
        }
    }
    entries.truncate(TABS);
    Open {
        entries,
        sight: sight.unwrap_or(Sight {
            state: PageState::Loading,
            url: None,
            loaded: None,
        }),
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
                });
                if let Some(url) = &entry.url {
                    item["url"] = json!(bounded_url(url));
                }
                item
            })
            .collect();
        document["url"] = json!(self.sight.url.as_deref().map(bounded_url));
        document["loaded"] = json!(self.sight.loaded);
        document["page_state"] = json!(self.sight.state.name());
        document
    }
}

/// Adds to an input's result that it changed the tabs, and which is in front.
/// A page or a popup that opened or closed is what a click or a key did,
/// whatever its control shows of it.
pub fn note_tabs(result: &mut Value, place: Value) {
    let (Some(result), Value::Object(place)) = (result.as_object_mut(), place) else {
        return;
    };
    if matches!(
        result.get("action").and_then(Value::as_str),
        Some("click" | "press")
    ) {
        result.insert("ok".into(), json!(true));
        result.insert("confirmed".into(), json!(true));
        result.remove("unconfirmed");
    }
    result.insert("tabs_changed".into(), json!(true));
    result.extend(place);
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
    result["note"] = json!(match result["note"].as_str() {
        Some(note) => format!("{note} {PAUSED}"),
        None => PAUSED.to_owned(),
    });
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
