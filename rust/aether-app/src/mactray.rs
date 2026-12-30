//! macOS: the menu bar item (the Windows tray's place) and the application
//! menu. Everything here runs on the main thread. The menu's content is
//! [`tray::mac_menu`]; this only draws it, each time it is opened.

use crate::tray::{self, MacLine, MenuEntry, TrayCmd};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSCellImagePosition, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSImage,
    NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSSize, NSString};
use serde_json::{Map, Value};
use std::cell::{Cell, RefCell};

/// The ram, drawn from its alpha alone so it follows light and dark menu bars.
pub const ICON: &str = "ui/assets/logo.png";
/// Shown when the image cannot be loaded.
const FALLBACK_TITLE: &str = "Aether";
/// How long a message stays beside the icon.
const NOTICE_SECS: f64 = 2.5;

struct Ivars {
    state: Box<dyn Fn() -> Map<String, Value>>,
    on_cmd: Box<dyn Fn(TrayCmd)>,
    item: Retained<NSStatusItem>,
    has_icon: bool,
    visible: Cell<bool>,
    typing: RefCell<Vec<MenuEntry>>,
    /// The commands of the menu as last built; a menu item's tag is its index.
    commands: RefCell<Vec<TrayCmd>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class has no Drop impl.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AetherStatusItemController"]
    #[ivars = Ivars]
    struct Controller;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for Controller {}

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl NSMenuDelegate for Controller {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            // A panic must not unwind into AppKit (that aborts the process).
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.fill(menu)));
        }
    }

    impl Controller {
        #[unsafe(method(pick:))]
        fn pick(&self, sender: &NSMenuItem) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let Ok(i) = usize::try_from(sender.tag()) else { return };
                let cmd = self.ivars().commands.borrow().get(i).cloned();
                if let Some(cmd) = cmd {
                    (self.ivars().on_cmd)(cmd);
                }
            }));
        }

        #[unsafe(method(clearNotice:))]
        fn clear_notice(&self, _sender: Option<&AnyObject>) {
            self.show_title(None);
        }
    }
);

impl Controller {
    fn fill(&self, menu: &NSMenu) {
        let iv = self.ivars();
        let state = (iv.state)();
        let lines = tray::mac_menu(&state, iv.visible.get(), &iv.typing.borrow());
        iv.commands.borrow_mut().clear();
        menu.removeAllItems();
        self.add_lines(menu, &lines);
    }

    fn add_lines(&self, menu: &NSMenu, lines: &[MacLine]) {
        let mtm = self.mtm();
        for line in lines {
            match line {
                MacLine::Separator => menu.addItem(&NSMenuItem::separatorItem(mtm)),
                MacLine::Item { label, checked, enabled, cmd } => {
                    let action = cmd.is_some().then(|| sel!(pick:));
                    let item = menu_item(mtm, label, action, "");
                    if let Some(cmd) = cmd {
                        let mut commands = self.ivars().commands.borrow_mut();
                        item.setTag(commands.len() as isize);
                        commands.push(cmd.clone());
                        // SAFETY: the target answers `pick:` and outlives the menu (the Tray holds it).
                        unsafe { item.setTarget(Some(self)) };
                    }
                    item.setState(if *checked { NSControlStateValueOn } else { NSControlStateValueOff });
                    item.setEnabled(*enabled);
                    menu.addItem(&item);
                }
                MacLine::Submenu { label, enabled, items } => {
                    let item = menu_item(mtm, label, None, "");
                    let sub = new_menu(mtm, label);
                    self.add_lines(&sub, items);
                    item.setSubmenu(Some(&sub));
                    item.setEnabled(*enabled);
                    menu.addItem(&item);
                }
            }
        }
    }

    /// The text beside the icon: a message, or nothing (the fallback name without an icon).
    fn show_title(&self, message: Option<&str>) {
        let iv = self.ivars();
        let Some(button) = iv.item.button(self.mtm()) else { return };
        let title = match message {
            Some(m) if iv.has_icon => format!(" {m}"),
            Some(m) => m.to_string(),
            None if iv.has_icon => String::new(),
            None => FALLBACK_TITLE.to_string(),
        };
        button.setTitle(&NSString::from_str(&title));
        button.setImagePosition(match (iv.has_icon, message) {
            (false, _) => NSCellImagePosition::NoImage,
            (true, None) => NSCellImagePosition::ImageOnly,
            (true, Some(_)) => NSCellImagePosition::ImageLeading,
        });
    }
}

/// The menu bar item.
pub struct Tray {
    controller: Retained<Controller>,
    /// Held while the window is hidden, so App Nap does not slow the effect engine.
    activity: RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
}

impl Tray {
    /// Put the item in the menu bar; `None` when it could not be made (closing then quits).
    /// `state` is read each time the menu opens.
    pub fn start(icon_path: &std::path::Path, state: impl Fn() -> Map<String, Value> + 'static,
                 on_cmd: impl Fn(TrayCmd) + 'static) -> Option<Tray> {
        let mtm = MainThreadMarker::new()?;
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSVariableStatusItemLength);
        let Some(button) = item.button(mtm) else {
            bar.removeStatusItem(&item);
            return None;
        };
        let path = NSString::from_str(&icon_path.to_string_lossy());
        let image = NSImage::initWithContentsOfFile(mtm.alloc(), &path);
        if let Some(image) = &image {
            image.setSize(NSSize::new(18.0, 18.0));
            image.setTemplate(true);
            button.setImage(Some(image));
        }
        button.setToolTip(Some(&NSString::from_str(&tray::tooltip(None))));
        let controller = Controller::alloc(mtm).set_ivars(Ivars {
            state: Box::new(state),
            on_cmd: Box::new(on_cmd),
            item: item.clone(),
            has_icon: image.is_some(),
            visible: Cell::new(true),
            typing: RefCell::new(Vec::new()),
            commands: RefCell::new(Vec::new()),
        });
        // SAFETY: NSObject's plain `init`.
        let controller: Retained<Controller> = unsafe { msg_send![super(controller), init] };
        controller.show_title(None);
        let menu = new_menu(mtm, tray::APP_NAME);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
        item.setMenu(Some(&menu));
        Some(Tray { controller, activity: RefCell::new(None) })
    }

    pub fn set_main_visible(&self, on: bool) {
        self.controller.ivars().visible.set(on);
        let process = NSProcessInfo::processInfo();
        let mut activity = self.activity.borrow_mut();
        if on {
            if let Some(a) = activity.take() {
                // SAFETY: the token `beginActivityWithOptions` returned, ended once.
                unsafe { process.endActivity(&a) };
            }
        } else if activity.is_none() {
            // The Mac may still idle-sleep.
            *activity = Some(process.beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
                &NSString::from_str("Keyboard effects keep running while the window is hidden"),
            ));
        }
    }

    pub fn set_typing(&self, entries: Vec<MenuEntry>) {
        *self.controller.ivars().typing.borrow_mut() = entries;
    }

    pub fn set_tooltip(&self, text: &str) {
        if let Some(button) = self.controller.ivars().item.button(self.controller.mtm()) {
            button.setToolTip(Some(&NSString::from_str(text)));
        }
    }

    /// The title beside the icon for a moment (a notification would need a permission). The newest wins.
    pub fn notify(&self, title: &str, _text: &str) {
        self.controller.show_title(Some(title));
        let target: &AnyObject = &self.controller;
        // SAFETY: standard delayed perform on the main run loop; `clearNotice:` takes one object.
        unsafe {
            let none: Option<&AnyObject> = None;
            let _: () = msg_send![NSObject::class(), cancelPreviousPerformRequestsWithTarget: target,
                                  selector: sel!(clearNotice:), object: none];
            let _: () = msg_send![target, performSelector: sel!(clearNotice:), withObject: none,
                                  afterDelay: NOTICE_SECS];
        }
    }

    pub fn remove(&self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.controller.ivars().item);
    }
}

fn menu_item(mtm: MainThreadMarker, title: &str, action: Option<Sel>, key: &str) -> Retained<NSMenuItem> {
    // SAFETY: every action passed in is a one-argument (sender) selector.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(), &NSString::from_str(title), action, &NSString::from_str(key))
    }
}

/// A menu whose items are enabled by us, not by AppKit's responder check.
fn new_menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title));
    menu.setAutoenablesItems(false);
    menu
}

/// The application menu (tao and wry make none): without it there is no Cmd+Q and no copy or paste in text fields.
/// Every item goes up the responder chain; Close Window arrives as the close button does.
pub fn install_app_menu() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let bar = NSMenu::new(mtm);
    let add = |title: &str, items: &[Option<(&str, Sel, &str)>]| {
        let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title));
        for entry in items {
            match entry {
                Some((label, action, key)) => {
                    let item = menu_item(mtm, label, Some(*action), key);
                    // An upper-case key already means Shift.
                    item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
                    menu.addItem(&item);
                }
                None => menu.addItem(&NSMenuItem::separatorItem(mtm)),
            }
        }
        let top = menu_item(mtm, title, None, "");
        top.setSubmenu(Some(&menu));
        bar.addItem(&top);
    };
    add(tray::APP_NAME, &[
        Some(("Hide Aether HE", sel!(hide:), "h")),
        None,
        Some(("Quit Aether HE", sel!(terminate:), "q")),
    ]);
    add("Edit", &[
        Some(("Undo", sel!(undo:), "z")),
        Some(("Redo", sel!(redo:), "Z")),
        None,
        Some(("Cut", sel!(cut:), "x")),
        Some(("Copy", sel!(copy:), "c")),
        Some(("Paste", sel!(paste:), "v")),
        Some(("Select All", sel!(selectAll:), "a")),
    ]);
    add("Window", &[
        Some(("Minimize", sel!(performMiniaturize:), "m")),
        Some(("Close Window", sel!(performClose:), "w")),
    ]);
    NSApplication::sharedApplication(mtm).setMainMenu(Some(&bar));
}
