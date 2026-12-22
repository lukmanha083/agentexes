//! The parts of the edge runtime that do not depend on a chip, so that they
//! run, and are tested, on a laptop: the firmware supplies the flash and the
//! WebAssembly runtime, and is otherwise glue (edge/README.md).

pub mod store;
