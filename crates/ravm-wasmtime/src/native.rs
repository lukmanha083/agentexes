//! The runtime without Wasm, behind the same calls.

use ravm_cf::runtime::{Refusal, Runtime};
use ravm_core::store::Store;

use crate::backing::{Asked, Shared};
use crate::{Boundary, Error, Result};

/// What is behind the exports of the module (`ravm_cf::runtime`), built
/// for this machine, over the imports of [`crate::backing`]: what a run
/// through the module in Wasmtime is held against.
#[derive(Debug)]
pub struct Native {
    runtime: Runtime<Shared>,
    host: Shared,
}

impl Native {
    /// An instance over `store`, with no module loaded and no shard.
    #[must_use]
    pub fn new(store: Box<dyn Store>) -> Self {
        let host = Shared::new(store);
        Self {
            runtime: Runtime::new(host.clone()),
            host,
        }
    }
}

fn refused<T>(result: core::result::Result<T, Refusal>) -> Result<T> {
    result.map_err(|refusal| Error::Refused(refusal.code()))
}

impl Boundary for Native {
    fn load(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.load(input))
    }

    fn hold(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.hold(input))
    }

    fn release(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.release(input))
    }

    fn resources(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.resources(input))
    }

    fn start(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.start(input))
    }

    fn begun(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.begun(input))
    }

    fn fetching(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.fetching(input))
    }

    fn absent(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.absent(input))
    }

    fn retire(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.retire(input))
    }

    fn result(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.result(input))
    }

    fn open(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.open(input))
    }

    fn advance(&mut self, now: i64) -> Result<i32> {
        refused(self.runtime.advance(now))
    }

    fn run(&mut self) -> Result<i32> {
        refused(self.runtime.run())
    }

    fn persist(&mut self) -> Result<i32> {
        refused(self.runtime.persist())
    }

    fn next_timer(&mut self) -> Result<Option<i64>> {
        Ok(Some(self.runtime.next_timer()).filter(|time| *time >= 0))
    }

    fn spawn(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.spawn(input))
    }

    fn send(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.send(input))
    }

    fn whereis(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.whereis(input))
    }

    fn status(&mut self) -> Result<Vec<u8>> {
        refused(self.runtime.status())
    }

    fn take(&mut self) -> Result<Vec<u8>> {
        refused(self.runtime.take())
    }

    fn channels(&mut self) -> Result<Vec<u8>> {
        refused(self.runtime.channels())
    }

    fn levels(&mut self) -> Result<Vec<u8>> {
        refused(self.runtime.levels())
    }

    fn busy(&mut self) -> Result<Vec<u8>> {
        refused(self.runtime.busy())
    }

    fn inspect(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.inspect(input))
    }

    fn tracing(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.tracing(input))
    }

    fn trace(&mut self) -> Result<Vec<u8>> {
        refused(self.runtime.trace())
    }

    fn batch(&mut self, peer: u32) -> Result<Vec<u8>> {
        refused(self.runtime.batch(peer))
    }

    fn acked(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.acked(input))
    }

    fn deliver(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        refused(self.runtime.deliver(input))
    }

    fn check_store(&mut self) -> Result<Vec<u8>> {
        refused(self.runtime.check_store())
    }

    fn asked(&self) -> Asked {
        self.host.asked()
    }
}
