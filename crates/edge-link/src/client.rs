//! The device's side of a sync (contract C6 §3): the messages that wait,
//! the request that carries them, and what the answer to it changes.

use std::collections::VecDeque;

use crate::envelope::InPlace;
use crate::request::{TOPIC, is_topic};
use crate::{DeviceId, Error, REQUEST, RESPONSE, Response, SIGNATURE, open};
use edge_core::Errno;
use edge_core::cbor::{Value, head};
use edge_core::store::digest;

/// The most messages that wait.
pub const QUEUE_MESSAGES: usize = 16;
/// The most bytes of them, topics and payloads.
pub const QUEUE_BYTES: usize = 16 * 1024;
/// The most bytes of messages in one request, topics and payloads: the
/// device holds the request beside the queue and TLS. A container that is
/// not trusted has messages of 8 KiB at most (C1 §8), and its topic.
pub const REQUEST_BYTES: usize = 8 * 1024 + TOPIC;
/// The numbers that one write to flash reserves (C6 §2.2).
pub const BLOCK: u64 = 64;

fn entry(map: &mut Vec<u8>, key: &str, value: &Value) {
    map.extend(Value::text(key).encode());
    map.extend(value.encode());
}

struct Waiting {
    /// Given when it is first sent, so that publishing writes no flash.
    seq: Option<u64>,
    topic: String,
    payload: Vec<u8>,
}

impl Waiting {
    fn bytes(&self) -> usize {
        self.topic.len() + self.payload.len()
    }
}

/// The numbers up to which `ctr` and `seq` are reserved: what the device
/// keeps in flash. Those below them may have been used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    /// Of the requests.
    pub ctr: u64,
    /// Of the messages.
    pub seq: u64,
}

/// What a request says of the device beside its messages.
#[derive(Clone, Copy, Debug)]
pub struct Status<'a> {
    /// The version of the firmware.
    pub firmware: &'a str,
    /// Why it syncs (C6 §3.1).
    pub wake: &'a str,
}

/// The messages of a device that are not acknowledged yet, and its numbers.
pub struct Link {
    device: DeviceId,
    waiting: VecDeque<Waiting>,
    next: Marks,
    reserved: Marks,
}

impl Link {
    /// The link of `device`, whose flash has `marks`: it goes on from
    /// there, as what is below may have been used before a restart.
    #[must_use]
    pub fn new(device: DeviceId, marks: Marks) -> Self {
        Self {
            device,
            waiting: VecDeque::new(),
            // From 1: a twin that has seen nothing has seen 0.
            next: Marks {
                ctr: marks.ctr.max(1),
                seq: marks.seq.max(1),
            },
            reserved: marks,
        }
    }

    /// Takes a message, to be sent with the next request.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` if the topic is none or the message is too large for
    /// a request, `NotSupported` if it is not telemetry, and `Busy`
    /// if too much waits already.
    pub fn publish(&mut self, topic: &str, payload: &[u8]) -> Result<(), Errno> {
        let bytes = topic.len() + payload.len();
        if !is_topic(topic) || bytes > REQUEST_BYTES {
            return Err(Errno::InvalidArgument);
        }
        // The gateway acknowledges nothing behind any other message.
        if topic.split('/').next() != Some("telemetry") {
            return Err(Errno::NotSupported);
        }
        if self.waiting.len() == QUEUE_MESSAGES || self.bytes() + bytes > QUEUE_BYTES {
            return Err(Errno::Busy);
        }
        self.waiting.push_back(Waiting {
            seq: None,
            topic: topic.to_owned(),
            payload: payload.to_vec(),
        });
        Ok(())
    }

    fn bytes(&self) -> usize {
        self.waiting.iter().map(Waiting::bytes).sum()
    }

    /// How many messages wait.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Whether half of what may wait does.
    #[must_use]
    pub fn is_half_full(&self) -> bool {
        self.waiting.len() * 2 >= QUEUE_MESSAGES || self.bytes() * 2 >= QUEUE_BYTES
    }

    /// The marks that have to be in flash before the next request, or none
    /// if there are numbers enough. [`Link::reserved`] says that they are.
    #[must_use]
    pub fn wants(&self) -> Option<Marks> {
        let more = |next: u64, reserved: u64, most: u64| {
            if next + most > reserved {
                next + BLOCK
            } else {
                reserved
            }
        };
        let marks = Marks {
            ctr: more(self.next.ctr, self.reserved.ctr, 1),
            seq: more(self.next.seq, self.reserved.seq, QUEUE_MESSAGES as u64),
        };
        (marks != self.reserved).then_some(marks)
    }

    /// `marks`, which [`Link::wants`] gave, are in flash.
    pub fn reserved(&mut self, marks: Marks) {
        self.reserved = marks;
    }

    /// The next request, with as much of what waits as it may have. None if [`Link::wants`] was
    /// not seen to.
    pub fn request(&mut self, status: Status<'_>) -> Option<Unsent> {
        if self.wants().is_some() {
            return None;
        }
        let ctr = self.next.ctr;
        self.next.ctr += 1;
        let mut bytes = 0;
        let fits = |message: &&mut Waiting| {
            bytes += message.bytes();
            bytes <= REQUEST_BYTES
        };
        let (mut count, mut last) = (0, None);
        for message in self.waiting.iter_mut().take_while(fits) {
            let seq = *message.seq.get_or_insert_with(|| {
                self.next.seq += 1;
                self.next.seq - 1
            });
            (count, last) = (count + 1, Some(seq));
        }
        Some(self.write(ctr, count, last, status))
    }

    /// The request in one buffer: a device has no room for the copies that
    /// a tree of values and an envelope around its bytes would take.
    fn write(&self, ctr: u64, count: usize, last: Option<u64>, status: Status<'_>) -> Unsent {
        let int = |n: u64| Value::Int(n.cast_signed());
        let firmware = Value::map([
            ("version", Value::text(status.firmware)),
            ("seq", Value::Int(0)),
            ("pending", Value::Bool(false)),
        ]);
        // The keys of a map are in the order of their encoded bytes, which
        // is here that of their lengths, and then of the alphabet.
        let mut before = Vec::new();
        head(&mut before, 5, 9);
        entry(&mut before, "v", &Value::Int(1));
        entry(&mut before, "fw", &firmware);
        before.extend(Value::text("up").encode());
        head(&mut before, 4, count as u64);
        let messages = self.waiting.iter().take(count).map(|message| {
            let mut start = vec![0x84];
            start.extend(int(message.seq.unwrap_or_default()).encode());
            start.extend(Value::text(&message.topic).encode());
            head(&mut start, 2, message.payload.len() as u64);
            (start, &message.payload)
        });
        let messages: Vec<_> = messages.collect();
        let mut after = Vec::new();
        entry(&mut after, "ctr", &int(ctr));
        entry(&mut after, "wake", &Value::text(status.wake));
        entry(&mut after, "device", &Value::Bytes(self.device.to_vec()));
        entry(&mut after, "events", &Value::Array(Vec::new()));
        entry(&mut after, "down_ack", &Value::Int(0));
        // There is no state document yet (C6 §5.2).
        entry(&mut after, "state_hash", &Value::Bytes(vec![0; 32]));

        let sizes = messages
            .iter()
            .map(|(start, body)| start.len() + body.len() + 1);
        let length = before.len() + sizes.sum::<usize>() + after.len();
        let kid = *self.device.first_chunk().expect("8 of 16 bytes");
        let mut buffer = InPlace::new(REQUEST, kid, length);
        buffer.extend(&before);
        for (start, body) in messages {
            buffer.extend(&start);
            buffer.extend(body);
            // No flags: best effort (C2 §6.11).
            buffer.extend(&[0]);
        }
        buffer.extend(&after);
        Unsent { buffer, last }
    }

    /// Drops what an answer acknowledges, and says how many messages that
    /// were.
    pub fn take(&mut self, answer: &Answer) -> usize {
        let count = self
            .waiting
            .iter()
            .take_while(|message| message.seq.is_some() && message.seq <= answer.up_to)
            .count();
        self.waiting.drain(..count);
        count
    }
}

/// A request that waits for its signature.
pub struct Unsent {
    buffer: InPlace,
    last: Option<u64>,
}

impl Unsent {
    /// The bytes to sign with the key of the device.
    #[must_use]
    pub fn signed(&self) -> &[u8] {
        self.buffer.signed()
    }

    /// The request with its signature.
    #[must_use]
    pub fn sign(mut self, signature: &[u8; SIGNATURE]) -> Sent {
        self.buffer.finish(signature);
        Sent {
            hash: digest(self.buffer.envelope()),
            buffer: self.buffer,
            last: self.last,
        }
    }
}

/// A request to post.
pub struct Sent {
    buffer: InPlace,
    hash: [u8; 32],
    last: Option<u64>,
}

impl Sent {
    /// The body to post.
    #[must_use]
    pub fn body(&self) -> &[u8] {
        self.buffer.envelope()
    }

    /// What `response` says, if it is an answer of the server to this
    /// request. `verify` holds a signature over bytes against `server`, the
    /// public key.
    ///
    /// # Errors
    ///
    /// If it is not: then nothing of it may be believed.
    pub fn answer(
        &self,
        response: &[u8],
        server: &[u8; 32],
        verify: impl FnOnce(&[u8], &[u8; SIGNATURE]) -> bool,
    ) -> Result<Answer, Error> {
        let envelope = open(response, RESPONSE)?;
        if !digest(server).starts_with(&envelope.kid)
            || !verify(&envelope.signed, &envelope.signature)
        {
            return Err(Error::Signature);
        }
        let told = Response::decode(&envelope.payload)?;
        if told.req_hash != self.hash {
            return Err(Error::Other);
        }
        Ok(Answer {
            now_ms: told.now_ms,
            // No more than was sent.
            up_to: told.up_ack.map(i64::cast_unsigned).min(self.last),
            error: told.error,
        })
    }
}

/// What the server answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The time of the server, in Unix milliseconds.
    pub now_ms: i64,
    /// The last message it acknowledges.
    up_to: Option<u64>,
    /// What was wrong: a code of the contracts, and a text for a person.
    pub error: Option<(u16, String)>,
}
