//! What the tab in front shows: the state of its page, and the page's address.
use std::time::Duration;

/// How long the network is quiet before a tab that is not clearly done counts
/// as one where nothing more comes.
const UNSURE: Duration = Duration::from_millis(1500);

/// What the tab in front shows. Each state has its own next step, so an
/// agent is never told to open a page when it only has to wait for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageState {
    Loaded,
    /// A page or a part of one is still on its way: an HTTP(S) page that has
    /// not finished, one shown while the tab loads the next, or nothing yet.
    Loading,
    /// The browser's own error page in place of the site.
    NetworkError,
    /// The page's process is gone.
    Crashed,
    /// The server asks for a user name and a password first.
    SignIn,
    /// Nothing shown and nothing on its way: `about:blank`, or an answer
    /// without a page.
    Blank,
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
            Self::SignIn => "sign_in",
            Self::Blank => "blank",
            Self::BrowserPage => "browser_page",
        }
    }
    /// Stays until the tab is reloaded or navigated.
    pub fn failed(self) -> bool {
        matches!(self, Self::NetworkError | Self::Crashed)
    }
    /// Whether waiting longer changes nothing.
    pub fn stays(self) -> bool {
        self.failed() || matches!(self, Self::SignIn | Self::Blank)
    }
    /// The state of a tab without a page to read, and what to do about it.
    pub fn explained(self) -> &'static str {
        match self {
            Self::Loaded => "The tab shows a loaded page.",
            Self::Loading => {
                "The tab is still loading and shows no page that can be read yet. Wait for it with browser_action wait until load, stop it with press Escape, or start over with reload."
            }
            Self::NetworkError => {
                "The tab shows the browser's own error page in place of the site: its address could not be opened, or its certificate is not trusted; the title says which. Check the address and its server, then use browser_action reload, or navigate to another one."
            }
            Self::Crashed => {
                "The page in this tab crashed. browser_action reload loads it again, and navigate opens another one."
            }
            Self::SignIn => {
                "The server asks for a user name and a password before it shows this page. Signing in is for the researcher. browser_action answer_dialog with accept false goes on without, to the page the server shows then."
            }
            Self::Blank => {
                "The tab is blank and nothing is loading: it is about:blank, or the server answered without a page, as with status 204. Waiting changes nothing. Open a page with browser_action navigate, or go to another tab with switch_tab."
            }
            Self::BrowserPage => {
                "The tab shows one of the browser's own pages, such as New Tab, and no website. Open one with browser_action navigate."
            }
        }
    }
}

/// The address field of a window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Address {
    pub text: String,
    /// The researcher may be typing in it.
    pub focused: bool,
}

/// What a window's selected tab shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Sight {
    pub state: PageState,
    /// The page's HTTP(S) address.
    pub url: Option<String>,
    /// Whether an HTTP(S) page says it finished loading.
    pub loaded: Option<bool>,
    /// Whether the browser says the tab loads something. The page it still
    /// shows can have finished long ago.
    pub busy: Option<bool>,
    /// Which document it is. The same address loaded again is another one.
    pub document: Option<u64>,
}

impl Sight {
    pub(super) const NONE: Self = Self {
        state: PageState::Loading,
        url: None,
        loaded: None,
        busy: None,
        document: None,
    };
    /// Whether the tab went somewhere between the two reads: it has another
    /// address, another document, or one of the browser's own pages. That a
    /// page loads something again says less: a timer can fill a frame of it.
    pub fn moved(&self, now: &Self) -> bool {
        let elsewhere = now.url != self.url
            && (now.url.is_some()
                || matches!(
                    now.state,
                    PageState::BrowserPage | PageState::NetworkError | PageState::SignIn
                ));
        let another = self.document.zip(now.document);
        elsewhere || another.is_some_and(|(before, now)| before != now)
    }
    /// Whether the tab began to load something between the two reads.
    pub fn began_to_load(&self, now: &Self) -> bool {
        self.busy == Some(false) && now.busy == Some(true)
    }
    /// Whether the page shown has finished and nothing else is on its way.
    pub fn finished(&self) -> Option<bool> {
        self.loaded.map(|loaded| loaded && self.busy != Some(true))
    }
    /// Whether the page has finished while the tab goes on loading something
    /// that is not the next page: a frame of this one, or a part of it.
    /// `pending` says that a page was requested and has no answer yet.
    pub fn loads_a_part(&self, pending: bool) -> bool {
        self.loaded == Some(true) && self.busy == Some(true) && !pending
    }
    /// How a wait for the page to load ends now, when the network has been
    /// quiet for `silence` and `quiet` was asked for: with a loaded page, with
    /// one that no longer comes, or, for `None`, not yet.
    pub fn settles(&self, pending: bool, silence: Duration, quiet: Duration) -> Option<bool> {
        if silence < quiet {
            return None;
        }
        let long = silence >= quiet.max(UNSURE);
        match self.state {
            // The tab itself says that nothing is on its way.
            PageState::Loaded if self.busy == Some(false) || !pending => Some(true),
            PageState::Loading if long && self.loads_a_part(pending) => Some(true),
            // A new tab is blank for a moment.
            PageState::Blank => long.then_some(false),
            state if state.stays() => Some(false),
            _ => None,
        }
    }
    /// The state, and what to do about it.
    pub fn explained(&self) -> &'static str {
        match (self.state, &self.url, self.loaded) {
            (PageState::Loading, Some(_), Some(true)) => {
                "The page at url has finished, and the tab still loads something: the next page, whose server has not answered, or a frame of this one. The page shown can be read and used until then. Wait on with browser_action wait until load, or stop it with press Escape."
            }
            (PageState::Loading, Some(_), _) => {
                "The page at url has not finished loading. What it shows already can be read. Wait on with browser_action wait until load, stop it with press Escape, or start over with reload."
            }
            (state, ..) => state.explained(),
        }
    }
}

pub(super) fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Text with its percent escapes read, for comparing two spellings of one
/// address: the address field shows some escapes as what they stand for.
fn unescaped(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).and_then(|byte| (*byte as char).to_digit(16));
    let mut plain = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], digit(at + 1), digit(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                plain.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, ..) => {
                plain.push(byte);
                at += 1;
            }
        }
    }
    plain
}

/// The address of a page that says `page`. After a step back within one
/// document the browser's accessibility tree keeps the address from before,
/// and only the address field has the right one. That field can also show an
/// address on its way or one being typed, so it counts only for another place
/// on the same site while nothing loads.
pub(super) fn shown_url(page: &str, address: Option<&Address>, busy: Option<bool>) -> String {
    let same = || page.to_owned();
    let Some(address) = address.filter(|address| !address.focused && busy == Some(false)) else {
        return same();
    };
    let Ok(mut known) = url::Url::parse(page) else {
        return same();
    };
    // The field leaves the scheme out.
    let text = address.text.trim();
    let field = if is_web(text) {
        url::Url::parse(text)
    } else {
        url::Url::parse(&format!("{}://{text}", known.scheme()))
    };
    let site = |url: &url::Url| {
        let host = url.host_str().unwrap_or_default();
        let host = host.strip_prefix("www.").unwrap_or(host).to_owned();
        (host, url.port_or_known_default())
    };
    let place = |url: &url::Url| unescaped(&url[url::Position::BeforePath..]);
    match field {
        Ok(field) if site(&field) == site(&known) && place(&field) != place(&known) => {
            known.set_path(field.path());
            known.set_query(field.query());
            known.set_fragment(field.fragment());
            known.into()
        }
        _ => same(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_for_load_ends_with_the_page_that_was_asked_for() {
        let millis = Duration::from_millis;
        let sight = |state, loaded, busy| Sight {
            state,
            url: Some("http://127.0.0.1:8471/old".into()),
            loaded,
            busy,
            document: None,
        };
        let ends =
            |sight: &Sight, pending, silence| sight.settles(pending, millis(silence), millis(500));
        let done = sight(PageState::Loaded, Some(true), Some(false));
        assert_eq!(ends(&done, false, 400), None);
        assert_eq!(ends(&done, false, 500), Some(true));
        // A request that another tab has open does not hold up this one.
        assert_eq!(ends(&done, true, 500), Some(true));
        // A click went to a server that takes its time. The old page is still
        // there and says that it has loaded, for as long as that takes.
        let old = sight(PageState::Loading, Some(true), Some(true));
        assert_eq!(ends(&old, true, 9000), None);
        // Without such a request it is a frame that loads.
        assert_eq!(ends(&old, false, 500), None);
        assert_eq!(ends(&old, false, 1500), Some(true));
        // The browser did not say whether the tab loads something.
        let unsure = sight(PageState::Loaded, Some(true), None);
        assert_eq!(ends(&unsure, true, 9000), None);
        assert_eq!(ends(&unsure, false, 500), Some(true));
        // Waiting on changes nothing.
        for (state, silence) in [
            (PageState::NetworkError, 500),
            (PageState::Crashed, 500),
            (PageState::SignIn, 500),
            (PageState::Blank, 1500),
        ] {
            let sight = sight(state, None, Some(false));
            assert_eq!(ends(&sight, false, silence), Some(false), "{state:?}");
        }
        assert_eq!(
            ends(&sight(PageState::Blank, None, Some(false)), false, 500),
            None
        );
        assert_eq!(
            ends(
                &sight(PageState::Loading, Some(false), Some(true)),
                false,
                9000
            ),
            None
        );
        assert_eq!(
            ends(
                &sight(PageState::BrowserPage, None, Some(false)),
                false,
                9000
            ),
            None
        );
    }

    #[test]
    fn a_step_back_within_a_page_takes_its_address_from_the_address_field() {
        let field = |text: &str, focused| Address {
            text: text.into(),
            focused,
        };
        let shown =
            |page: &str, text: &str| shown_url(page, Some(&field(text, false)), Some(false));
        let page = "http://127.0.0.1:8471/spa?step=2";
        assert_eq!(
            shown(page, "127.0.0.1:8471/spa"),
            "http://127.0.0.1:8471/spa"
        );
        assert_eq!(shown(page, "127.0.0.1:8471"), "http://127.0.0.1:8471/");
        assert_eq!(
            shown("https://www.demo.example/a#two", "demo.example/a#one"),
            "https://www.demo.example/a#one"
        );
        // The same address in the field's own spelling is left as the page's.
        for (page, text) in [
            (page, "127.0.0.1:8471/spa?step=2"),
            (
                "https://demo.example/a%20b?q=%C3%A9",
                "demo.example/a b?q=é",
            ),
            ("https://demo.example/", "https://demo.example"),
            // Another site, or words: a search being typed or a page to come.
            (page, "demo.example/spa"),
            (page, "127.0.0.1:9000/spa"),
            (page, "how to"),
            (page, ""),
        ] {
            assert_eq!(shown(page, text), page, "{text}");
        }
        // Not while it is typed in, nor while the tab loads or may load.
        let other = field("127.0.0.1:8471/spa", true);
        assert_eq!(shown_url(page, Some(&other), Some(false)), page);
        let other = field("127.0.0.1:8471/spa", false);
        assert_eq!(shown_url(page, Some(&other), Some(true)), page);
        assert_eq!(shown_url(page, Some(&other), None), page);
        assert_eq!(shown_url(page, None, Some(false)), page);
    }
}
