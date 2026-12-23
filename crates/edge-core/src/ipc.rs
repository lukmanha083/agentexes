//! Messages between instances, and the services they find each other by
//! (contract C3): the mailboxes, who may send to whom, discovery checked
//! against the manifests, and what the others are told when an instance
//! ends. The host copies bytes and does not read them, but for the first
//! elements of an RPC frame, by which it knows the calls that a provider
//! has not answered (C3 §8). The firmware supplies the clock, in
//! microseconds, and wakes the instances this says have something to read.

use std::collections::VecDeque;

use crate::Errno;
use crate::cbor::{self, Value};
use crate::manifest::{Consume, Manifest, Provide, Trust};

/// The pid of the system manager, which is no instance (C3 §3.1).
pub const SYSTEM: u32 = 1;

/// Message type `TERMINATED`: `[pid, gid, exit_code]`, from the host.
pub const TERMINATED: u32 = 0;
/// Message type `TRACE`: `[level, text]`, to the system manager.
pub const TRACE: u32 = 2;
/// Message type `RPC_REQUEST`.
pub const RPC_REQUEST: u32 = 3;
/// Message type `RPC_REPLY`.
pub const RPC_REPLY: u32 = 4;
/// Message type `RPC_CANCEL`.
pub const RPC_CANCEL: u32 = 5;
/// Message type `RPC_NOTIFY_RESOURCE`.
pub const RPC_NOTIFY_RESOURCE: u32 = 7;
/// The first message type that is an application's own (C3 §3.5).
pub const APPLICATION: u32 = 64;

/// The procedure `OPEN` of a service (C3 §5.1).
const OPEN: u64 = 300;
/// The first bytes of the UUID of a service of the system (C3 §7).
const RESERVED: &[u8; 8] = b"edge-sys";
/// Most tags of a `listen`, and most bytes of one (C1 §9).
const MAX_TAGS: usize = 8;
const MAX_TAG: usize = 15;

/// What the exchange knows of a container, from its manifest.
#[derive(Debug, Clone)]
pub struct Member {
    /// The container's identity.
    pub id: [u8; 16],
    /// Its trust level.
    pub trust: Trust,
    /// Bytes and messages its mailbox holds, and bytes of one message.
    pub mailbox_bytes: usize,
    /// See `mailbox_bytes`.
    pub mailbox_count: usize,
    /// See `mailbox_bytes`.
    pub message_bytes: usize,
    /// Instances it may watch at once.
    pub watches: usize,
    /// Requests it may have sent and not had answered.
    pub pending_calls: usize,
    /// The services it may provide, and those it may use.
    pub provides: Vec<Provide>,
    /// See `provides`.
    pub consumes: Vec<Consume>,
}

impl Member {
    /// What `manifest` says of its container.
    pub fn of(manifest: &Manifest) -> Member {
        let size = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
        Member {
            id: manifest.id,
            trust: manifest.trust,
            mailbox_bytes: size(manifest.limits.mailbox_bytes),
            mailbox_count: size(manifest.limits.mailbox_count),
            message_bytes: size(manifest.limits.message_bytes),
            watches: size(manifest.limits.watches),
            pending_calls: size(manifest.limits.pending_calls),
            provides: manifest.provides.clone(),
            consumes: manifest.consumes.clone(),
        }
    }
}

/// A message as its receiver reads it: the host stamps who sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The pid and the gid of the sender.
    pub from: u32,
    /// See `from`.
    pub gid: u32,
    /// The message type (C3 §3.5).
    pub kind: u32,
    /// Its bytes.
    pub payload: Vec<u8>,
}

/// A service an instance listens for.
#[derive(Debug)]
struct Listen {
    service: u32,
    uuid: [u8; 16],
    major: u64,
    minor: u64,
    priority: u8,
    name: String,
    tags: Vec<String>,
    /// Requests it may have unanswered: those it works on at once and
    /// those that wait behind them (C1 §9).
    room: usize,
}

/// A request an instance received and has not answered.
#[derive(Debug)]
struct Call {
    caller: u32,
    id: u64,
    /// When the caller stops waiting, if it said: the call is dropped at
    /// the next request anyone sends after that.
    until: Option<u64>,
}

#[derive(Debug)]
struct Peer {
    pid: u32,
    gid: u32,
    member: Member,
    /// What it has not read yet.
    mailbox: VecDeque<Message>,
    /// Bytes of the messages in it.
    queued: usize,
    /// What an event said it reads next, until it has read it: a word
    /// of the host, or with `None` the head of the mailbox. What comes up
    /// meanwhile does not take its place.
    said: Option<Option<Notice>>,
    listens: Vec<Listen>,
    /// The pids it watches. One that ended keeps its place, with its gid
    /// and its exit code, until the `TERMINATED` for it is read: so the
    /// host keeps no more of these than `watches` (C3 §3.3).
    watching: Vec<(u32, Option<(u32, u8)>)>,
    unanswered: Vec<Call>,
    /// The pid, the gid and the id of each request it sent to an instance
    /// that ended without an answer. They stay pending calls until the
    /// host's reply is read, which bounds them too.
    orphaned: Vec<(u32, u32, u64)>,
    /// The pids an untrusted instance may send to (C3 §3.6).
    known: Vec<u32>,
}

/// The instances that run, and what is on its way between them.
#[derive(Debug, Default)]
pub struct Exchange {
    peers: Vec<Peer>,
    /// Service ids given out.
    services: u32,
}

/// The first elements of an RPC frame, which is a CBOR array: as many
/// unsigned integers as `want`, at most 2.
fn frame(payload: &[u8], want: usize) -> Option<(u64, [u64; 2], usize)> {
    let mut at = 0;
    let (4, len) = head(payload, &mut at)? else {
        return None;
    };
    let mut ints = [0; 2];
    for int in ints.iter_mut().take(want) {
        let (0, value) = head(payload, &mut at)? else {
            return None;
        };
        *int = value;
    }
    (len >= want as u64).then_some((len, ints, at))
}

/// The major type and the argument of the CBOR item at `at`, which is
/// moved past its head.
fn head(bytes: &[u8], at: &mut usize) -> Option<(u8, u64)> {
    let first = *bytes.get(*at)?;
    *at += 1;
    let width = match first & 0x1f {
        info @ 0..=23 => return Some((first >> 5, u64::from(info))),
        24 => 1,
        25 => 2,
        26 => 4,
        27 => 8,
        _ => return None,
    };
    let end = at.checked_add(width)?;
    let mut value = 0u64;
    for byte in bytes.get(*at..end)? {
        value = value << 8 | u64::from(*byte);
    }
    *at = end;
    Some((first >> 5, value))
}

/// The arguments of an `OPEN`, `[uuid, major, minor]`, at `at`.
fn open_args(payload: &[u8], mut at: usize) -> Option<([u8; 16], u64, u64)> {
    let (4, 3) = head(payload, &mut at)? else {
        return None;
    };
    let (2, 16) = head(payload, &mut at)? else {
        return None;
    };
    let uuid = payload.get(at..at + 16)?.try_into().ok()?;
    at += 16;
    let (0, major) = head(payload, &mut at)? else {
        return None;
    };
    let (0, minor) = head(payload, &mut at)? else {
        return None;
    };
    Some((uuid, major, minor))
}

/// Whether `caller` may use the service that `provider` listens for as
/// `listen`, at a minor of `min_minor` or more (C3 §6.2).
fn usable(caller: &Member, provider: &Member, listen: &Listen, min_minor: u64) -> bool {
    let consumes = |c: &&Consume| c.uuid == listen.uuid && c.major == listen.major;
    let Some(consume) = caller.consumes.iter().find(consumes) else {
        return false;
    };
    let allowed = match consume.provider {
        Some(id) => provider.id == id,
        None => caller.trust > Trust::Untrusted || provider.trust > Trust::Untrusted,
    };
    allowed && listen.minor >= min_minor.max(consume.min_minor)
}

/// What the host has to say to an instance of one that ended, and where
/// the instance keeps it. The message is made when it is read (C3 §3.3).
#[derive(Debug, Clone, Copy)]
enum Notice {
    /// The place among the orphaned calls; the pid, the gid, the call.
    Reply(usize, u32, u32, u64),
    /// The place among the watches; the pid, the gid, the exit code.
    Ended(usize, u32, u32, u8),
}

impl Notice {
    fn message(self) -> Message {
        let int = |n: u64| Value::Int(i64::try_from(n).unwrap_or(0));
        match self {
            Notice::Reply(_, pid, gid, id) => Message {
                from: pid,
                gid,
                kind: RPC_REPLY,
                payload: Value::Array(vec![
                    int(id),
                    Value::Bool(true),
                    Value::Int(Errno::NoSuchProcess as i64),
                    Value::text("provider ended"),
                ])
                .encode(),
            },
            Notice::Ended(_, pid, gid, code) => Message {
                from: SYSTEM,
                gid: SYSTEM,
                kind: TERMINATED,
                payload: Value::Array(vec![
                    int(u64::from(pid)),
                    int(u64::from(gid)),
                    int(u64::from(code)),
                ])
                .encode(),
            },
        }
    }
}

impl Peer {
    /// The next thing the host has to say to it: of an instance that left
    /// nothing in the mailbox, its answers first and then its end.
    fn notice(&self) -> Option<Notice> {
        let read = |pid: u32| !self.mailbox.iter().any(|message| message.from == pid);
        let replies = self.orphaned.iter().enumerate();
        let reply = replies
            .filter(|(_, (pid, ..))| read(*pid))
            .map(|(at, &(pid, gid, id))| Notice::Reply(at, pid, gid, id));
        let ended = self.watching.iter().enumerate().filter_map(|(at, watch)| {
            let (pid, (gid, code)) = (watch.0, watch.1?);
            let answered = !self.orphaned.iter().any(|orphan| orphan.0 == pid);
            (read(pid) && answered).then_some(Notice::Ended(at, pid, gid, code))
        });
        reply.chain(ended).next()
    }

    /// What it reads next: what an event said, and else a word of the
    /// host before the head of the mailbox, which is `None`.
    fn next(&self) -> Option<Option<Notice>> {
        self.said.or_else(|| match self.notice() {
            Some(notice) => Some(Some(notice)),
            None => self.mailbox.front().map(|_| None),
        })
    }
}

impl Exchange {
    /// An exchange without instances.
    pub const fn new() -> Exchange {
        Exchange {
            peers: Vec::new(),
            services: 0,
        }
    }

    fn peer(&self, pid: u32) -> Result<&Peer, Errno> {
        let found = self.peers.iter().find(|peer| peer.pid == pid);
        found.ok_or(Errno::NoSuchProcess)
    }

    fn peer_mut(&mut self, pid: u32) -> Result<&mut Peer, Errno> {
        let found = self.peers.iter_mut().find(|peer| peer.pid == pid);
        found.ok_or(Errno::NoSuchProcess)
    }

    /// The instance `pid` of the group `gid` runs from now on.
    pub fn join(&mut self, pid: u32, gid: u32, member: Member) {
        self.peers.push(Peer {
            pid,
            gid,
            member,
            mailbox: VecDeque::new(),
            queued: 0,
            said: None,
            listens: Vec::new(),
            watching: Vec::new(),
            unanswered: Vec::new(),
            orphaned: Vec::new(),
            known: Vec::new(),
        });
    }

    /// The instance `pid` has ended with `code` at `now` (C3 §8): its
    /// services, its mailbox and what it waited for are gone, and those
    /// that wait for its answer or watched it are told, in that order.
    /// Gives the pids that have something to read for it.
    pub fn leave(&mut self, now: u64, pid: u32, code: u8) -> Vec<u32> {
        let Some(at) = self.peers.iter().position(|peer| peer.pid == pid) else {
            return Vec::new();
        };
        let gone = self.peers.swap_remove(at);
        let mut told = Vec::new();
        // What was asked of it, it will not answer: the host does.
        for call in gone.unanswered {
            if call.until.is_some_and(|until| until <= now) {
                continue;
            }
            if let Ok(caller) = self.peer_mut(call.caller) {
                caller.orphaned.push((pid, gone.gid, call.id));
                told.push(call.caller);
            }
        }
        for peer in &mut self.peers {
            peer.known.retain(|known| *known != pid);
            // What it asked of others, nobody waits for now.
            peer.unanswered.retain(|call| call.caller != pid);
            let watches =
                |watch: &&mut (u32, Option<(u32, u8)>)| watch.0 == pid && watch.1.is_none();
            if let Some(watch) = peer.watching.iter_mut().find(watches) {
                watch.1 = Some((gone.gid, code));
                told.push(peer.pid);
            }
        }
        told.sort_unstable();
        told.dedup();
        told
    }

    /// Requests `pid` has sent and not had answered: those an instance
    /// still owes it, and those the host answers for one that ended.
    fn pending(&self, pid: u32) -> usize {
        let calls = self.peers.iter().flat_map(|peer| &peer.unanswered);
        let owed = calls.filter(|call| call.caller == pid).count();
        owed + self.peer(pid).map_or(0, |peer| peer.orphaned.len())
    }

    /// `edge:ipc@1.send` at `now` (C3 §3.2): `payload` of type `kind` from
    /// `from` into the mailbox of `to`, which then has something to read.
    pub fn send(
        &mut self,
        now: u64,
        from: u32,
        to: u32,
        kind: u32,
        payload: &[u8],
    ) -> Result<(), Errno> {
        let guest = matches!(
            kind,
            TRACE | RPC_REQUEST | RPC_REPLY | RPC_CANCEL | RPC_NOTIFY_RESOURCE
        ) || kind >= APPLICATION;
        if kind == RPC_REQUEST {
            // A call past its deadline is nobody's: it is not kept.
            for peer in &mut self.peers {
                peer.unanswered
                    .retain(|call| call.until.is_none_or(|until| until > now));
            }
        }
        let sender = self.peer(from)?;
        if !guest || payload.len() > sender.member.message_bytes {
            return Err(Errno::InvalidArgument);
        }
        let receiver = self.peer(to)?;
        if payload.len() > receiver.member.message_bytes {
            return Err(Errno::InvalidArgument);
        }
        let known = to == SYSTEM || sender.known.contains(&to);
        if sender.member.trust == Trust::Untrusted && !known {
            return Err(Errno::PermissionDenied);
        }
        // What the host needs of an RPC frame; one it cannot read goes
        // through as it is, for the receiver to drop (C3 §4.2).
        let mut call = None;
        let mut answered = None;
        match kind {
            RPC_REQUEST => {
                if let Some((len, [id, procedure], at)) = frame(payload, 2) {
                    // Nothing answers a request of another length, which
                    // would keep its place at the provider (C3 §4.2).
                    if !matches!(len, 3 | 4) {
                        return Err(Errno::InvalidArgument);
                    }
                    if procedure == OPEN {
                        let opens = open_args(payload, at).is_some_and(|(uuid, major, minor)| {
                            let listens = |l: &&Listen| l.uuid == uuid && l.major == major;
                            let listen = receiver.listens.iter().find(listens);
                            listen.is_some_and(|listen| {
                                usable(&sender.member, &receiver.member, listen, minor)
                            })
                        });
                        if !opens {
                            return Err(Errno::PermissionDenied);
                        }
                    }
                    if self.pending(from) >= sender.member.pending_calls {
                        return Err(Errno::QuotaExceeded);
                    }
                    // A provider takes what its services have room for
                    // (C3 §4.2).
                    let room = receiver.listens.iter().map(|listen| listen.room);
                    let room = room.fold(0, usize::saturating_add);
                    if !receiver.listens.is_empty() && receiver.unanswered.len() >= room {
                        return Err(Errno::Busy);
                    }
                    // The deadline is the fourth element, after the
                    // arguments, whatever those are.
                    let deadline = (len == 4)
                        .then(|| cbor::decode(payload.get(at..)?, false).ok())
                        .flatten()
                        .and_then(|(_, args)| head(payload, &mut (at + args)))
                        .and_then(|(major, ms)| (major == 0).then_some(ms));
                    call = Some(Call {
                        caller: from,
                        id,
                        until: deadline.map(|ms| now.saturating_add(ms.saturating_mul(1000))),
                    });
                }
            }
            RPC_REPLY | RPC_CANCEL => {
                answered = frame(payload, 1).map(|(_, [id, _], _)| id);
                // A reply to a call that is over (answered, cancelled or
                // past its deadline) reaches nobody (C3 §4.1).
                if let (RPC_REPLY, Some(id)) = (kind, answered) {
                    let awaited = |call: &Call| {
                        call.caller == to
                            && call.id == id
                            && call.until.is_none_or(|until| until > now)
                    };
                    if !sender.unanswered.iter().any(awaited) {
                        self.peer_mut(from)?
                            .unanswered
                            .retain(|call| call.caller != to || call.id != id);
                        return Ok(());
                    }
                }
            }
            _ => {}
        }
        if receiver.mailbox.len() >= receiver.member.mailbox_count
            || receiver.queued + payload.len() > receiver.member.mailbox_bytes
        {
            return Err(Errno::Busy);
        }
        let gid = sender.gid;
        // An answer ends the call, and so does its caller's cancel.
        if let Some(id) = answered {
            let (asked, caller) = if kind == RPC_REPLY {
                (from, to)
            } else {
                (to, from)
            };
            let asked = self.peer_mut(asked)?;
            asked
                .unanswered
                .retain(|call| call.caller != caller || call.id != id);
        }
        let receiver = self.peer_mut(to)?;
        receiver.unanswered.extend(call);
        receiver.queued += payload.len();
        let message = Message {
            from,
            gid,
            kind,
            payload: payload.to_vec(),
        };
        receiver.mailbox.push_back(message);
        // Who sent to it, it may answer (C3 §3.6).
        if !receiver.known.contains(&from) {
            receiver.known.push(from);
        }
        Ok(())
    }

    /// The length and the sender of the message `pid` would read next, if
    /// that was not said yet: the `MESSAGE` event (C2 §4.3), once for each
    /// message that comes to the head of the mailbox.
    pub fn announce(&mut self, pid: u32) -> Option<(usize, u32)> {
        let peer = self.peer_mut(pid).ok()?;
        if peer.said.is_some() {
            return None;
        }
        let next = peer.next()?;
        let notice = next.map(Notice::message);
        let message = notice.as_ref().or(peer.mailbox.front())?;
        peer.said = Some(next);
        Some((message.payload.len(), message.from))
    }

    /// Whether [`Exchange::announce`] has something to say for `pid`.
    pub fn unannounced(&self, pid: u32) -> bool {
        self.peer(pid)
            .is_ok_and(|peer| peer.said.is_none() && peer.next().is_some())
    }

    /// `edge:ipc@1.recv`: takes the message `pid` reads next, if it fits
    /// `cap` bytes. That is what the host has to say of an instance that
    /// ended, once nothing that instance sent is left in the mailbox, and
    /// else the head of the mailbox.
    pub fn recv(&mut self, pid: u32, cap: usize) -> Result<Message, Errno> {
        let peer = self.peer_mut(pid)?;
        let message = match peer.next().ok_or(Errno::WouldBlock)? {
            Some(notice) => {
                let message = notice.message();
                if message.payload.len() > cap {
                    return Err(Errno::BufferTooSmall);
                }
                match notice {
                    Notice::Reply(at, ..) => drop(peer.orphaned.remove(at)),
                    Notice::Ended(at, ..) => drop(peer.watching.remove(at)),
                }
                message
            }
            None => {
                let head = peer.mailbox.front().ok_or(Errno::WouldBlock)?;
                if head.payload.len() > cap {
                    return Err(Errno::BufferTooSmall);
                }
                let message = peer.mailbox.pop_front().ok_or(Errno::WouldBlock)?;
                peer.queued -= message.payload.len();
                message
            }
        };
        peer.said = None;
        Ok(message)
    }

    /// `edge:ipc@1.listen` (C3 §6.1): `pid` provides the service from now
    /// on. `tags` are those of its manifest if none are given. Gives the
    /// service id.
    pub fn listen(
        &mut self,
        pid: u32,
        uuid: [u8; 16],
        major: u64,
        minor: u64,
        priority: u64,
        tags: Option<Vec<String>>,
    ) -> Result<u32, Errno> {
        let service = self.services.wrapping_add(1).max(1);
        let peer = self.peer_mut(pid)?;
        let provides = |p: &&Provide| p.uuid == uuid && p.major == major;
        let Some(entry) = peer.member.provides.iter().find(provides) else {
            return Err(Errno::PermissionDenied);
        };
        let system = uuid.starts_with(RESERVED) && peer.member.trust != Trust::System;
        if system || minor > entry.minor || priority > u64::from(entry.priority) {
            return Err(Errno::PermissionDenied);
        }
        if let Some(tags) = &tags
            && (tags.len() > MAX_TAGS || tags.iter().any(|tag| tag.len() > MAX_TAG))
        {
            return Err(Errno::InvalidArgument);
        }
        if peer
            .listens
            .iter()
            .any(|l| l.uuid == uuid && l.major == major)
        {
            return Err(Errno::AlreadyInUse);
        }
        peer.listens.push(Listen {
            service,
            uuid,
            major,
            minor,
            priority: priority as u8,
            name: entry.name.clone(),
            tags: tags.unwrap_or_else(|| entry.tags.clone()),
            room: usize::try_from(entry.concurrency.saturating_add(entry.queue))
                .unwrap_or(usize::MAX),
        });
        self.services = service;
        Ok(service)
    }

    /// `edge:ipc@1.unlisten`: `pid` no longer provides `service`.
    pub fn unlisten(&mut self, pid: u32, service: u32) -> Result<(), Errno> {
        let peer = self.peer_mut(pid)?;
        let before = peer.listens.len();
        peer.listens.retain(|listen| listen.service != service);
        match peer.listens.len() < before {
            true => Ok(()),
            false => Err(Errno::NoSuchResource),
        }
    }

    /// `edge:ipc@1.discover` (C3 §6.2): the providers of the service that
    /// `pid` may use, the one of the highest priority first, as a CBOR
    /// array of `[pid, service_id, container_id, name, major, minor,
    /// priority, tags]`. An untrusted caller may send to them from now on.
    pub fn discover(
        &mut self,
        pid: u32,
        uuid: [u8; 16],
        major: u64,
        min_minor: u64,
    ) -> Result<Vec<u8>, Errno> {
        let caller = &self.peer(pid)?.member;
        if !caller
            .consumes
            .iter()
            .any(|c| c.uuid == uuid && c.major == major)
        {
            return Err(Errno::PermissionDenied);
        }
        let mut found: Vec<(&Peer, &Listen)> = Vec::new();
        for provider in &self.peers {
            let listens = |l: &&Listen| l.uuid == uuid && l.major == major;
            if let Some(listen) = provider.listens.iter().find(listens)
                && usable(caller, &provider.member, listen, min_minor)
            {
                found.push((provider, listen));
            }
        }
        found.sort_by_key(|(provider, listen)| (core::cmp::Reverse(listen.priority), provider.pid));
        let int = |n: u64| Value::Int(i64::try_from(n).unwrap_or(i64::MAX));
        let entries = found.iter().map(|(provider, listen)| {
            Value::Array(vec![
                int(u64::from(provider.pid)),
                int(u64::from(listen.service)),
                Value::Bytes(provider.member.id.to_vec()),
                Value::text(&listen.name),
                int(listen.major),
                int(listen.minor),
                int(u64::from(listen.priority)),
                Value::Array(listen.tags.iter().map(|tag| Value::text(tag)).collect()),
            ])
        });
        let listed = Value::Array(entries.collect()).encode();
        let pids: Vec<u32> = found.iter().map(|(provider, _)| provider.pid).collect();
        let caller = self.peer_mut(pid)?;
        for provider in pids {
            if !caller.known.contains(&provider) {
                caller.known.push(provider);
            }
        }
        Ok(listed)
    }

    /// `edge:ipc@1.watch` (C3 §8): `pid` is sent `TERMINATED` when
    /// `target` ends.
    pub fn watch(&mut self, pid: u32, target: u32) -> Result<(), Errno> {
        self.peer(target)?;
        let peer = self.peer_mut(pid)?;
        if peer.watching.contains(&(target, None)) {
            return Ok(());
        }
        if peer.watching.len() >= peer.member.watches {
            return Err(Errno::QuotaExceeded);
        }
        peer.watching.push((target, None));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
