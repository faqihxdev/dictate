//! The blurred desktop behind Settings and the pill. A page's `backdrop-filter` only sees
//! the page itself, so the window system draws the blur: one rounded pane per window, under
//! the transparent page, which adds the tint, edge and shadow. Unlike the system's own
//! acrylic it stays on in unfocused windows and rounds to any radius.

use serde::Deserialize;
use tauri::WebviewWindow;

/// Where the blur sits, in physical px from the window's top left corner.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "GlassPane"))]
pub struct Pane {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

/// Moves the window's pane there over `ms`. `None` fades it out; `enter` fades it in
/// already in place. The first call for a window creates its pane, invisible until placed.
pub fn place(w: &WebviewWindow, pane: Option<Pane>, ms: u32, enter: bool) {
    let window = w.clone();
    let _ = w.run_on_main_thread(move || {
        if let Err(e) = platform::place(&window, pane, ms, enter) {
            log::warn!("No desktop blur: {e}");
        }
    });
}

#[cfg(windows)]
mod platform {
    use std::{
        cell::RefCell,
        collections::{hash_map::Entry, HashMap},
        time::Duration,
    };

    use tauri::{WebviewWindow, WindowEvent};
    use windows::{
        core::{h, Interface, Result, HSTRING},
        System::DispatcherQueueController,
        Win32::{
            Foundation::HWND,
            Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH},
            System::WinRT::{
                Composition::ICompositorDesktopInterop, CreateDispatcherQueueController, DispatcherQueueOptions,
                DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
            },
        },
        UI::Composition::{
            CompositionEasingFunction, CompositionObject, Compositor, Desktop::DesktopWindowTarget, RectangleClip,
            SpriteVisual,
        },
    };
    use windows_numerics::Vector2;

    use super::Pane;

    struct Stage {
        compositor: Compositor,
        /// The compositor needs a dispatcher queue on its thread for as long as it lives.
        _queue: DispatcherQueueController,
        glide: CompositionEasingFunction,
        leave: CompositionEasingFunction,
    }

    struct Glass {
        /// Ties the visuals to the window; dropping it removes them.
        _target: DesktopWindowTarget,
        sprite: SpriteVisual,
        clip: RectangleClip,
    }

    thread_local! {
        static STAGE: RefCell<Option<Stage>> = const { RefCell::new(None) };
        static PANES: RefCell<HashMap<isize, Glass>> = RefCell::default();
    }

    pub fn place(w: &WebviewWindow, pane: Option<Pane>, ms: u32, enter: bool) -> anyhow::Result<()> {
        let hwnd = HWND(w.hwnd()?.0 as _);
        let key = hwnd.0 as isize;
        STAGE.with_borrow_mut(|stage| {
            let stage = match stage {
                Some(stage) => stage,
                empty => empty.insert(Stage::new()?),
            };
            PANES.with_borrow_mut(|panes| {
                let glass = match panes.entry(key) {
                    Entry::Occupied(glass) => glass.into_mut(),
                    Entry::Vacant(empty) => {
                        let glass = empty.insert(stage.glass(hwnd)?);
                        // Settings is destroyed on close, and Windows may reuse its handle.
                        w.on_window_event(move |event| {
                            if matches!(event, WindowEvent::Destroyed) {
                                PANES.with_borrow_mut(|panes| panes.remove(&key));
                            }
                        });
                        glass
                    }
                };
                stage.place(glass, pane, ms, enter)
            })
        })?;
        Ok(())
    }

    impl Stage {
        fn new() -> Result<Self> {
            let queue = unsafe {
                CreateDispatcherQueueController(DispatcherQueueOptions {
                    dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_NONE,
                })?
            };
            let compositor = Compositor::new()?;
            let bezier = |x1, y1, x2, y2| -> Result<CompositionEasingFunction> {
                compositor
                    .CreateCubicBezierEasingFunction(Vector2 { X: x1, Y: y1 }, Vector2 { X: x2, Y: y2 })?
                    .cast()
            };
            // theme.css's --ease, and CSS ease-in.
            let (glide, leave) = (bezier(0.2, 0.8, 0.2, 1.0)?, bezier(0.42, 0.0, 1.0, 1.0)?);
            Ok(Self { compositor, _queue: queue, glide, leave })
        }

        fn glass(&self, hwnd: HWND) -> Result<Glass> {
            let on = 1i32;
            unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as _, 4)? };
            let interop: ICompositorDesktopInterop = self.compositor.cast()?;
            // Not topmost: the visuals sit under the web page, which is a child window.
            let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
            let sprite = self.compositor.CreateSpriteVisual()?;
            sprite.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
            sprite.SetBrush(&self.compositor.CreateHostBackdropBrush()?)?;
            sprite.SetOpacity(0.0)?;
            let clip = self.compositor.CreateRectangleClip()?;
            sprite.SetClip(&clip)?;
            target.SetRoot(&sprite)?;
            Ok(Glass { _target: target, sprite, clip })
        }

        fn place(&self, glass: &Glass, pane: Option<Pane>, ms: u32, enter: bool) -> Result<()> {
            let Some(pane) = pane else {
                return self.animate(&glass.sprite, h!("Opacity"), None, 0.0, ms, &self.leave);
            };
            let radius = Vector2 { X: pane.radius, Y: pane.radius };
            glass.clip.SetTopLeftRadius(radius)?;
            glass.clip.SetTopRightRadius(radius)?;
            glass.clip.SetBottomLeftRadius(radius)?;
            glass.clip.SetBottomRightRadius(radius)?;
            let glide = if enter { 0 } else { ms };
            for (edge, to) in [
                (h!("Left"), pane.x),
                (h!("Top"), pane.y),
                (h!("Right"), pane.x + pane.width),
                (h!("Bottom"), pane.y + pane.height),
            ] {
                self.animate(&glass.clip, edge, None, to, glide, &self.glide)?;
            }
            self.animate(&glass.sprite, h!("Opacity"), enter.then_some(0.0), 1.0, ms, &self.glide)
        }

        /// Runs in the system compositor, so it stays smooth whatever the app is doing.
        /// Without `from` it carries on from wherever the last animation got to.
        fn animate(
            &self,
            object: &impl Interface,
            property: &HSTRING,
            from: Option<f32>,
            to: f32,
            ms: u32,
            easing: &CompositionEasingFunction,
        ) -> Result<()> {
            let animation = self.compositor.CreateScalarKeyFrameAnimation()?;
            // Zero isn't a valid duration, so an instant move also starts at its end.
            let from = if ms == 0 { Some(to) } else { from };
            if let Some(from) = from {
                animation.InsertKeyFrame(0.0, from)?;
            }
            animation.InsertKeyFrameWithEasingFunction(1.0, to, easing)?;
            animation.SetDuration(Duration::from_millis(ms.max(1).into()).into())?;
            object.cast::<CompositionObject>()?.StartAnimation(property, &animation)
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use anyhow::Context;
    use objc2::{rc::Retained, MainThreadMarker};
    use objc2_app_kit::{
        NSAnimatablePropertyContainer, NSAnimationContext, NSAppearance, NSAppearanceCustomization,
        NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode,
        NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowOrderingMode,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use objc2_quartz_core::CAMediaTimingFunction;
    use tauri::WebviewWindow;

    use super::Pane;

    /// theme.css's --ease, and CSS ease-in.
    const GLIDE: [f32; 4] = [0.2, 0.8, 0.2, 1.0];
    const LEAVE: [f32; 4] = [0.42, 0.0, 1.0, 1.0];

    pub fn place(w: &WebviewWindow, pane: Option<Pane>, ms: u32, enter: bool) -> anyhow::Result<()> {
        let mtm = MainThreadMarker::new().context("not on the main thread")?;
        let window = unsafe { &*(w.ns_window()? as *const NSWindow) };
        let content = window.contentView().context("the window has no content view")?;
        let existing = content.subviews().iter().find_map(|v| v.downcast::<NSVisualEffectView>().ok());
        let glass = existing.unwrap_or_else(|| add(&content, mtm));
        let Some(pane) = pane else {
            animate(ms, LEAVE, || glass.animator().setAlphaValue(0.0));
            return Ok(());
        };
        let points = |px: f32| f64::from(px) / window.backingScaleFactor();
        let (width, height) = (points(pane.width), points(pane.height));
        // AppKit measures from the bottom of the window, the page from the top.
        let y = content.bounds().size.height - points(pane.y) - height;
        let frame = NSRect::new(NSPoint::new(points(pane.x), y), NSSize::new(width, height));
        if let Some(layer) = glass.layer() {
            layer.setCornerRadius(points(pane.radius));
        }
        if enter {
            animate(0, GLIDE, || {
                glass.animator().setAlphaValue(0.0);
                glass.animator().setFrame(frame);
            });
        }
        animate(ms, GLIDE, || {
            glass.animator().setAlphaValue(1.0);
            glass.animator().setFrame(frame);
        });
        Ok(())
    }

    fn add(content: &NSView, mtm: MainThreadMarker) -> Retained<NSVisualEffectView> {
        let glass = NSVisualEffectView::new(mtm);
        glass.setMaterial(NSVisualEffectMaterial::Popover);
        glass.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        // On even while another app has focus, which for the pill is always.
        glass.setState(NSVisualEffectState::Active);
        glass.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        // Settings grows downwards, so the pane keeps its distance from the top.
        glass.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin);
        glass.setWantsLayer(true);
        if let Some(layer) = glass.layer() {
            layer.setMasksToBounds(true);
        }
        glass.setAlphaValue(0.0);
        content.addSubview_positioned_relativeTo(&glass, NSWindowOrderingMode::Below, None);
        glass
    }

    fn animate(ms: u32, [x1, y1, x2, y2]: [f32; 4], change: impl FnOnce()) {
        NSAnimationContext::beginGrouping();
        let motion = NSAnimationContext::currentContext();
        motion.setDuration(f64::from(ms) / 1000.0);
        motion.setTimingFunction(Some(&CAMediaTimingFunction::functionWithControlPoints(x1, y1, x2, y2)));
        change();
        NSAnimationContext::endGrouping();
    }
}
