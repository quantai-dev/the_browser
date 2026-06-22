//! Mock WebView for unit tests.
//!
//! Implements `WebViewHandle` with no actual browser engine.
//! Allows testing window/tab logic without a display or GTK headers.

use std::cell::RefCell;
use std::sync::mpsc;

use crate::learn::events::CapturedEvent;
use super::WebViewHandle;

pub struct MockWebView {
    url:     RefCell<Option<String>>,
    title:   RefCell<Option<String>>,
    loading: RefCell<bool>,
}

impl MockWebView {
    pub fn new() -> Self {
        Self {
            url:     RefCell::new(None),
            title:   RefCell::new(None),
            loading: RefCell::new(false),
        }
    }
}

impl Default for MockWebView {
    fn default() -> Self {
        Self::new()
    }
}

impl WebViewHandle for MockWebView {
    fn navigate(&self, url: &str) {
        *self.url.borrow_mut() = Some(url.to_owned());
    }
    fn go_back(&self) {}
    fn go_forward(&self) {}
    fn reload(&self) {}
    fn stop_loading(&self) {
        *self.loading.borrow_mut() = false;
    }
    fn url(&self) -> Option<String> {
        self.url.borrow().clone()
    }
    fn title(&self) -> Option<String> {
        self.title.borrow().clone()
    }
    fn can_go_back(&self)    -> bool { false }
    fn can_go_forward(&self) -> bool { false }
    fn is_loading(&self)     -> bool { *self.loading.borrow() }

    fn add_user_script(&self, _source: &str) {}
    fn evaluate_script(&self, _script: &str) {}
    fn connect_capture(&self, _tx: mpsc::Sender<CapturedEvent>) {}

    fn connect_url_changed(&self,  _f: Box<dyn Fn(Option<String>) + 'static>) {}
    fn connect_title_changed(&self, _f: Box<dyn Fn(Option<String>) + 'static>) {}
    fn connect_load_changed(&self,  _f: Box<dyn Fn(bool) + 'static>) {}

    #[cfg(feature = "webview")]
    fn gtk_widget(&self) -> gtk4::Widget {
        gtk4::Box::new(gtk4::Orientation::Vertical, 0).upcast()
    }
}
