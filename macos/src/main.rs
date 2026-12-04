mod login;
mod outline;
mod window_drag;
use outline::Outline;
use window_drag::WindowDrag;
mod settings;
mod trail;
use settings::{Preset, Settings};

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use trail::Trail;

fn dark_appearance(mtm: MainThreadMarker) -> bool {
    let appearance = NSApplication::sharedApplication(mtm).effectiveAppearance();
    // AppKit provides these immutable appearance name constants.
    let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    appearance
        .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[light, dark]))
        .as_deref()
        == Some(dark)
}

const LOGIN_ITEM_TAG: isize = 101;

struct CanvasState {
    trail: Rc<RefCell<Trail>>,
    origin: NSPoint,
    outline: Rc<RefCell<Outline>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CanvasState]
    struct Canvas;

    impl Canvas {
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe { let _: () = msg_send![super(self), viewDidChangeEffectiveAppearance]; }
            let mut trail = self.ivars().trail.borrow_mut();
            trail.dark = dark_appearance(self.mtm());
            trail.settings = trail.preset.settings(trail.settings, trail.dark);
            drop(trail);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, dirty: NSRect) {
            // Clear expired pixels even when the new trail is empty.
            NSRectFillUsingOperation(dirty, NSCompositingOperation::Clear);
            let now = Instant::now();
            let trail = self.ivars().trail.borrow();
            trail.draw(self.ivars().origin, now);
            self.ivars().outline.borrow().draw(self.ivars().origin, &trail, now);
        }
    }
);

struct Overlay {
    window: Retained<NSWindow>,
    view: Retained<Canvas>,
    frame: NSRect,
}

impl Overlay {
    fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        trail: Rc<RefCell<Trail>>,
        outline: Rc<RefCell<Outline>>,
    ) -> Self {
        let local = NSRect::new(NSPoint::default(), frame.size);
        let allocated = Canvas::alloc(mtm).set_ivars(CanvasState {
            trail,
            origin: frame.origin,
            outline,
        });
        let view: Retained<Canvas> = unsafe { msg_send![super(allocated), initWithFrame: local] };
        let window = unsafe {
            let w = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            w.setReleasedWhenClosed(false);
            w
        };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(true);
        window.setLevel(NSStatusWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        window.setContentView(Some(&view));
        window.orderFrontRegardless();
        Self {
            window,
            view,
            frame,
        }
    }

    fn invalidate(&self, rect: NSRect) {
        let clipped = NSIntersectionRect(rect, self.frame);
        if !NSIsEmptyRect(clipped) {
            let origin = NSPoint::new(
                clipped.origin.x - self.frame.origin.x,
                clipped.origin.y - self.frame.origin.y,
            );
            self.view
                .setNeedsDisplayInRect(NSRect::new(origin, clipped.size));
        }
    }
}

const SAMPLE_INTERVAL: Duration = Duration::from_millis(20);
const IDLE_INTERVAL: Duration = Duration::from_millis(125);

#[derive(Default)]
struct State {
    trail: Rc<RefCell<Trail>>,
    overlays: RefCell<Vec<Overlay>>,
    paused: Cell<bool>,
    window_drag: RefCell<Option<WindowDrag>>,
    outline: Rc<RefCell<Outline>>,
    primary_top: Cell<f64>,
    outline_timer: RefCell<Option<Retained<NSTimer>>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    idle: Cell<bool>,
    last_pointer: Cell<NSPoint>,
    movement_monitors: RefCell<Vec<Retained<AnyObject>>>,
    status: OnceCell<Retained<NSStatusItem>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    struct Controller;

    unsafe impl NSObjectProtocol for Controller {}
    unsafe impl NSMenuDelegate for Controller {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, menu: &NSMenu) {
            if let Some(item) = menu.itemWithTag(LOGIN_ITEM_TAG) {
                login::refresh(&item);
            }
        }
    }

    unsafe impl NSApplicationDelegate for Controller {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _: &NSNotification) {
            self.apply_preset(Preset::load());
            self.rebuild();
            self.wait_for_motion();
            if NSUserDefaults::standardUserDefaults().boolForKey(ns_string!("commandDragWindows"))
                && window_drag::trusted(false) {
                let _ = self.start_window_drag();
            }
            self.setup_menu();
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn terminating(&self, _: &NSNotification) {
            self.stop_tracking();
            self.stop_window_drag();
        }

        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn screens_changed(&self, _: &NSNotification) { self.rebuild(); }
    }

    impl Controller {
        #[unsafe(method(tick:))]
        fn tick(&self, _: &NSTimer) {
            let state = self.ivars();
            if state.paused.get() { return; }
            if state.idle.get() {
                self.wake_on_motion();
                return;
            }
            // Defer removing monitors until their callbacks have returned.
            self.remove_movement_monitors();
            let point = NSEvent::mouseLocation();
            let previous = state.last_pointer.replace(point);
            let mut trail = state.trail.borrow_mut();
            let before = trail.bounds();
            trail.sample(point, Instant::now());
            let after = trail.bounds();
            drop(trail);
            for overlay in state.overlays.borrow().iter() {
                for rect in [before, after].into_iter().flatten() { overlay.invalidate(rect); }
            }
            if point == previous && after.is_none() {
                self.wait_for_motion();
            }
        }

        #[unsafe(method(redrawOutline:))]
        fn redraw_outline(&self, _: &NSTimer) { self.invalidate_outline(); }

        #[unsafe(method(toggleWindowDrag:))]
        fn toggle_window_drag(&self, item: &NSMenuItem) {
            let enabled = self.ivars().window_drag.borrow().is_some();
            if enabled {
                self.stop_window_drag();
            } else {
                if !window_drag::trusted(true) {
                    self.drag_message("Allow Mouse Tail in System Settings → Privacy & Security → Accessibility. Then choose Move Windows with ⌘-Drag again.");
                    return;
                }
                if let Err(message) = self.start_window_drag() {
                    self.drag_message(message);
                    return;
                }
            }
            item.setState(isize::from(!enabled));
            NSUserDefaults::standardUserDefaults().setBool_forKey(!enabled, ns_string!("commandDragWindows"));
        }

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, item: &NSMenuItem) {
            login::toggle(item, self.mtm());
        }

        #[unsafe(method(selectPreset:))]
        fn select_preset(&self, item: &NSMenuItem) {
            if let Some(preset) = Preset::from_tag(item.tag()) {
                if NSColorPanel::sharedColorPanelExists(self.mtm()) {
                    NSColorPanel::sharedColorPanel(self.mtm()).orderOut(None);
                }
                self.apply_preset(preset);
                preset.save();
                self.setup_menu();
            }
        }

        #[unsafe(method(chooseColor:))]
        fn choose_color(&self, _: &NSMenuItem) {
            let [r, g, b] = {
                let trail = self.ivars().trail.borrow();
                trail.settings.color_at(trail.dark, 0)
            };
            let panel = NSColorPanel::sharedColorPanel(self.mtm());
            panel.setShowsAlpha(false);
            panel.setContinuous(true);
            unsafe { panel.setAction(None); }
            panel.setColor(&NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0));
            // The controller implements colorChanged: and lives for the application lifetime.
            unsafe {
                panel.setTarget(Some(self));
                panel.setAction(Some(sel!(colorChanged:)));
            }
            #[allow(deprecated)]
            NSApplication::sharedApplication(self.mtm()).activateIgnoringOtherApps(true);
            panel.makeKeyAndOrderFront(None);
        }

        #[unsafe(method(colorChanged:))]
        fn color_changed(&self, panel: &NSColorPanel) {
            if let Some(color) = panel.color().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()) {
                self.update_settings(|s| s.set_solid_color([color.redComponent(), color.greenComponent(), color.blueComponent()]));
            }
        }

        #[unsafe(method(setWidth:))]
        fn set_width(&self, item: &NSMenuItem) {
            self.update_settings(|s| s.width = item.tag() as f64);

        }

        #[unsafe(method(setOpacity:))]
        fn set_opacity(&self, item: &NSMenuItem) {
            self.update_settings(|s| s.opacity = item.tag() as f64 / 100.0);

        }

        #[unsafe(method(setFade:))]
        fn set_fade(&self, item: &NSMenuItem) {
            self.update_settings(|s| s.fade_ms = item.tag() as u64);

        }

        #[unsafe(method(toggle:))]
        fn toggle(&self, item: &NSMenuItem) {
            let state = self.ivars();
            let paused = !state.paused.get();
            state.paused.set(paused);
            if paused { self.stop_tracking(); } else { self.wait_for_motion(); }
            state.trail.borrow_mut().clear();
            for overlay in state.overlays.borrow().iter() {
                overlay.view.setNeedsDisplay(true);
            }
            item.setTitle(if paused { ns_string!("Resume") } else { ns_string!("Pause") });
        }
    }
);

impl Controller {
    fn drag_message(&self, text: &str) {
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(ns_string!("Move Windows with ⌘-Drag"));
        alert.setInformativeText(&NSString::from_str(text));
        alert.runModal();
    }

    fn start_window_drag(&self) -> Result<(), &'static str> {
        let controller = Weak::from(self);
        let drag = WindowDrag::start(move |frame| {
            if let Some(controller) = controller.load() {
                controller.set_outline(frame);
            }
        })?;
        *self.ivars().window_drag.borrow_mut() = Some(drag);
        Ok(())
    }

    fn stop_window_drag(&self) {
        self.ivars().window_drag.borrow_mut().take();
        self.set_outline(None);
    }

    fn invalidate_outline(&self) {
        let state = self.ivars();
        let damage = state
            .outline
            .borrow()
            .damage(state.trail.borrow().settings.width);
        for overlay in state.overlays.borrow().iter() {
            for rect in damage {
                overlay.invalidate(rect);
            }
        }
    }

    fn set_outline(&self, frame: Option<NSRect>) {
        let state = self.ivars();
        self.invalidate_outline();
        state
            .outline
            .borrow_mut()
            .set_frame(frame, state.primary_top.get());
        self.invalidate_outline();
        if frame.is_some() && state.trail.borrow().settings.animated {
            state.trail.borrow_mut().start_color_clock(Instant::now());
            if state.outline_timer.borrow().is_none() {
                // AppKit runs redrawOutline: on this main-thread controller.
                let timer = unsafe {
                    let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                        1.0 / 30.0,
                        self,
                        sel!(redrawOutline:),
                        None,
                        true,
                    );
                    NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
                    timer
                };
                *state.outline_timer.borrow_mut() = Some(timer);
            }
        } else if let Some(timer) = state.outline_timer.borrow_mut().take() {
            timer.invalidate();
        }
    }

    fn schedule_timer(&self, interval: Duration) {
        self.cancel_timer();
        // Both the run loop and the tick: target belong to the main thread.
        let timer = unsafe {
            let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                interval.as_secs_f64(),
                self,
                sel!(tick:),
                None,
                true,
            );
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };
        *self.ivars().timer.borrow_mut() = Some(timer);
    }

    fn cancel_timer(&self) {
        if let Some(timer) = self.ivars().timer.borrow_mut().take() {
            timer.invalidate();
        }
    }

    fn remove_movement_monitors(&self) {
        for token in self.ivars().movement_monitors.borrow_mut().drain(..) {
            // Each token comes from one matching AppKit add-monitor call.
            unsafe { NSEvent::removeMonitor(&token) };
        }
    }

    fn stop_tracking(&self) {
        self.cancel_timer();
        self.remove_movement_monitors();
    }

    fn wait_for_motion(&self) {
        let state = self.ivars();
        state.idle.set(true);
        state.last_pointer.set(NSEvent::mouseLocation());
        let mask = NSEventMask::MouseMoved
            | NSEventMask::LeftMouseDragged
            | NSEventMask::RightMouseDragged
            | NSEventMask::OtherMouseDragged;
        let controller = Weak::from(self);
        let local_controller = controller.clone();
        let global = RcBlock::new(move |_: NonNull<NSEvent>| {
            if let Some(controller) = controller.load() {
                controller.wake_on_motion();
            }
        });
        let local = RcBlock::new(move |event: NonNull<NSEvent>| {
            if let Some(controller) = local_controller.load() {
                controller.wake_on_motion();
            }
            event.as_ptr()
        });
        // Mouse and drag events only. AppKit delivers both handlers on the main thread.
        // The local handler always returns the original event, preserving normal input.
        let global = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global);
        let local = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) };
        state
            .movement_monitors
            .borrow_mut()
            .extend([global, local].into_iter().flatten());
        // Also detect cursor changes that do not produce a monitor event.
        self.schedule_timer(IDLE_INTERVAL);
    }

    fn wake_on_motion(&self) {
        let state = self.ivars();
        if state.paused.get() || !state.idle.get() {
            return;
        }
        let point = NSEvent::mouseLocation();
        let previous = state.last_pointer.replace(point);
        if point == previous {
            return;
        }
        state.idle.set(false);
        let now = Instant::now();
        let mut trail = state.trail.borrow_mut();
        trail.clear();
        // Keep the first stroke from starting one full sampling interval late.
        trail.sample(previous, now - SAMPLE_INTERVAL);
        trail.sample(point, now);
        drop(trail);
        self.schedule_timer(SAMPLE_INTERVAL);
    }

    fn rebuild(&self) {
        let state = self.ivars();
        state.trail.borrow_mut().clear();
        let mut overlays = state.overlays.borrow_mut();
        for old in overlays.drain(..) {
            old.window.close();
        }
        let screens = NSScreen::screens(self.mtm());
        if let Some(primary) = screens.firstObject() {
            let frame = primary.frame();
            state.primary_top.set(frame.origin.y + frame.size.height);
        }
        for screen in screens.iter() {
            overlays.push(Overlay::new(
                self.mtm(),
                screen.frame(),
                state.trail.clone(),
                state.outline.clone(),
            ));
        }
    }

    fn apply_preset(&self, preset: Preset) {
        let state = self.ivars();
        let mut trail = state.trail.borrow_mut();
        trail.clear();
        trail.dark = dark_appearance(self.mtm());
        trail.preset = preset;
        trail.settings = preset.settings(Settings::load(), trail.dark);
        drop(trail);
        for overlay in state.overlays.borrow().iter() {
            overlay.view.setNeedsDisplay(true);
        }
    }

    fn update_settings(&self, change: impl FnOnce(&mut Settings)) {
        let state = self.ivars();
        let mut trail = state.trail.borrow_mut();
        let before = trail.bounds();
        let previous = trail.settings;
        change(&mut trail.settings);
        if trail.settings == previous {
            return;
        }
        let was_preset = trail.preset != Preset::Custom;
        if was_preset {
            trail.preset = Preset::Custom;
            Preset::Custom.save();
        }
        trail.settings.save();
        let after = trail.bounds();
        drop(trail);
        self.setup_menu();
        for overlay in state.overlays.borrow().iter() {
            for rect in [before, after].into_iter().flatten() {
                overlay.invalidate(rect);
            }
        }
    }

    fn add_choices(
        &self,
        menu: &NSMenu,
        title: &str,
        unit: &str,
        values: &[isize],
        selected: isize,
        action: objc2::runtime::Sel,
    ) {
        let mtm = self.mtm();
        let heading = NSMenuItem::new(mtm);
        heading.setTitle(&NSString::from_str(title));
        let choices = NSMenu::new(mtm);
        for &value in values {
            // Callers supply a selector accepting a menu item on this controller.
            let choice = unsafe {
                let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(&format!("{value}{unit}")),
                    Some(action),
                    ns_string!(""),
                );
                item.setTarget(Some(self));
                item
            };
            choice.setTag(value);
            choice.setState(isize::from(value == selected));
            choices.addItem(&choice);
        }
        heading.setSubmenu(Some(&choices));
        menu.addItem(&heading);
    }

    fn setup_menu(&self) {
        let mtm = self.mtm();
        let item = self.ivars().status.get_or_init(|| {
            let item =
                NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
            if let Some(button) = item.button(mtm) {
                let name = ns_string!("Mouse Tail");
                let data = NSData::with_bytes(include_bytes!("../assets/menu-mouse.svg"));
                if let Some(icon) = NSImage::initWithData(NSImage::alloc(), &data) {
                    icon.setTemplate(true);
                    icon.setAccessibilityDescription(Some(name));
                    button.setImage(Some(&icon));
                } else {
                    button.setTitle(name);
                }
                button.setToolTip(Some(name));
            }
            item
        });
        let menu = NSMenu::new(mtm);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        // Both targets outlive their menu items and implement these selectors.
        unsafe {
            let toggle = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                if self.ivars().paused.get() {
                    ns_string!("Resume")
                } else {
                    ns_string!("Pause")
                },
                Some(sel!(toggle:)),
                ns_string!(""),
            );
            toggle.setTarget(Some(self));
            menu.addItem(&toggle);
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            let heading = NSMenuItem::new(mtm);
            heading.setTitle(ns_string!("Presets"));
            let presets = NSMenu::new(mtm);
            let active = self.ivars().trail.borrow().preset;
            for preset in Preset::ALL {
                let entry = NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(preset.name()),
                    Some(sel!(selectPreset:)),
                    ns_string!(""),
                );
                entry.setTag(preset as isize);
                entry.setTarget(Some(self));
                entry.setState(isize::from(active == preset));
                presets.addItem(&entry);
            }
            heading.setSubmenu(Some(&presets));
            menu.addItem(&heading);
            let color = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                ns_string!("Trail Color…"),
                Some(sel!(chooseColor:)),
                ns_string!(""),
            );
            color.setTarget(Some(self));
            menu.addItem(&color);
            let settings = self.ivars().trail.borrow().settings;
            self.add_choices(
                &menu,
                "Width",
                " pt",
                &[1, 2, 4, 6, 8, 12, 16, 20],
                settings.width as isize,
                sel!(setWidth:),
            );
            self.add_choices(
                &menu,
                "Opacity",
                "%",
                &[10, 25, 50, 75, 95, 100],
                (settings.opacity * 100.0).round() as isize,
                sel!(setOpacity:),
            );
            self.add_choices(
                &menu,
                "Fade Duration",
                " ms",
                &[50, 100, 200, 300, 500, 750, 1000, 1500, 2000],
                settings.fade_ms as isize,
                sel!(setFade:),
            );
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            let move_item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                ns_string!("Move Windows with ⌘-Drag"),
                Some(sel!(toggleWindowDrag:)),
                ns_string!(""),
            );
            move_item.setTarget(Some(self));
            move_item.setState(isize::from(self.ivars().window_drag.borrow().is_some()));
            menu.addItem(&move_item);
            let login_item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                ns_string!("Start at Login"),
                Some(sel!(toggleLogin:)),
                ns_string!(""),
            );
            login_item.setTag(LOGIN_ITEM_TAG);
            login_item.setTarget(Some(self));
            login::refresh(&login_item);
            menu.addItem(&login_item);
            let quit = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                ns_string!("Quit Mouse Tail"),
                Some(sel!(terminate:)),
                ns_string!("q"),
            );
            quit.setTarget(Some(&NSApplication::sharedApplication(mtm)));
            menu.addItem(&quit);
        }
        item.setMenu(Some(&menu));
    }
}

fn main() {
    let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let allocated = Controller::alloc(mtm).set_ivars(State::default());
    let controller: Retained<Controller> = unsafe { msg_send![super(allocated), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
    app.run();
}
