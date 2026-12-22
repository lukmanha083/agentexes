//! The pins of the chip, as containers hold them (contract C2 §6.7): a
//! pin is one container's at a time, and an edge of a watched pin is an
//! event for the instance that holds it.

use core::ffi::c_void;
use core::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use edge_core::Errno;
use esp_idf_svc::sys;

use crate::container::Shared;
use crate::lock;

/// The pins no container gets: 1 and 3 are the console's, 6 to 11 the
/// flash chip's.
const KEPT: u64 = 1 << 1 | 1 << 3 | 0x3f << 6;
/// Edges that may wait for the watcher; one more is lost.
const QUEUE: u32 = 32;

/// How a pin is driven.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Drive {
    Input,
    Output,
    OpenDrain,
}

struct Held {
    pin: u8,
    drive: Drive,
    owner: Shared,
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());
/// The edges of watched pins, from the interrupt to the watcher: a byte
/// each, the pin and in bit 7 its level.
static EDGES: AtomicPtr<sys::QueueDefinition> = AtomicPtr::new(core::ptr::null_mut());

/// Once, before a container runs.
pub fn start() -> bool {
    // SAFETY: a queue of bytes; the service is installed once.
    unsafe {
        let queue = sys::xQueueGenericCreate(QUEUE, 1, 0);
        EDGES.store(queue, Ordering::Release);
        !queue.is_null() && sys::gpio_install_isr_service(0) == sys::ESP_OK
    }
}

/// In the interrupt of a watched pin, whose number is `arg`.
unsafe extern "C" fn edge(arg: *mut c_void) {
    let pin = arg as usize as u8;
    // SAFETY: both calls are made for interrupts; the queue was made
    // before any pin was watched, and copies the byte.
    unsafe {
        let item = pin | (sys::gpio_get_level(i32::from(pin)) as u8) << 7;
        let mut woken = 0;
        sys::xQueueGenericSendFromISR(
            EDGES.load(Ordering::Acquire),
            core::ptr::from_ref(&item).cast(),
            &mut woken,
            0,
        );
        if woken != 0 {
            sys::_frxt_setup_switch();
        }
    }
}

/// Waits up to `wait` for an edge of a watched pin: the pin and its level.
pub fn next(wait: Duration) -> Option<(u8, bool)> {
    let mut item = 0u8;
    let ticks = (wait.as_millis() as u32 * sys::configTICK_RATE_HZ).div_ceil(1000);
    // SAFETY: the queue holds bytes, and one is written to `item`.
    let got = unsafe {
        sys::xQueueReceive(
            EDGES.load(Ordering::Acquire),
            core::ptr::from_mut(&mut item).cast(),
            ticks,
        )
    };
    (got != 0).then_some((item & 0x7f, item & 0x80 != 0))
}

/// An edge of `pin` to `level`: an event for the instance that holds it.
pub fn deliver(pin: u8, level: bool) {
    let owner = lock(&HELD)
        .iter()
        .find(|held| held.pin == pin)
        .map(|held| held.owner.clone());
    let Some(owner) = owner else { return };
    let (slot, changed) = &*owner;
    let told = lock(slot)
        .record
        .as_mut()
        .is_some_and(|record| record.pin_changed(pin, level));
    if told {
        changed.notify_all();
    }
}

fn check(code: sys::esp_err_t) -> Result<(), Errno> {
    match code {
        sys::ESP_OK => Ok(()),
        _ => Err(Errno::IoError),
    }
}

/// Takes `pin` for `owner` and sets it up; `pull` 0 none, 1 up, 2 down.
pub fn open(pin: u32, drive: Drive, pull: u32, owner: &Shared) -> Result<u8, Errno> {
    let has = |mask: u64| pin < 64 && mask & !KEPT & 1 << pin != 0;
    // A pin that only reads has no pull either.
    let drives = has(sys::SOC_GPIO_VALID_OUTPUT_GPIO_MASK);
    if !has(sys::SOC_GPIO_VALID_GPIO_MASK)
        || pull > 2
        || (!drives && (drive != Drive::Input || pull != 0))
    {
        return Err(Errno::InvalidArgument);
    }
    let pin = pin as u8;
    let mut held = lock(&HELD);
    if held.iter().any(|other| other.pin == pin) {
        return Err(Errno::AlreadyInUse);
    }
    // A pin that drives is read as well: `get` says what is on it.
    let mode = match drive {
        Drive::Input => sys::gpio_mode_t_GPIO_MODE_INPUT,
        Drive::Output => sys::gpio_mode_t_GPIO_MODE_INPUT_OUTPUT,
        Drive::OpenDrain => sys::gpio_mode_t_GPIO_MODE_INPUT_OUTPUT_OD,
    };
    let pull = match pull {
        0 => sys::gpio_pull_mode_t_GPIO_FLOATING,
        1 => sys::gpio_pull_mode_t_GPIO_PULLUP_ONLY,
        _ => sys::gpio_pull_mode_t_GPIO_PULLDOWN_ONLY,
    };
    let n = i32::from(pin);
    // SAFETY: the pin is one of the chip's that the firmware does not use.
    let set = unsafe {
        check(sys::gpio_reset_pin(n))
            .and_then(|()| check(sys::gpio_set_level(n, 0)))
            .and_then(|()| check(sys::gpio_set_direction(n, mode)))
            .and_then(|()| check(sys::gpio_set_pull_mode(n, pull)))
    };
    if let Err(e) = set {
        // SAFETY: as above.
        unsafe { sys::gpio_reset_pin(n) };
        return Err(e);
    }
    held.push(Held {
        pin,
        drive,
        owner: owner.clone(),
    });
    Ok(pin)
}

/// Gives `pin` back: it is no longer driven nor watched, and nobody's.
pub fn release(pin: u8) {
    let mut held = lock(&HELD);
    // SAFETY: the pin was opened; its handler is removed before the pin
    // is another's.
    unsafe {
        sys::gpio_isr_handler_remove(i32::from(pin));
        sys::gpio_reset_pin(i32::from(pin));
    }
    held.retain(|other| other.pin != pin);
}

/// Drives `pin`, which must have been opened to be driven.
pub fn set(pin: u8, level: bool) -> Result<(), Errno> {
    let drive = lock(&HELD)
        .iter()
        .find(|held| held.pin == pin)
        .map(|held| held.drive);
    match drive {
        Some(Drive::Output | Drive::OpenDrain) => {
            // SAFETY: the pin is held and is an output.
            check(unsafe { sys::gpio_set_level(i32::from(pin), u32::from(level)) })
        }
        _ => Err(Errno::InvalidArgument),
    }
}

/// The level of `pin`.
pub fn get(pin: u8) -> bool {
    // SAFETY: a read of an input register.
    unsafe { sys::gpio_get_level(i32::from(pin)) != 0 }
}

/// Whether the edges of `pin` are told to the watcher from now on.
pub fn watch(pin: u8, on: bool) -> Result<(), Errno> {
    let n = i32::from(pin);
    // SAFETY: the pin is held; the handler is 'static, and its argument
    // is the pin's number.
    unsafe {
        if on {
            check(sys::gpio_set_intr_type(
                n,
                sys::gpio_int_type_t_GPIO_INTR_ANYEDGE,
            ))?;
            check(sys::gpio_isr_handler_add(
                n,
                Some(edge),
                pin as usize as *mut c_void,
            ))
        } else {
            check(sys::gpio_isr_handler_remove(n))
        }
    }
}
