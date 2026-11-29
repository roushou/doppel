//! Touching this Mac takes control from the sessions driving it: a
//! listen-only event tap on the main run loop sees the person's mouse and
//! keyboard. Only the hardware's events count: an event a process posted
//! (the agent's input, or anything an agent ran) carries that process's id,
//! the window server's for the hardware carries 0.
//!
//! Watching needs Input Monitoring, asked for the first time a session
//! drives this Mac. Without it, touching the Mac takes nothing; Pause and
//! the consent panel still work.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::time::Duration;

use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventMask, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType, CGPreflightListenEventAccess, CGRequestListenEventAccess,
};

use super::SHOWN;

/// After Hand Back, how long the person must leave the Mac alone before
/// touching it takes control again: moving the mouse away from the menu
/// doesn't take it straight back.
const SETTLE: Duration = Duration::from_secs(1);

/// The events that are the person touching the Mac.
const TOUCHES: [CGEventType; 13] = [
    CGEventType::MouseMoved,
    CGEventType::LeftMouseDown,
    CGEventType::LeftMouseUp,
    CGEventType::LeftMouseDragged,
    CGEventType::RightMouseDown,
    CGEventType::RightMouseUp,
    CGEventType::RightMouseDragged,
    CGEventType::OtherMouseDown,
    CGEventType::OtherMouseUp,
    CGEventType::OtherMouseDragged,
    CGEventType::ScrollWheel,
    CGEventType::KeyDown,
    CGEventType::FlagsChanged,
];

/// The event tap, while it runs on the main run loop.
#[derive(Debug)]
pub(super) struct Tap {
    port: CFRetained<CFMachPort>,
}

impl Tap {
    /// Watches the person's input, if they allowed Input Monitoring; asks
    /// them once otherwise (`asked` says whether it was already asked).
    pub(super) fn start(asked: &mut bool) -> Option<Self> {
        if !CGPreflightListenEventAccess() {
            if !*asked {
                *asked = true;
                eprintln!(
                    "doppeld: touching this Mac takes control once Doppel has Input Monitoring"
                );
                // Adds Doppel to the list in System Settings, and asks.
                let _ = CGRequestListenEventAccess();
            }
            return None;
        }
        let mask: CGEventMask = TOUCHES.iter().fold(0, |mask, kind| mask | 1 << kind.0);
        // SAFETY: `touched` has the callback's signature and uses no user
        // info; the tap is listen-only, so it hands back each event as is.
        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::HIDEventTap,
                CGEventTapPlacement::TailAppendEventTap,
                CGEventTapOptions::ListenOnly,
                mask,
                Some(touched),
                ptr::null_mut(),
            )
        }?;
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)?;
        // SAFETY: a static CoreFoundation constant.
        let modes = unsafe { kCFRunLoopCommonModes };
        CFRunLoop::main()?.add_source(Some(&source), modes);
        Some(Self { port })
    }

    /// Whether `event` came from the hardware: the person's own.
    fn from_the_hardware(event: &CGEvent) -> bool {
        CGEvent::integer_value_field(Some(event), CGEventField::EventSourceUnixProcessID) == 0
    }

    /// Turns the tap back on after macOS turned it off (a slow callback).
    fn reenable(&self) {
        CGEvent::tap_enable(&self.port, true);
    }
}

/// Whether a touch takes control now, from the person's last touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Settle {
    /// A touch takes control.
    #[default]
    Settled,
    /// Handed back: a touch before this event time (nanoseconds since
    /// startup) only moves it on.
    Until(u64),
}

impl Settle {
    /// Settling from now, after Hand Back.
    pub(super) fn from_now() -> Self {
        // An event made now carries the time in the events' own base.
        let now = CGEvent::new(None).map_or(0, |event| CGEvent::timestamp(Some(&event)));
        Self::Until(now.saturating_add(settle_nanos()))
    }

    /// A touch at `at`: whether it takes control, and the next state.
    pub(super) fn touched(self, at: u64) -> (bool, Self) {
        match self {
            Self::Until(until) if at < until => {
                (false, Self::Until(at.saturating_add(settle_nanos())))
            }
            Self::Until(_) | Self::Settled => (true, Self::Settled),
        }
    }
}

fn settle_nanos() -> u64 {
    u64::try_from(SETTLE.as_nanos()).unwrap_or(u64::MAX)
}

/// The tap's callback, on the main thread.
unsafe extern "C-unwind" fn touched(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: the tap hands a valid event for the call's length.
    let seen = unsafe { event.as_ref() };
    SHOWN.with(|cell| {
        let Ok(mut shown) = cell.try_borrow_mut() else {
            return;
        };
        let Some(shown) = shown.as_mut() else {
            return;
        };
        if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput
        {
            if let Some(tap) = &shown.tap {
                tap.reenable();
            }
        } else if Tap::from_the_hardware(seen) {
            shown.touched(CGEvent::timestamp(Some(seen)));
        }
    });
    event.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_hand_back_a_touch_takes_control_only_once_the_person_settled() {
        let second = settle_nanos();
        let (taken, next) = Settle::Until(10 * second).touched(9 * second);
        assert!(!taken);
        // Still moving: it waits a while after this touch.
        assert_eq!(next, Settle::Until(10 * second));
        let (taken, next) = next.touched(10 * second + 1);
        assert!(taken);
        assert_eq!(next, Settle::Settled);
        assert_eq!(Settle::Settled.touched(0), (true, Settle::Settled));
    }
}
