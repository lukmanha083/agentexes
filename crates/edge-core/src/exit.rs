//! Exit codes (contract C4 §4): they say who ended a container.

/// `_start` returned, or the container called `exit(0)`.
pub const CLEAN: u8 = 0;
/// What a code the container may not give becomes.
pub const ERROR: u8 = 1;
/// The highest code a container may give itself.
pub const APPLICATION_MAX: u8 = 239;
/// Stopped by the supervisor, and killed because it did not end in time.
pub const STOPPED: u8 = 240;
/// Killed for computing longer than its `run_slice` without waiting.
pub const CPU_QUOTA: u8 = 241;
/// No memory for the instance, or its memory is over its limit.
pub const MEMORY_QUOTA: u8 = 242;
/// A WebAssembly trap.
pub const TRAP: u8 = 243;
/// The module is not one a container may be: an import the host does not
/// have, no `_start`.
pub const VIOLATION: u8 = 244;

/// The exit code for what a container passed to `exit`: 0 to 239 as given,
/// anything else 1.
pub fn of_guest(code: i32) -> u8 {
    u8::try_from(code)
        .ok()
        .filter(|&code| code <= APPLICATION_MAX)
        .unwrap_or(ERROR)
}

/// Whether an exit with `code` is a failure (C4 §3.4): neither clean nor
/// asked for.
pub fn is_failure(code: u8) -> bool {
    code != CLEAN && code != STOPPED
}

/// Frames of a call stack that an exit event carries.
const FRAMES: usize = 5;

/// The call stack of a trap for an exit event, from the dump WAMR makes of
/// it (lines of `#00: 0x0012 - $f3`, the innermost function first):
/// `f3+0x0012 < f1 < _start`. The first function has its offset, which
/// finds the instruction; a function is named by its export, or by its
/// index as `f3`. Empty when the dump has no frame.
pub fn call_stack(dump: &str) -> String {
    let mut frames = dump.lines().filter_map(|line| {
        let (at, name) = line.split_once(" - ")?;
        let offset = at.split_once(": ")?.1;
        Some((name.trim().trim_start_matches('$'), offset.trim()))
    });
    let Some((name, offset)) = frames.next() else {
        return String::new();
    };
    let mut stack = format!("{name}+{offset}");
    for (name, _) in frames.by_ref().take(FRAMES - 1) {
        stack.push_str(" < ");
        stack.push_str(name);
    }
    if frames.next().is_some() {
        stack.push_str(" < …");
    }
    stack
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_stack_is_one_short_line() {
        let dump = "\n#00: 0x0012 - $f3\n#01: 0x0030 - $f1\n#02: 0x0004 - _start\n\n";
        assert_eq!(call_stack(dump), "f3+0x0012 < f1 < _start");
        assert_eq!(call_stack("\n#00: 0x0002 - _start\n"), "_start+0x0002");
        assert_eq!(call_stack(""), "");
        assert_eq!(call_stack("\nno frames here\n"), "");
        let deep: String = (0..9)
            .map(|n| format!("#{n:02}: 0x0001 - $f{n}\n"))
            .collect();
        assert_eq!(call_stack(&deep), "f0+0x0001 < f1 < f2 < f3 < f4 < …");
    }

    #[test]
    fn a_container_gives_only_its_own_codes() {
        assert_eq!(of_guest(0), 0);
        assert_eq!(of_guest(7), 7);
        assert_eq!(of_guest(239), 239);
        for reserved in [240, 243, 255, 256, -1, i32::MAX, i32::MIN] {
            assert_eq!(of_guest(reserved), ERROR, "{reserved}");
        }
    }

    #[test]
    fn a_stop_is_not_a_failure() {
        assert!(!is_failure(CLEAN) && !is_failure(STOPPED));
        assert!(is_failure(ERROR) && is_failure(CPU_QUOTA) && is_failure(TRAP));
    }
}
