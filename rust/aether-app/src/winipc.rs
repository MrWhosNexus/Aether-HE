//! Windows: our own WebView2 `WebMessageReceived` handler.
//!
//! wry's handler builds an `http::Request` whose URI is the message source and unwraps it;
//! `http` rejects `file:///C:/...` (scheme with an empty authority), so the page's first
//! bridge call panicked inside a COM callback, which cannot unwind, and the process
//! aborted. The webviews are therefore built WITHOUT `with_ipc_handler` (wry still injects
//! `window.ipc.postMessage` and its own handler returns early when none is set), and this
//! handler is attached to the built webview instead. It reads the source and the message as
//! plain strings, never unwraps, and returns `Ok(())` on every error.

use webview2_com::{take_pwstr, WebMessageReceivedEventHandler};
use windows_core::PWSTR;
use wry::{WebView, WebViewExtWindows};

/// Call `handle(source_url, message)` for every `window.ipc.postMessage` of `webview`'s page.
pub fn attach(webview: &WebView, handle: impl Fn(&str, &str) + 'static) -> Result<(), String> {
    let handler = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        // A panic must not unwind out of the COM callback (that aborts the process).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut src = PWSTR::null();
            // SAFETY: `src` is an out-pointer the call fills; `take_pwstr` copies and frees it.
            if unsafe { args.Source(&mut src) }.is_err() {
                return;
            }
            let source = take_pwstr(src);
            let mut msg = PWSTR::null();
            // Fails for a non-string message (the shim always posts a string): ignore those.
            if unsafe { args.TryGetWebMessageAsString(&mut msg) }.is_err() {
                return;
            }
            let body = take_pwstr(msg);
            handle(&source, &body);
        }));
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: the webview and the handler are live COM objects; `token` is an out-parameter.
    unsafe { webview.webview().add_WebMessageReceived(&handler, &mut token) }
        .map_err(|e| format!("could not attach the bridge handler: {e}"))
}
