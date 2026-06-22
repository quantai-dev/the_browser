/// Forces `prefers-color-scheme: dark` for every page by overriding `matchMedia`
/// so that queries for the color-scheme media feature always return dark.
/// Belt-and-suspenders alongside the GTK/adwaita dark-mode setting which
/// WebKitGTK reads for the CSS media feature at the engine level.
pub const DARK_MODE_PATCH: &str = r#"
(function() {
  'use strict';

  const _matchMedia = window.matchMedia.bind(window);

  window.matchMedia = function(query) {
    const lower = (query || '').replace(/\s/g, '').toLowerCase();
    if (lower === '(prefers-color-scheme:dark)')  return _mkMQL(query, true);
    if (lower === '(prefers-color-scheme:light)') return _mkMQL(query, false);
    if (lower === '(prefers-color-scheme:no-preference)') return _mkMQL(query, false);
    return _matchMedia(query);
  };

  function _mkMQL(media, matches) {
    return {
      matches,
      media,
      onchange: null,
      addListener:       function() {},
      removeListener:    function() {},
      addEventListener:  function() {},
      removeEventListener: function() {},
      dispatchEvent:     function() { return false; },
    };
  }
})();
"#;

/// JavaScript injected into every content WebView via webkit2gtk's user script API.
///
/// Scope: WebSocket frame capture ONLY.
/// HTTP traffic (fetch, XHR, service worker requests) is captured natively via
/// webkit2gtk's resource-load-started signal — no JS patching needed for those.
pub const WS_PATCH: &str = r#"
(function() {
  'use strict';

  const _report = (data) => {
    try {
      window.webkit.messageHandlers.ipc.postMessage(JSON.stringify(data));
    } catch (e) {
      // IPC not available (e.g. in a worker context) — silently skip
    }
  };

  if (typeof window.WebSocket === 'undefined') return;

  const _WS = window.WebSocket;

  window.WebSocket = function(url, protocols) {
    const ws = protocols !== undefined ? new _WS(url, protocols) : new _WS(url);

    const _send = ws.send.bind(ws);
    ws.send = function(data) {
      _report({
        type:      'ws_frame',
        direction: 'outgoing',
        url:       url,
        data:      (typeof data === 'string') ? data : null
      });
      return _send(data);
    };

    ws.addEventListener('message', function(event) {
      _report({
        type:      'ws_frame',
        direction: 'incoming',
        url:       url,
        data:      (typeof event.data === 'string') ? event.data : null
      });
    });

    return ws;
  };

  // Copy over static properties (e.g. WebSocket.OPEN, WebSocket.CONNECTING)
  Object.keys(_WS).forEach(function(key) {
    window.WebSocket[key] = _WS[key];
  });
  window.WebSocket.prototype = _WS.prototype;

})();
"#;
