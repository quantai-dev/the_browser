//! A single browser tab.
//!
//! `Tab` pairs a `WebViewHandle` (the content engine) with an `adw::TabPage`
//! (the chrome representation in the tab bar). The handle is wrapped in `Rc`
//! so signal-handler closures can hold a cheap reference.

use std::rc::Rc;

use libadwaita::TabPage;

use crate::webview::WebViewHandle;

static TAB_COUNTER: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(pub u32);

impl TabId {
    pub fn next() -> Self {
        Self(TAB_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// A single browser tab.
pub struct Tab {
    #[allow(dead_code)]
    pub id:     TabId,
    /// Shared reference — signal-handler closures hold clones of this Rc.
    pub handle: Rc<dyn WebViewHandle>,
    /// The adw::TabPage backing this tab in the tab bar.
    pub page:   TabPage,
}

impl Tab {
    pub fn new(handle: Box<dyn WebViewHandle>, page: TabPage) -> Self {
        Self {
            id:     TabId::next(),
            handle: Rc::from(handle),
            page,
        }
    }

    /// Convenience delegation.
    pub fn navigate(&self, url: &str) {
        self.handle.navigate(url);
    }
}
