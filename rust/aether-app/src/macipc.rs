//! macOS: our own `WKScriptMessageHandler`.
//!
//! wry's handler builds an `http::Request` whose URI is the page's URL. `http` rejects
//! `file:///...` (scheme with an empty authority), and on macOS wry then drops the message
//! without a word: every bridge call was lost and nothing could connect. Same cause as the
//! Windows abort in winipc.rs, same cure: the webviews are built WITHOUT `with_ipc_handler`
//! (wry still injects `window.ipc.postMessage`, which posts to the handler named `ipc`), and
//! this handler takes the source and the message as plain strings.
//!
//! Build the webview without a URL, call [`attach`], then `load_url`: a page that loads first
//! could post before the handler exists.

use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_foundation::{NSObjectProtocol, NSString};
use objc2_web_kit::{WKScriptMessage, WKScriptMessageHandler, WKUserContentController};
use wry::{WebView, WebViewExtMacOS};

struct Ivars {
    handle: Box<dyn Fn(&str, &str)>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class has no Drop impl.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AetherScriptMessageHandler"]
    #[ivars = Ivars]
    struct Handler;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for Handler {}

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl WKScriptMessageHandler for Handler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, msg: &WKScriptMessage) {
            // A panic must not unwind into WebKit (that aborts the process).
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // SAFETY: plain getters on the live message WebKit handed us, on the main thread.
                let (body, url) = unsafe { (msg.body(), msg.frameInfo().request().URL()) };
                // The shim always posts a string: ignore anything else.
                let Ok(body) = body.downcast::<NSString>() else { return };
                let Some(source) = url.and_then(|u| u.absoluteString()) else { return };
                (self.ivars().handle)(&source.to_string(), &body.to_string());
            }));
        }
    }
);

/// Call `handle(source_url, message)` for every `window.ipc.postMessage` of `webview`'s page.
pub fn attach(webview: &WebView, handle: impl Fn(&str, &str) + 'static) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the bridge handler must be attached on the main thread")?;
    let handler = Handler::alloc(mtm).set_ivars(Ivars { handle: Box::new(handle) });
    // SAFETY: NSObject's plain `init`.
    let handler: Retained<Handler> = unsafe { msg_send![super(handler), init] };
    // SAFETY: a live controller; it retains the handler. The name is free because the webview
    // was built without wry's handler (a second handler of one name raises an exception).
    unsafe {
        webview
            .manager()
            .addScriptMessageHandler_name(ProtocolObject::from_ref(&*handler), &NSString::from_str("ipc"));
    }
    Ok(())
}
