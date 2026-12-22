//! A page's own title in what the browser calls its tab.
use super::*;

#[test]
fn a_title_is_the_pages_own_without_what_the_browser_adds() {
    let titles = Titles::new();
    for (label, title) in [
        ("Inbox", "Inbox"),
        ("Inbox - Memory usage - 80 MB", "Inbox"),
        ("Inbox - High memory usage - 1.2 GB", "Inbox"),
        ("Inbox - Audio playing - Memory usage - 80.5 MB", "Inbox"),
        ("Inbox - Pinned - Inactive tab - 175 MB freed up", "Inbox"),
        ("Inbox - Part of group Mail - Crashed", "Inbox"),
        ("127.0.0.1 - Network error", "127.0.0.1"),
        ("Maps - Permission requested, press F6 to respond", "Maps"),
        // A title may hold dashes, sizes and the same words itself.
        ("Home - Shop - Memory usage - 80 MB", "Home - Shop"),
        ("Disk - 80 MB", "Disk - 80 MB"),
        ("Memory usage", "Memory usage"),
        ("Crashed", "Crashed"),
        // Not in the browser's order, so the first is the page's.
        (
            "Report - Crashed - Memory usage - 80 MB",
            "Report - Crashed",
        ),
    ] {
        assert_eq!(titles.of(label), title, "{label}");
    }
}

#[test]
fn a_title_seen_while_its_tab_was_selected_is_kept_whole() {
    let mut titles = Titles::new();
    let page = "Report - Crashed - Memory usage - 80 MB";
    titles.see(page, page);
    assert_eq!(titles.of(page), page);
    assert_eq!(
        titles.of("Report - Crashed - Memory usage - 80 MB - Memory usage - 9 MB"),
        page
    );
    // Another language's words are taken off a title that was seen.
    titles.see("Posteingang", "Posteingang");
    assert_eq!(
        titles.of("Posteingang - Arbeitsspeichernutzung - 80 MB"),
        "Posteingang"
    );
    assert_eq!(
        titles.of("Einkauf - Arbeitsspeichernutzung - 80 MB"),
        "Einkauf - Arbeitsspeichernutzung - 80 MB"
    );
    // A tab already named after the next page says nothing about this one.
    titles.see("Old - Crashed", "New");
    assert_eq!(titles.of("Old - Crashed"), "Old");
}
