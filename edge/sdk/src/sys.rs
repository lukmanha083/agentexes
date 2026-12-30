//! The imports of the host API as they are (contract C2 §6): a status or
//! a value comes back as an `i32`, negative for a failure.
#![allow(missing_docs)]

use crate::Event;

#[link(wasm_import_module = "edge:core@1")]
extern "C" {
    pub fn abi() -> u32;
    pub fn poll(events: *mut Event, max: u32, timeout_ms: i32) -> i32;
    pub fn exit(code: i32);
    pub fn close(handle: i32) -> i32;
    #[link_name = "self"]
    pub fn self_(out: *mut u8) -> i32;
    pub fn args(buf: *mut u8, cap: u32, need: *mut u32) -> i32;
    pub fn config(buf: *mut u8, cap: u32, need: *mut u32) -> i32;
    pub fn info(buf: *mut u8, cap: u32, need: *mut u32) -> i32;
}

#[link(wasm_import_module = "edge:time@1")]
extern "C" {
    pub fn monotonic_us() -> i64;
    pub fn wall_ms(out: *mut i64) -> i32;
    pub fn timer(delay_ms: i32, period_ms: i32) -> i32;
    pub fn delay_us(us: u32) -> i32;
}

#[link(wasm_import_module = "edge:log@1")]
extern "C" {
    pub fn write(level: u32, ptr: *const u8, len: usize) -> i32;
}

#[link(wasm_import_module = "edge:ipc@1")]
extern "C" {
    pub fn send(pid: u32, kind: u32, ptr: *const u8, len: u32) -> i32;
    pub fn recv(buf: *mut u8, cap: u32, info: *mut u32) -> i32;
    pub fn listen(
        uuid: *const u8,
        major: u32,
        minor: u32,
        priority: u32,
        tags: *const u8,
        tags_len: u32,
    ) -> i32;
    pub fn unlisten(service: u32) -> i32;
    pub fn discover(
        uuid: *const u8,
        major: u32,
        min_minor: u32,
        buf: *mut u8,
        cap: u32,
        need: *mut u32,
    ) -> i32;
    pub fn watch(pid: u32) -> i32;
}

#[link(wasm_import_module = "edge:cloud@1")]
extern "C" {
    pub fn publish(topic: *const u8, topic_len: u32, buf: *const u8, len: u32, flags: u32) -> i32;
}
