//! An opt-in mouse-only session event tap. The main run loop owns the tap, AX
//! window and feedback callback. AX and Quartz both use top-left screen points.
use objc2_foundation::{ns_string, MainThreadMarker, NSPoint, NSRect, NSSize, NSString};
use std::ffi::c_void;
use std::ptr::{self, NonNull};

type Ref = *mut c_void;
type Callback = extern "C" fn(Ref, u32, Ref, Ref) -> Ref;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: Ref);
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFEqual(a: Ref, b: Ref) -> u8;
    fn CFDictionaryCreate(
        allocator: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: isize,
        key_callbacks: Ref,
        value_callbacks: Ref,
    ) -> Ref;
    fn CFMachPortCreateRunLoopSource(allocator: Ref, port: Ref, order: isize) -> Ref;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRunLoopGetMain() -> Ref;
    fn CFRunLoopAddSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopSourceInvalidate(source: Ref);
    static kCFBooleanTrue: Ref;
    static kCFRunLoopCommonModes: Ref;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrustedWithOptions(options: Ref) -> u8;
    static kAXTrustedCheckOptionPrompt: Ref;
    fn AXUIElementCreateSystemWide() -> Ref;
    fn AXUIElementSetMessagingTimeout(element: Ref, seconds: f32) -> i32;
    fn AXUIElementCopyElementAtPosition(element: Ref, x: f32, y: f32, hit: *mut Ref) -> i32;
    fn AXUIElementCopyAttributeValue(element: Ref, attribute: Ref, value: *mut Ref) -> i32;
    fn AXUIElementSetAttributeValue(element: Ref, attribute: Ref, value: Ref) -> i32;
    fn AXUIElementIsAttributeSettable(element: Ref, attribute: Ref, yes: *mut u8) -> i32;
    fn AXUIElementGetPid(element: Ref, pid: *mut i32) -> i32;
    fn AXUIElementGetTypeID() -> usize;
    fn AXValueGetTypeID() -> usize;
    fn AXValueCreate(kind: u32, value: *const c_void) -> Ref;
    fn AXValueGetValue(value: Ref, kind: u32, output: Ref) -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        location: u32,
        placement: u32,
        options: u32,
        mask: u64,
        callback: Callback,
        data: Ref,
    ) -> Ref;
    fn CGEventTapEnable(port: Ref, enable: bool);
    fn CGEventCreateCopy(event: Ref) -> Ref;
    fn CGEventGetLocation(event: Ref) -> NSPoint;
    fn CGEventGetFlags(event: Ref) -> u64;
    fn CGEventTapPostEvent(proxy: Ref, event: Ref);
    fn CGEventPost(location: u32, event: Ref);
}

const DOWN: u32 = 1;
const UP: u32 = 2;
const DRAG: u32 = 6;
const DISABLED_TIMEOUT: u32 = u32::MAX - 1;
const DISABLED_INPUT: u32 = u32::MAX;
const SESSION: u32 = 1;
const ANNOTATED_SESSION: u32 = 2;
const COMMAND: u64 = 1 << 20;
const OTHER_MODIFIERS: u64 = (1 << 17) | (1 << 18) | (1 << 19) | (1 << 23);
const AX_POINT: u32 = 1;
const AX_SIZE: u32 = 2;

fn command_only(flags: u64) -> bool {
    flags & (COMMAND | OTHER_MODIFIERS) == COMMAND
}

fn passed_threshold(start: NSPoint, point: NSPoint) -> bool {
    (point.x - start.x).hypot(point.y - start.y) >= 4.0
}

// Every Owned here comes from a Core Foundation create/copy function. Pointer
// ownership stays on the main thread and each reference is released once.
struct Owned(NonNull<c_void>);
impl Owned {
    fn new(raw: Ref) -> Option<Self> {
        NonNull::new(raw).map(Self)
    }
    fn raw(&self) -> Ref {
        self.0.as_ptr()
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.raw()) };
    }
}

fn cf_string(s: &NSString) -> Ref {
    // NSString and CFString are toll-free bridged.
    (s as *const NSString).cast_mut().cast()
}

pub fn trusted(prompt: bool) -> bool {
    unsafe {
        let options = prompt
            .then(|| {
                Owned::new(CFDictionaryCreate(
                    ptr::null_mut(),
                    &raw const kAXTrustedCheckOptionPrompt,
                    &raw const kCFBooleanTrue,
                    1,
                    ptr::null_mut(),
                    ptr::null_mut(),
                ))
            })
            .flatten();
        AXIsProcessTrustedWithOptions(options.as_ref().map_or(ptr::null_mut(), Owned::raw)) != 0
    }
}

fn attr(element: &Owned, name: &NSString) -> Option<Owned> {
    let mut value = ptr::null_mut();
    let result =
        unsafe { AXUIElementCopyAttributeValue(element.raw(), cf_string(name), &mut value) };
    (result == 0).then(|| Owned::new(value)).flatten()
}

fn is_string(value: &Owned, expected: &NSString) -> bool {
    unsafe { CFEqual(value.raw(), cf_string(expected)) != 0 }
}

struct Window(Owned);
impl Window {
    fn at(system: &Owned, point: NSPoint) -> Option<Self> {
        let mut raw = ptr::null_mut();
        if unsafe {
            AXUIElementCopyElementAtPosition(system.raw(), point.x as f32, point.y as f32, &mut raw)
        } != 0
        {
            return None;
        }
        let hit = Owned::new(raw)?;
        let role = attr(&hit, ns_string!("AXRole"))?;
        if [
            "AXMenu",
            "AXMenuBar",
            "AXMenuBarItem",
            "AXMenuItem",
            "AXDockItem",
        ]
        .iter()
        .any(|name| is_string(&role, &NSString::from_str(name)))
        {
            return None;
        }
        let window = if is_string(&role, ns_string!("AXWindow")) {
            hit
        } else {
            attr(&hit, ns_string!("AXWindow"))?
        };
        if unsafe { CFGetTypeID(window.raw()) != AXUIElementGetTypeID() } {
            return None;
        }
        let mut pid = 0;
        if unsafe { AXUIElementGetPid(window.raw(), &mut pid) } != 0
            || pid <= 0
            || pid as u32 == std::process::id()
        {
            return None;
        }
        let subrole = attr(&window, ns_string!("AXSubrole"))?;
        if ![
            ns_string!("AXStandardWindow"),
            ns_string!("AXDialog"),
            ns_string!("AXFloatingWindow"),
        ]
        .iter()
        .any(|name| is_string(&subrole, name))
        {
            return None;
        }
        if attr(&window, ns_string!("AXFullScreen"))
            .is_some_and(|v| unsafe { CFEqual(v.raw(), kCFBooleanTrue) != 0 })
        {
            return None;
        }
        let mut movable = 0;
        if unsafe {
            AXUIElementIsAttributeSettable(
                window.raw(),
                cf_string(ns_string!("AXPosition")),
                &mut movable,
            )
        } != 0
            || movable == 0
        {
            return None;
        }
        Some(Self(window))
    }

    fn frame(&self) -> Option<NSRect> {
        let position = attr(&self.0, ns_string!("AXPosition"))?;
        let size = attr(&self.0, ns_string!("AXSize"))?;
        let mut origin = NSPoint::default();
        let mut dimensions = NSSize::default();
        // Check the CF type and AX value kind before decoding into sized output.
        unsafe {
            if CFGetTypeID(position.raw()) != AXValueGetTypeID()
                || CFGetTypeID(size.raw()) != AXValueGetTypeID()
                || AXValueGetValue(position.raw(), AX_POINT, (&raw mut origin).cast()) == 0
                || AXValueGetValue(size.raw(), AX_SIZE, (&raw mut dimensions).cast()) == 0
            {
                return None;
            }
        }
        (dimensions.width > 0. && dimensions.height > 0.).then(|| NSRect::new(origin, dimensions))
    }

    fn move_to(&self, position: NSRect) -> Option<NSRect> {
        let encoded =
            Owned::new(unsafe { AXValueCreate(AX_POINT, (&raw const position.origin).cast()) })?;
        let result = unsafe {
            AXUIElementSetAttributeValue(
                self.0.raw(),
                cf_string(ns_string!("AXPosition")),
                encoded.raw(),
            )
        };
        if result != 0 {
            return None;
        }
        Some(self.frame().unwrap_or(position))
    }
}

struct Hold {
    window: Window,
    start: NSPoint,
    frame: NSRect,
    // Preserve the original down (including click count, time and flags) until
    // motion commits the drag. An ordinary Command-click reaches its app in order.
    pending_down: Option<Owned>,
}

struct State {
    system: Owned,
    port: Ref,
    held: Option<Hold>,
    swallow_until_up: bool,
    feedback: Box<dyn Fn(Option<NSRect>)>,
}
impl State {
    fn end(&mut self, proxy: Ref) {
        if let Some(hold) = self.held.take() {
            if let Some(down) = hold.pending_down {
                unsafe {
                    if proxy.is_null() {
                        CGEventPost(ANNOTATED_SESSION, down.raw());
                    } else {
                        CGEventTapPostEvent(proxy, down.raw());
                    }
                }
            }
            (self.feedback)(None);
        }
    }

    fn handle(&mut self, proxy: Ref, kind: u32, event: Ref) -> Ref {
        if kind == DISABLED_TIMEOUT || kind == DISABLED_INPUT {
            self.end(proxy);
            self.swallow_until_up = false;
            unsafe { CGEventTapEnable(self.port, true) };
            return event;
        }
        if kind == DOWN {
            self.end(proxy);
            self.swallow_until_up = false;
            if !command_only(unsafe { CGEventGetFlags(event) }) {
                return event;
            }
            let point = unsafe { CGEventGetLocation(event) };
            let Some(window) = Window::at(&self.system, point) else {
                return event;
            };
            let Some(frame) = window.frame() else {
                return event;
            };
            if !(frame.origin.x..frame.origin.x + frame.size.width).contains(&point.x)
                || !(frame.origin.y..frame.origin.y + frame.size.height).contains(&point.y)
            {
                return event;
            }
            let Some(down) = Owned::new(unsafe { CGEventCreateCopy(event) }) else {
                return event;
            };
            self.held = Some(Hold {
                window,
                start: point,
                frame,
                pending_down: Some(down),
            });
            (self.feedback)(Some(frame));
            return ptr::null_mut();
        }
        if self.swallow_until_up {
            if kind == UP {
                self.swallow_until_up = false;
            }
            return ptr::null_mut();
        }
        let Some(hold) = self.held.as_mut() else {
            return event;
        };
        let committed = hold.pending_down.is_none();
        if kind == UP || !command_only(unsafe { CGEventGetFlags(event) }) {
            self.end(proxy);
            self.swallow_until_up = committed && kind != UP;
            return if committed { ptr::null_mut() } else { event };
        }
        let point = unsafe { CGEventGetLocation(event) };
        if !committed && !passed_threshold(hold.start, point) {
            return ptr::null_mut();
        }
        let next = NSPoint::new(
            hold.frame.origin.x + point.x - hold.start.x,
            hold.frame.origin.y + point.y - hold.start.y,
        );
        if let Some(frame) = hold.window.move_to(NSRect::new(next, hold.frame.size)) {
            hold.pending_down = None;
            (self.feedback)(Some(frame));
            ptr::null_mut()
        } else {
            self.end(proxy);
            self.swallow_until_up = committed;
            if committed {
                ptr::null_mut()
            } else {
                event
            }
        }
    }
}

extern "C" fn callback(proxy: Ref, kind: u32, event: Ref, context: Ref) -> Ref {
    // The box is stable and all deliveries happen on the main run loop.
    unsafe { (&mut *context.cast::<State>()).handle(proxy, kind, event) }
}

pub struct WindowDrag {
    state: Box<State>,
    port: Owned,
    source: Owned,
}

impl WindowDrag {
    pub fn start(feedback: impl Fn(Option<NSRect>) + 'static) -> Result<Self, &'static str> {
        MainThreadMarker::new().ok_or("Window dragging must be enabled on the main thread.")?;
        if !trusted(false) {
            return Err("Allow Mouse Tail in Privacy & Security → Accessibility.");
        }
        let system = Owned::new(unsafe { AXUIElementCreateSystemWide() })
            .ok_or("Accessibility is unavailable.")?;
        unsafe { AXUIElementSetMessagingTimeout(system.raw(), 0.04) };
        let mut state = Box::new(State {
            system,
            port: ptr::null_mut(),
            held: None,
            swallow_until_up: false,
            feedback: Box::new(feedback),
        });
        let mask = (1 << DOWN) | (1 << UP) | (1 << DRAG);
        let port = Owned::new(unsafe { CGEventTapCreate(SESSION,0,0,mask,callback,(&raw mut *state).cast()) })
            .ok_or("macOS could not start the mouse event tap. Check Mouse Tail’s Accessibility access, then try again.")?;
        state.port = port.raw();
        let source =
            Owned::new(unsafe { CFMachPortCreateRunLoopSource(ptr::null_mut(), port.raw(), 0) })
                .ok_or("macOS could not attach the mouse event tap.")?;
        unsafe {
            CFRunLoopAddSource(CFRunLoopGetMain(), source.raw(), kCFRunLoopCommonModes);
            CGEventTapEnable(port.raw(), true);
        }
        Ok(Self {
            state,
            port,
            source,
        })
    }
}
impl Drop for WindowDrag {
    fn drop(&mut self) {
        unsafe {
            CGEventTapEnable(self.port.raw(), false);
            CFRunLoopSourceInvalidate(self.source.raw());
            CFMachPortInvalidate(self.port.raw());
        }
        self.state.end(ptr::null_mut());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_command_and_drag_threshold() {
        assert!(command_only(COMMAND));
        assert!(command_only(COMMAND | (1 << 16))); // Caps Lock is independent.
        for bit in [17, 18, 19, 23] {
            assert!(!command_only(COMMAND | (1 << bit)));
        }
        assert!(!command_only(0));
        let p = NSPoint::new(-200., 40.);
        assert!(!passed_threshold(p, NSPoint::new(-198., 41.)));
        assert!(passed_threshold(p, NSPoint::new(-200., 44.)));
    }
}
