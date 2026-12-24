#![allow(
    unsafe_code,
    reason = "an object that menu items call, defined with `define_class!`, and a method for the \
              class of the application's delegate"
)]

//! The app menu of macOS and the question before the app ends (see the module above).

use std::cell::RefCell;
use std::fmt;
use std::io;
use std::rc::Rc;

use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationTerminateReply, NSEventModifierFlags, NSMenu, NSMenuItem,
};
use objc2_foundation::{NSAppleEventManager, NSString};

use super::{AppMenuItem, AppMenuWords};

/// Why the system asks the app to quit (`kAEQuitReason`): a part of its Apple event as the user
/// signs out, restarts or shuts down, and of no other.
const QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");

/// Tells whether the app may end at once.
type MayEnd = Rc<dyn Fn() -> bool>;

thread_local! {
    /// What [`ask_before_ending`] was given.
    static MAY_END: RefCell<Option<MayEnd>> = const { RefCell::new(None) };
}

/// What a [`Chooser`] holds.
struct ChooserIvars {
    on_chosen: Box<dyn Fn(AppMenuItem)>,
}

define_class!(
    // SAFETY: `NSObject` asks nothing of a subclass that this one breaks: it adds methods that
    // only read what they are given, and has no `Drop` of its own.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RFAppMenuChooser"]
    #[ivars = ChooserIvars]
    struct Chooser;

    // SAFETY: `NSObjectProtocol` asks nothing of a subclass of `NSObject`.
    unsafe impl NSObjectProtocol for Chooser {}

    /// The methods the items call.
    impl Chooser {
        #[unsafe(method(rfUpdates:))]
        fn updates(&self, _item: Option<&AnyObject>) {
            (self.ivars().on_chosen)(AppMenuItem::Updates);
        }

        #[unsafe(method(rfRemove:))]
        fn remove(&self, _item: Option<&AnyObject>) {
            (self.ivars().on_chosen)(AppMenuItem::Remove);
        }
    }
);

impl Chooser {
    fn new(mtm: MainThreadMarker, on_chosen: Box<dyn Fn(AppMenuItem)>) -> Retained<Chooser> {
        let this = Chooser::alloc(mtm).set_ivars(ChooserIvars { on_chosen });
        // SAFETY: `NSObject`'s `init`, on an object just allocated, once.
        unsafe { msg_send![super(this), init] }
    }
}

/// See [`super::AppMenu`].
pub struct AppMenu {
    /// The menu bar, which holds the app menu alone.
    bar: Retained<NSMenu>,
    services: Retained<NSMenu>,
    /// The items hold it weakly.
    _chooser: Retained<Chooser>,
}

impl fmt::Debug for AppMenu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppMenu").finish_non_exhaustive()
    }
}

/// The app menu while it is made.
struct Making {
    mtm: MainThreadMarker,
    menu: Retained<NSMenu>,
}

impl Making {
    /// An item that calls `action` of `target`, with the key `key` and ⌘.
    fn item(
        &self,
        title: &str,
        action: Option<Sel>,
        target: Option<&AnyObject>,
        key: &str,
    ) -> Retained<NSMenuItem> {
        // SAFETY: `action` is a method that takes the item, as every action does: one of
        // `NSApplication`'s or of [`Chooser`]'s, whichever `target` is.
        let item = unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm),
                &NSString::from_str(title),
                action,
                &NSString::from_str(key),
            );
            item.setTarget(target);
            item
        };
        self.menu.addItem(&item);
        item
    }

    fn line(&self) {
        self.menu.addItem(&NSMenuItem::separatorItem(self.mtm));
    }
}

impl AppMenu {
    /// The menu with `words`; `on_chosen` hears of the app's own items. `None` off the main thread.
    pub fn new(words: &AppMenuWords, on_chosen: Box<dyn Fn(AppMenuItem)>) -> Option<AppMenu> {
        let mtm = MainThreadMarker::new()?;
        let app = NSApplication::sharedApplication(mtm);
        let app: &AnyObject = &app;
        let chooser = Chooser::new(mtm, on_chosen);
        let making = Making {
            mtm,
            menu: NSMenu::new(mtm),
        };
        let about = sel!(orderFrontStandardAboutPanel:);
        making.item(&words.about, Some(about), Some(app), "");
        making.line();
        if let Some(updates) = &words.updates {
            making.item(updates, Some(sel!(rfUpdates:)), Some(&chooser), "");
            making.line();
        }
        let services = NSMenu::new(mtm);
        making
            .item(&words.services, None, None, "")
            .setSubmenu(Some(&services));
        making.line();
        making.item(&words.hide, Some(sel!(hide:)), Some(app), "h");
        let hide_others = sel!(hideOtherApplications:);
        making
            .item(&words.hide_others, Some(hide_others), Some(app), "h")
            .setKeyEquivalentModifierMask(
                NSEventModifierFlags::Command | NSEventModifierFlags::Option,
            );
        let show_all = sel!(unhideAllApplications:);
        making.item(&words.show_all, Some(show_all), Some(app), "");
        making.line();
        if let Some(remove) = &words.remove {
            making.item(remove, Some(sel!(rfRemove:)), Some(&chooser), "");
            making.line();
        }
        making.item(&words.quit, Some(sel!(terminate:)), Some(app), "q");

        // The system shows the app's name for the first menu of the bar, whatever its title.
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&making.menu));
        let bar = NSMenu::new(mtm);
        bar.addItem(&holder);
        Some(AppMenu {
            bar,
            services,
            _chooser: chooser,
        })
    }

    /// See [`super::AppMenu::put`].
    pub fn put(&self) {
        let app = NSApplication::sharedApplication(self.bar.mtm());
        let there = app.mainMenu();
        if there.is_some_and(|there| std::ptr::eq(&raw const *there, &raw const *self.bar)) {
            return;
        }
        app.setMainMenu(Some(&self.bar));
        app.setServicesMenu(Some(&self.services));
    }
}

/// Whether the system asks the app to quit because the user signs out, restarts or shuts down.
fn session_ends() -> bool {
    NSAppleEventManager::sharedAppleEventManager()
        .currentAppleEvent()
        .is_some_and(|event| {
            event.attributeDescriptorForKeyword(QUIT_REASON).is_some()
                || event.paramDescriptorForKeyword(QUIT_REASON).is_some()
        })
}

/// `applicationShouldTerminate:` of the application's delegate.
extern "C-unwind" fn should_terminate(
    _delegate: &AnyObject,
    _method: Sel,
    _app: &NSApplication,
) -> NSApplicationTerminateReply {
    // Taken out of the cell first: it may come to end the app itself.
    let may_end = MAY_END.with(|kept| kept.borrow().clone());
    if session_ends() || may_end.is_none_or(|may_end| may_end()) {
        NSApplicationTerminateReply::TerminateNow
    } else {
        NSApplicationTerminateReply::TerminateCancel
    }
}

/// See [`super::ask_before_ending`].
pub fn ask_before_ending(may_end: Rc<dyn Fn() -> bool>) -> io::Result<()> {
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| io::Error::other("the application is the main thread's"))?;
    let app = NSApplication::sharedApplication(mtm);
    let delegate = app
        .delegate()
        .ok_or_else(|| io::Error::other("the application has no delegate yet"))?;
    let object: &AnyObject = delegate.as_ref();
    let class: *const AnyClass = object.class();
    let method = should_terminate
        as extern "C-unwind" fn(&AnyObject, Sel, &NSApplication) -> NSApplicationTerminateReply;
    // SAFETY: an `Imp` is a method's function without its types, which the class is told of beside
    // it: a reply of the size of a pointer (`Q`) for the object, the selector and an object.
    let added = unsafe {
        class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<
                extern "C-unwind" fn(
                    &AnyObject,
                    Sel,
                    &NSApplication,
                ) -> NSApplicationTerminateReply,
                Imp,
            >(method),
            c"Q@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        return Err(io::Error::other("the delegate answers by itself"));
    }
    MAY_END.with(|kept| *kept.borrow_mut() = Some(may_end));
    // The application may have looked at what its delegate answers as it took it: it takes it anew.
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
    Ok(())
}
