// ServiceManagement.framework exposes SMAppService on macOS 13 and later.
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSMenuItem};
use objc2_foundation::{ns_string, MainThreadMarker, NSBundle, NSError, NSString};

fn main_service() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"SMAppService").or_else(|| {
        let framework = NSBundle::bundleWithPath(ns_string!(
            "/System/Library/Frameworks/ServiceManagement.framework"
        ))?;
        // Load only Apple's framework at its fixed system path.
        unsafe { framework.load() };
        AnyClass::get(c"SMAppService")
    })?;
    // +mainAppService returns the current application's login item.
    unsafe { msg_send![class, mainAppService] }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Off,
    On,
    Approval,
    Missing,
}

fn status(service: &AnyObject) -> Status {
    // -status returns SMAppServiceStatus, an NSInteger in the SDK.
    match unsafe { msg_send![service, status] } {
        0_isize => Status::Off,
        1 => Status::On,
        2 => Status::Approval,
        _ => Status::Missing,
    }
}

pub fn refresh(item: &NSMenuItem) {
    let current = main_service().as_deref().map(status);
    item.setTitle(match current {
        None => ns_string!("Start at Login (requires macOS 13)"),
        Some(Status::Approval) => ns_string!("Start at Login (approval needed)…"),
        _ => ns_string!("Start at Login"),
    });
    item.setState(match current {
        Some(Status::On) => 1,
        Some(Status::Approval) => -1,
        _ => 0,
    });
}

fn alert(mtm: MainThreadMarker, message: &NSString) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(ns_string!("Start at Login"));
    alert.setInformativeText(message);
    alert
}

fn unregister(service: &AnyObject) -> Result<(), Retained<NSError>> {
    // Both registration methods return BOOL and populate an NSError out parameter.
    unsafe { msg_send![service, unregisterAndReturnError: _] }
}

fn request_approval(service: &AnyObject, mtm: MainThreadMarker) -> Result<(), Retained<NSError>> {
    let dialog = alert(mtm, ns_string!("Allow Mouse Tail in System Settings → General → Login Items to start it when you sign in."));
    dialog.addButtonWithTitle(ns_string!("Open Login Items"));
    dialog.addButtonWithTitle(ns_string!("Turn Off Start at Login"));
    dialog.addButtonWithTitle(ns_string!("Cancel"));
    match dialog.runModal() {
        response if response == NSAlertFirstButtonReturn => {
            // The same class that provided this service exposes this class method.
            unsafe {
                let _: () = msg_send![service.class(), openSystemSettingsLoginItems];
            }
        }
        response if response == NSAlertSecondButtonReturn => return unregister(service),
        _ => {}
    }
    Ok(())
}

pub fn toggle(item: &NSMenuItem, mtm: MainThreadMarker) {
    let Some(service) = main_service() else {
        alert(
            mtm,
            ns_string!("Start at Login requires macOS 13 or later."),
        )
        .runModal();
        return;
    };
    let result = match status(&service) {
        Status::On => unregister(&service),
        Status::Approval => request_approval(&service, mtm),
        Status::Off | Status::Missing => {
            let result: Result<(), Retained<NSError>> =
                unsafe { msg_send![&*service, registerAndReturnError: _] };
            if status(&service) == Status::Approval {
                request_approval(&service, mtm)
            } else {
                result
            }
        }
    };
    if let Err(error) = result {
        alert(mtm, &error.localizedDescription()).runModal();
    }
    refresh(item);
}
