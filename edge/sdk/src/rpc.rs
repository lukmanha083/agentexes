//! Services on top of messages (contract C3 §4, §5): a [`Client`] that
//! opens a service and calls its methods, and a [`Provider`] that answers.
//! Both keep the frames away from the container, which reads and writes
//! only the arguments and the result of a method.

use crate::cbor::{Reader, Writer};
use crate::ipc::{self, Stamp, TERMINATED};
use crate::{monotonic_us, poll, Errno, Event};
use core::sync::atomic::{AtomicU32, Ordering};

/// The id of the last request of this container. No two of its requests
/// share one, whichever client sent them: a reply ends its own call only.
static CALLS: AtomicU32 = AtomicU32::new(0);

fn next() -> u32 {
    let id = CALLS.load(Ordering::Relaxed) % 0x3fff_fffe + 1;
    CALLS.store(id, Ordering::Relaxed);
    id
}

const REQUEST: u32 = 3;
const REPLY: u32 = 4;
const CANCEL: u32 = 5;
const OPEN: u64 = 300;
const CLOSE: u64 = 301;
const INVOKE: u64 = 302;
/// The method every service has: `[name, major, minor, patch, methods]`.
const DESCRIBE: u64 = 0;

/// Why a call of a service did not give a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The host refused a call.
    Host(Errno),
    /// The provider answered with this error code (contract README, or one
    /// of the service's own from 1000).
    Remote(u32),
    /// No provider of the service runs.
    NoProvider,
    /// No answer came in the time given.
    Timeout,
    /// The container was asked to stop while it waited: it should end.
    Stopped,
    /// The request does not fit the buffer, or the answer is not a reply.
    Malformed,
}

impl Error {
    /// A number for the log: the error code of the host or of the
    /// provider, or one from 9001 for what this library found.
    pub fn code(self) -> u32 {
        match self {
            Error::Host(errno) => errno.0,
            Error::Remote(code) => code,
            Error::NoProvider => 9001,
            Error::Timeout => 9002,
            Error::Stopped => 9003,
            Error::Malformed => 9004,
        }
    }
}

impl From<Errno> for Error {
    fn from(errno: Errno) -> Error {
        Error::Host(errno)
    }
}

/// A service that was opened.
#[derive(Debug)]
pub struct Client {
    provider: u32,
    id: u64,
}

/// Sends the request `[id, procedure, args]` to `pid`, with `args` written
/// by `write`, and waits for its reply, at most `timeout_ms`. Gives a
/// reader at the result, in `buf`. Other messages that are in the mailbox
/// or come meanwhile are dropped, and so are the events of timers and
/// pins. A message whose bytes do not fit `buf` stays in the mailbox, and
/// the call then ends with its timeout.
fn call<'b>(
    pid: u32,
    id: u32,
    procedure: u64,
    write: impl FnOnce(&mut Writer),
    buf: &'b mut [u8],
    timeout_ms: u32,
) -> Result<Reader<'b>, Error> {
    let mut request = Writer::new(buf);
    request.array(4).uint(u64::from(id)).uint(procedure);
    write(&mut request);
    request.uint(u64::from(timeout_ms));
    let len = request.done().ok_or(Error::Malformed)?;
    ipc::send(pid, REQUEST, &buf[..len])?;
    let until = monotonic_us() + u64::from(timeout_ms) * 1000;
    let mut events = [Event::default(); 4];
    let found = 'wait: loop {
        // What is in the mailbox, whether an event said so or an earlier
        // one did and nobody read it.
        // Not all of a mailbox that fills as fast: the deadline and a stop
        // have their turn.
        for _ in 0..8 {
            let Ok((stamp, payload)) = ipc::recv(buf) else {
                break;
            };
            let mut reply = Reader::new(payload);
            let ours = stamp.kind == REPLY
                && stamp.from == pid
                && reply.array().is_some()
                && reply.uint() == Some(u64::from(id));
            if ours {
                break 'wait payload.len() - reply.rest().len()..payload.len();
            }
        }
        let left = until.saturating_sub(monotonic_us()) / 1000;
        if left == 0 {
            let mut cancel = [0u8; 8];
            let mut frame = Writer::new(&mut cancel);
            frame.array(1).uint(u64::from(id));
            let len = frame.len();
            let _ = ipc::send(pid, CANCEL, &cancel[..len]);
            return Err(Error::Timeout);
        }
        let n = poll(&mut events, left.min(i32::MAX as u64) as i32);
        if events[..n].iter().any(|event| event.kind == Event::STOP) {
            return Err(Error::Stopped);
        }
    };
    let mut reply = Reader::new(&buf[found]);
    match reply.bool() {
        Some(false) => Ok(reply),
        Some(true) => {
            let code = reply.uint().and_then(|code| u32::try_from(code).ok());
            Err(Error::Remote(code.ok_or(Error::Malformed)?))
        }
        None => Err(Error::Malformed),
    }
}

impl Client {
    /// Opens the service with the provider that discovery gives. The
    /// manifest must name it under `services.consumes`. `buf` holds the
    /// frames and each message that arrives meanwhile: give it the
    /// manifest's `limits.message_bytes`, and 64 bytes at least.
    pub fn open(
        uuid: &[u8; 16],
        major: u32,
        min_minor: u32,
        buf: &mut [u8],
        timeout_ms: u32,
    ) -> Result<Client, Error> {
        let provider = ipc::discover(uuid, major, min_minor)?.ok_or(Error::NoProvider)?;
        ipc::watch(provider)?;
        let args = |frame: &mut Writer| {
            frame
                .array(3)
                .bytes(uuid)
                .uint(u64::from(major))
                .uint(u64::from(min_minor));
        };
        let mut result = call(provider, next(), OPEN, args, buf, timeout_ms)?;
        result.array().ok_or(Error::Malformed)?;
        let id = result.uint().ok_or(Error::Malformed)?;
        Ok(Client { provider, id })
    }

    /// The pid of the provider.
    pub fn provider(&self) -> u32 {
        self.provider
    }

    /// Calls the method `method`: `args` writes its arguments as one item
    /// (an array, by convention), and the reader given is at its result,
    /// which is in `buf`.
    pub fn invoke<'b>(
        &mut self,
        method: u32,
        args: impl FnOnce(&mut Writer),
        buf: &'b mut [u8],
        timeout_ms: u32,
    ) -> Result<Reader<'b>, Error> {
        let (call_id, id) = (next(), self.id);
        let frame = |frame: &mut Writer| {
            frame.array(3).uint(id).uint(u64::from(method));
            args(frame);
        };
        call(self.provider, call_id, INVOKE, frame, buf, timeout_ms)
    }

    /// Closes the service at the provider.
    pub fn close(self, buf: &mut [u8], timeout_ms: u32) -> Result<(), Error> {
        let (call_id, id) = (next(), self.id);
        let args = |frame: &mut Writer| {
            frame.uint(id);
        };
        call(self.provider, call_id, CLOSE, args, buf, timeout_ms).map(|_| ())
    }
}

/// A service that is provided, to at most `N` clients at once.
#[derive(Debug)]
pub struct Provider<const N: usize> {
    uuid: [u8; 16],
    name: &'static str,
    major: u32,
    minor: u32,
    /// The pid of each client, or 0; the client id is the place plus 1.
    clients: [u32; N],
}

impl<const N: usize> Provider<N> {
    /// Listens for the service, which the manifest must name under
    /// `services.provides` with at least this minor and priority.
    pub fn listen(
        uuid: &[u8; 16],
        major: u32,
        minor: u32,
        priority: u32,
        name: &'static str,
    ) -> Result<Provider<N>, Errno> {
        ipc::listen(uuid, major, minor, priority)?;
        Ok(Provider {
            uuid: *uuid,
            name,
            major,
            minor,
            clients: [0; N],
        })
    }

    /// How many clients have the service open.
    pub fn clients(&self) -> usize {
        self.clients.iter().filter(|pid| **pid != 0).count()
    }

    /// Handles a message that was read from the mailbox, if it is one for
    /// the service, and says whether it was. A call of a method is given
    /// to `method` with its number, a reader at its arguments and a writer
    /// for its result, which must be one item; an error code it gives is
    /// the reply instead. The answer is built in `out`.
    pub fn serve(
        &mut self,
        stamp: Stamp,
        payload: &[u8],
        out: &mut [u8],
        method: impl FnOnce(u32, &mut Reader, &mut Writer) -> Result<(), u32>,
    ) -> bool {
        let mut frame = Reader::new(payload);
        if stamp.kind == TERMINATED && stamp.from == ipc::SYSTEM {
            // A client ended: it is one no longer.
            let gone = frame.array().and_then(|_| frame.uint());
            for client in &mut self.clients {
                if Some(u64::from(*client)) == gone {
                    *client = 0;
                }
            }
            return true;
        }
        if stamp.kind == CANCEL {
            // Each request is answered at once: none is left to cancel.
            return true;
        }
        if stamp.kind != REQUEST {
            return false;
        }
        let (Some(3 | 4), Some(id), Some(procedure)) = (frame.array(), frame.uint(), frame.uint())
        else {
            // Not a request: dropped (C3 §4.2).
            return true;
        };
        let mut reply = Writer::new(out);
        reply.array(3).uint(id).bool(false);
        let start = reply.len();
        let result = self.answer(stamp.from, procedure, &mut frame, &mut reply, method);
        let failed = match result {
            Ok(()) if reply.done().is_some() && reply.len() > start => None,
            // No result, or one that does not fit the buffer.
            Ok(()) => Some(18),
            Err(code) => Some(code),
        };
        if let Some(code) = failed {
            reply.truncate(0);
            reply
                .array(4)
                .uint(id)
                .bool(true)
                .uint(u64::from(code))
                .text("");
        }
        // An `out` too small even for the error: no reply, not half of one.
        let Some(len) = reply.done() else {
            return true;
        };
        // A client that does not read its replies loses this one.
        let _ = ipc::send(stamp.from, REPLY, &out[..len]);
        true
    }

    fn owned(&self, from: u32, client: Option<u64>) -> Result<usize, u32> {
        let place = client.and_then(|id| usize::try_from(id).ok()?.checked_sub(1));
        let owner = place.and_then(|place| self.clients.get(place));
        match (place, owner) {
            (Some(place), Some(owner)) if *owner == from => Ok(place),
            _ => Err(Errno::PERMISSION_DENIED.0),
        }
    }

    fn answer(
        &mut self,
        from: u32,
        procedure: u64,
        args: &mut Reader,
        reply: &mut Writer,
        method: impl FnOnce(u32, &mut Reader, &mut Writer) -> Result<(), u32>,
    ) -> Result<(), u32> {
        let invalid = Errno::INVALID_ARGUMENT.0;
        match procedure {
            OPEN => {
                // The host let it through: the caller may use the service.
                let opens = args.array() == Some(3) && args.bytes() == Some(&self.uuid[..]);
                if !opens {
                    return Err(invalid);
                }
                // One place for a client, also if it opens again without
                // having closed.
                let again = self.clients.iter().position(|pid| *pid == from);
                // Free, or of a client whose end was told while a call of
                // this container waited, and so was dropped there.
                let free = || {
                    let ended = |pid| ipc::watch(pid) == Err(Errno::NO_SUCH_PROCESS);
                    self.clients.iter().position(|pid| *pid == 0 || ended(*pid))
                };
                let place = again.or_else(free).ok_or(Errno::BUSY.0)?;
                // To be told when it ends, and to free its place then.
                ipc::watch(from).map_err(|errno| errno.0)?;
                self.clients[place] = from;
                reply
                    .array(6)
                    .uint(place as u64 + 1)
                    .text(self.name)
                    .uint(u64::from(self.major))
                    .uint(u64::from(self.minor))
                    .uint(0)
                    .array(0);
                Ok(())
            }
            CLOSE => {
                let place = self.owned(from, args.uint())?;
                self.clients[place] = 0;
                reply.null();
                Ok(())
            }
            INVOKE => {
                if args.array() != Some(3) {
                    return Err(invalid);
                }
                self.owned(from, args.uint())?;
                match args.uint().ok_or(invalid)? {
                    DESCRIBE => {
                        reply
                            .array(5)
                            .text(self.name)
                            .uint(u64::from(self.major))
                            .uint(u64::from(self.minor))
                            .uint(0)
                            .array(0);
                        Ok(())
                    }
                    number => method(u32::try_from(number).map_err(|_| invalid)?, args, reply),
                }
            }
            _ => Err(invalid),
        }
    }
}
