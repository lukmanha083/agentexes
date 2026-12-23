use super::*;

const SERVICE: [u8; 16] = [7; 16];

fn member(trust: Trust) -> Member {
    Member {
        id: [0; 16],
        trust,
        mailbox_bytes: 64,
        mailbox_count: 4,
        message_bytes: 32,
        watches: 2,
        pending_calls: 2,
        provides: Vec::new(),
        consumes: Vec::new(),
    }
}

fn provider(id: u8, trust: Trust, priority: u8) -> Member {
    let provide = Provide {
        uuid: SERVICE,
        major: 1,
        minor: 2,
        name: format!("p{id}"),
        priority,
        tags: vec!["a".to_string()],
        concurrency: 16,
        queue: 64,
    };
    Member {
        id: [id; 16],
        provides: vec![provide],
        ..member(trust)
    }
}

fn client(trust: Trust, provider: Option<[u8; 16]>) -> Member {
    let consume = Consume {
        uuid: SERVICE,
        major: 1,
        min_minor: 1,
        provider,
    };
    Member {
        consumes: vec![consume],
        ..member(trust)
    }
}

fn ints(values: &[i64]) -> Vec<u8> {
    Value::Array(values.iter().map(|v| Value::Int(*v)).collect()).encode()
}

/// A request `[id, procedure, args]`, with a deadline if one is given.
fn request(id: i64, procedure: i64, args: Value, deadline: Option<i64>) -> Vec<u8> {
    let mut frame = vec![Value::Int(id), Value::Int(procedure), args];
    frame.extend(deadline.map(Value::Int));
    Value::Array(frame).encode()
}

fn open(id: i64, minor: i64) -> Vec<u8> {
    let args = vec![
        Value::Bytes(SERVICE.to_vec()),
        Value::Int(1),
        Value::Int(minor),
    ];
    request(id, 300, Value::Array(args), None)
}

fn decoded(message: &Message) -> Value {
    cbor::decode(&message.payload, true).expect("CBOR").0
}

#[test]
fn a_message_is_copied_stamped_and_read_in_order() {
    let mut exchange = Exchange::new();
    exchange.join(2, 20, member(Trust::Trusted));
    exchange.join(3, 30, member(Trust::Trusted));
    assert_eq!(exchange.recv(3, 32), Err(Errno::WouldBlock));
    assert_eq!(exchange.announce(3), None);
    assert_eq!(exchange.send(0, 2, 3, 64, b"one"), Ok(()));
    assert_eq!(exchange.send(0, 2, 3, 65, b"second"), Ok(()));
    // The event says the head once, and the next head after it was read.
    assert!(exchange.unannounced(3));
    assert_eq!(exchange.announce(3), Some((3, 2)));
    assert_eq!(exchange.announce(3), None);
    assert!(!exchange.unannounced(3));
    let first = exchange.recv(3, 32).expect("a message");
    assert_eq!((first.from, first.gid, first.kind), (2, 20, 64));
    assert_eq!(first.payload, b"one");
    assert_eq!(exchange.announce(3), Some((6, 2)));
    // One that does not fit stays.
    assert_eq!(exchange.recv(3, 5), Err(Errno::BufferTooSmall));
    assert_eq!(exchange.recv(3, 6).expect("a message").payload, b"second");
    assert_eq!(exchange.recv(3, 6), Err(Errno::WouldBlock));
}

#[test]
fn a_send_is_refused_by_type_size_and_a_full_mailbox() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, member(Trust::Trusted));
    exchange.join(3, 3, member(Trust::Trusted));
    assert_eq!(exchange.send(0, 2, 9, 64, b""), Err(Errno::NoSuchProcess));
    assert_eq!(exchange.send(0, 9, 3, 64, b""), Err(Errno::NoSuchProcess));
    // The types of the host, and the reserved ones.
    for kind in [0, 1, 6, 8, 9, 63] {
        assert_eq!(
            exchange.send(0, 2, 3, kind, b""),
            Err(Errno::InvalidArgument)
        );
    }
    assert_eq!(
        exchange.send(0, 2, 3, 64, &[0; 33]),
        Err(Errno::InvalidArgument)
    );
    // 64 bytes of mailbox: two messages of 32, and no third byte.
    assert_eq!(exchange.send(0, 2, 3, 64, &[0; 32]), Ok(()));
    assert_eq!(exchange.send(0, 2, 3, 64, &[0; 32]), Ok(()));
    assert_eq!(exchange.send(0, 2, 3, 64, &[0; 1]), Err(Errno::Busy));
    exchange.recv(3, 32).expect("a message");
    // Four messages, and no fifth.
    for _ in 0..3 {
        assert_eq!(exchange.send(0, 2, 3, 64, b""), Ok(()));
    }
    assert_eq!(exchange.send(0, 2, 3, 64, b""), Err(Errno::Busy));
}

#[test]
fn an_untrusted_instance_sends_to_whom_it_heard_from_or_found() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, client(Trust::Untrusted, None));
    exchange.join(3, 3, provider(3, Trust::Trusted, 10));
    exchange.join(4, 4, member(Trust::Trusted));
    assert_eq!(
        exchange.send(0, 2, 3, 64, b""),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.send(0, 2, 4, 64, b""),
        Err(Errno::PermissionDenied)
    );
    // Who wrote to it.
    assert_eq!(exchange.send(0, 4, 2, 64, b""), Ok(()));
    assert_eq!(exchange.send(0, 2, 4, 64, b""), Ok(()));
    // Whom discovery listed.
    exchange
        .listen(3, SERVICE, 1, 2, 10, None)
        .expect("listens");
    exchange.discover(2, SERVICE, 1, 0).expect("discovers");
    assert_eq!(exchange.send(0, 2, 3, 64, b""), Ok(()));
}

#[test]
fn listen_is_what_the_manifest_provides() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, provider(2, Trust::Trusted, 10));
    exchange.join(3, 3, member(Trust::Trusted));
    assert_eq!(
        exchange.listen(3, SERVICE, 1, 0, 0, None),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.listen(2, [8; 16], 1, 0, 0, None),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.listen(2, SERVICE, 2, 0, 0, None),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.listen(2, SERVICE, 1, 3, 0, None),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.listen(2, SERVICE, 1, 2, 11, None),
        Err(Errno::PermissionDenied)
    );
    let long = Some(vec!["a".repeat(16)]);
    assert_eq!(
        exchange.listen(2, SERVICE, 1, 2, 10, long),
        Err(Errno::InvalidArgument)
    );
    let service = exchange.listen(2, SERVICE, 1, 1, 5, None).expect("listens");
    assert_eq!(
        exchange.listen(2, SERVICE, 1, 1, 5, None),
        Err(Errno::AlreadyInUse)
    );
    assert_eq!(
        exchange.unlisten(2, service + 1),
        Err(Errno::NoSuchResource)
    );
    assert_eq!(exchange.unlisten(2, service), Ok(()));
    assert!(
        exchange
            .listen(2, SERVICE, 1, 1, 5, None)
            .is_ok_and(|again| again != service)
    );
}

#[test]
fn a_reserved_service_is_the_system_s() {
    let mut reserved = *b"edge-sys-time\0\0\0";
    reserved[15] = 1;
    let provides = |trust| {
        let mut member = provider(2, trust, 10);
        member.provides[0].uuid = reserved;
        member
    };
    let mut exchange = Exchange::new();
    exchange.join(2, 2, provides(Trust::Trusted));
    exchange.join(3, 3, provides(Trust::System));
    assert_eq!(
        exchange.listen(2, reserved, 1, 0, 0, None),
        Err(Errno::PermissionDenied)
    );
    assert!(exchange.listen(3, reserved, 1, 0, 0, None).is_ok());
}

#[test]
fn discovery_lists_the_providers_a_caller_may_use() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, provider(2, Trust::Untrusted, 50));
    exchange.join(3, 3, provider(3, Trust::Trusted, 10));
    exchange.join(4, 4, provider(4, Trust::Trusted, 10));
    exchange.join(5, 5, client(Trust::Trusted, None));
    exchange.join(6, 6, client(Trust::Untrusted, None));
    exchange.join(7, 7, client(Trust::Untrusted, Some([2; 16])));
    exchange.join(8, 8, member(Trust::Trusted));
    let a = exchange
        .listen(2, SERVICE, 1, 2, 50, None)
        .expect("listens");
    let b = exchange
        .listen(4, SERVICE, 1, 2, 10, Some(vec!["x".into()]))
        .expect("listens");
    let c = exchange
        .listen(3, SERVICE, 1, 1, 10, None)
        .expect("listens");
    let pids = |listed: Vec<u8>| -> Vec<i64> {
        let Value::Array(entries) = cbor::decode(&listed, true).expect("CBOR").0 else {
            panic!("an array");
        };
        let pid = |entry: &Value| match entry {
            Value::Array(fields) => match fields[0] {
                Value::Int(pid) => pid,
                _ => panic!("a pid"),
            },
            _ => panic!("an entry"),
        };
        entries.iter().map(pid).collect()
    };
    // Without the grant, nothing; another major is another service.
    assert_eq!(
        exchange.discover(8, SERVICE, 1, 0),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.discover(5, SERVICE, 2, 0),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.discover(9, SERVICE, 1, 0),
        Err(Errno::NoSuchProcess)
    );
    // The highest priority first, equal ones by pid.
    let all = exchange.discover(5, SERVICE, 1, 0).expect("discovers");
    assert_eq!(pids(all.clone()), [2, 3, 4]);
    // The minor asked for, and the one the manifest asks for.
    assert_eq!(
        pids(exchange.discover(5, SERVICE, 1, 2).expect("discovers")),
        [2, 4]
    );
    assert_eq!(
        pids(exchange.discover(5, SERVICE, 1, 3).expect("discovers")),
        []
    );
    // An untrusted caller: trusted providers, or the one it names.
    assert_eq!(
        pids(exchange.discover(6, SERVICE, 1, 0).expect("discovers")),
        [3, 4]
    );
    assert_eq!(
        pids(exchange.discover(7, SERVICE, 1, 0).expect("discovers")),
        [2]
    );
    // An entry in full.
    let Value::Array(entries) = cbor::decode(&all, true).expect("CBOR").0 else {
        panic!("an array");
    };
    let text = |s: &str| Value::text(s);
    let expected = |pid: i64, service: u32, name: &str, minor: i64, priority: i64, tag: &str| {
        Value::Array(vec![
            Value::Int(pid),
            Value::Int(i64::from(service)),
            Value::Bytes(vec![pid as u8; 16]),
            text(name),
            Value::Int(1),
            Value::Int(minor),
            Value::Int(priority),
            Value::Array(vec![text(tag)]),
        ])
    };
    assert_eq!(entries[0], expected(2, a, "p2", 2, 50, "a"));
    assert_eq!(entries[1], expected(3, c, "p3", 1, 10, "a"));
    assert_eq!(entries[2], expected(4, b, "p4", 2, 10, "x"));
    // What no longer listens is not found.
    exchange.unlisten(2, a).expect("unlistens");
    assert_eq!(
        pids(exchange.discover(5, SERVICE, 1, 0).expect("discovers")),
        [3, 4]
    );
}

#[test]
fn an_open_needs_the_grant_whoever_gave_the_pid() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, provider(2, Trust::Trusted, 10));
    exchange.join(3, 3, client(Trust::Trusted, None));
    exchange.join(4, 4, member(Trust::Trusted));
    exchange.join(5, 5, client(Trust::Trusted, Some([9; 16])));
    // Nobody listens yet.
    assert_eq!(
        exchange.send(0, 3, 2, RPC_REQUEST, &open(1, 1)),
        Err(Errno::PermissionDenied)
    );
    exchange
        .listen(2, SERVICE, 1, 2, 10, None)
        .expect("listens");
    assert_eq!(exchange.send(0, 3, 2, RPC_REQUEST, &open(1, 1)), Ok(()));
    // A minor the provider does not have; no grant; another provider named.
    assert_eq!(
        exchange.send(0, 3, 2, RPC_REQUEST, &open(2, 3)),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.send(0, 4, 2, RPC_REQUEST, &open(1, 1)),
        Err(Errno::PermissionDenied)
    );
    assert_eq!(
        exchange.send(0, 5, 2, RPC_REQUEST, &open(1, 1)),
        Err(Errno::PermissionDenied)
    );
    // Arguments that are not those of an `OPEN`.
    let odd = request(3, 300, Value::Int(1), None);
    assert_eq!(
        exchange.send(0, 3, 2, RPC_REQUEST, &odd),
        Err(Errno::PermissionDenied)
    );
    // Another procedure is between the two of them.
    assert_eq!(
        exchange.send(0, 4, 2, RPC_REQUEST, &request(1, 7, Value::Null, None)),
        Ok(())
    );
}

#[test]
fn the_calls_a_provider_did_not_answer_are_answered_when_it_ends() {
    let mut exchange = Exchange::new();
    let roomy = || Member {
        mailbox_bytes: 512,
        mailbox_count: 16,
        ..member(Trust::Trusted)
    };
    exchange.join(2, 20, roomy());
    exchange.join(3, 3, roomy());
    let ask = |id| request(id, 7, Value::Null, None);
    assert_eq!(exchange.send(0, 3, 2, RPC_REQUEST, &ask(1)), Ok(()));
    assert_eq!(exchange.send(0, 3, 2, RPC_REQUEST, &ask(2)), Ok(()));
    // Two pending calls, and no third.
    assert_eq!(
        exchange.send(0, 3, 2, RPC_REQUEST, &ask(3)),
        Err(Errno::QuotaExceeded)
    );
    // An answer makes room; so does a cancel.
    let reply = Value::Array(vec![Value::Int(1), Value::Bool(false), Value::Null]).encode();
    assert_eq!(exchange.send(0, 2, 3, RPC_REPLY, &reply), Ok(()));
    assert_eq!(exchange.send(0, 3, 2, RPC_REQUEST, &ask(3)), Ok(()));
    assert_eq!(exchange.send(0, 3, 2, RPC_CANCEL, &ints(&[3])), Ok(()));
    // One with a deadline, which passes.
    let brief = request(4, 7, Value::Array(vec![Value::text("x")]), Some(50));
    assert_eq!(exchange.send(1000, 3, 2, RPC_REQUEST, &brief), Ok(()));
    assert_eq!(
        exchange.send(1000, 3, 2, RPC_REQUEST, &ask(5)),
        Err(Errno::QuotaExceeded)
    );
    exchange.recv(2, 32).expect("a message");
    assert_eq!(exchange.send(51_000, 3, 2, RPC_REQUEST, &ask(5)), Ok(()));
    // The provider ends: its answer to 2 and 5 is the host's, after what
    // it sent itself; 1 was answered, 3 cancelled, 4 given up.
    assert_eq!(exchange.leave(60_000, 2, 243), [3]);
    assert_eq!(exchange.recv(3, 32).expect("the reply").payload, reply);
    for id in [2, 5] {
        let ended = exchange.recv(3, 32).expect("a reply");
        assert_eq!((ended.from, ended.gid, ended.kind), (2, 20, RPC_REPLY));
        let expected = vec![
            Value::Int(id),
            Value::Bool(true),
            Value::Int(8),
            Value::text("provider ended"),
        ];
        assert_eq!(decoded(&ended), Value::Array(expected));
    }
    assert_eq!(exchange.recv(3, 32), Err(Errno::WouldBlock));
    assert_eq!(exchange.send(0, 3, 2, 64, b""), Err(Errno::NoSuchProcess));
}

#[test]
fn a_watcher_is_told_of_the_end_also_with_a_full_mailbox() {
    let mut exchange = Exchange::new();
    for pid in 2..=5 {
        exchange.join(pid, pid * 10, member(Trust::Trusted));
    }
    assert_eq!(exchange.watch(2, 9), Err(Errno::NoSuchProcess));
    assert_eq!(exchange.watch(2, 3), Ok(()));
    assert_eq!(exchange.watch(2, 3), Ok(()), "once is enough");
    assert_eq!(exchange.watch(2, 4), Ok(()));
    assert_eq!(exchange.watch(2, 5), Err(Errno::QuotaExceeded));
    assert_eq!(exchange.watch(5, 3), Ok(()));
    for _ in 0..4 {
        assert_eq!(exchange.send(0, 3, 2, 64, &[1; 16]), Ok(()));
    }
    assert_eq!(exchange.send(0, 3, 2, 64, b""), Err(Errno::Busy));
    assert_eq!(exchange.leave(0, 3, 7), [2, 5]);
    // What it sent is read first.
    for _ in 0..4 {
        assert_eq!(exchange.recv(2, 32).expect("a message").from, 3);
    }
    let ended = exchange.recv(2, 32).expect("the end");
    assert_eq!((ended.from, ended.kind), (SYSTEM, TERMINATED));
    assert_eq!(
        decoded(&ended),
        Value::Array(vec![Value::Int(3), Value::Int(30), Value::Int(7)])
    );
    // The end made room for another watch; the one that left is unknown.
    assert_eq!(exchange.watch(2, 5), Ok(()));
    assert_eq!(exchange.leave(0, 3, 7), []);
    // Who ends is told of nobody.
    assert_eq!(exchange.leave(0, 2, 0), []);
    assert_eq!(exchange.leave(0, 4, 0), []);
}

#[test]
fn a_frame_the_host_cannot_read_goes_through() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, member(Trust::Trusted));
    exchange.join(3, 3, member(Trust::Trusted));
    for bad in [
        &b""[..],
        b"\xff",
        b"\x82\x01",
        b"\x83\x61a\x01\x01",
        b"\x9b\xff",
    ] {
        assert_eq!(exchange.send(0, 3, 2, RPC_REQUEST, bad), Ok(()));
        assert_eq!(exchange.send(0, 2, 3, RPC_REPLY, bad), Ok(()));
        exchange.recv(2, 32).expect("a message");
        // A reply the host can read answers no call: it reaches nobody.
        let read = bad == b"\x82\x01";
        assert_eq!(exchange.recv(3, 32).is_err(), read);
    }
    // A request it can read, of a length nothing answers, is refused.
    for bad in [&b"\x82\x01\x01"[..], b"\x85\x01\x01\xf6\x01\x01"] {
        let sent = exchange.send(0, 3, 2, RPC_REQUEST, bad);
        assert_eq!(sent, Err(Errno::InvalidArgument));
    }
    // None of them is a pending call.
    assert_eq!(exchange.leave(0, 2, 0), []);
}

#[test]
fn what_the_host_keeps_for_an_instance_is_bounded() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, member(Trust::Trusted));
    // A watch whose end was not read keeps its place among the two.
    for pid in 3..=5 {
        exchange.join(pid, pid, member(Trust::Trusted));
    }
    assert_eq!(exchange.watch(2, 3), Ok(()));
    assert_eq!(exchange.watch(2, 4), Ok(()));
    assert_eq!(exchange.leave(0, 3, 0), [2]);
    assert_eq!(exchange.watch(2, 5), Err(Errno::QuotaExceeded));
    assert_eq!(exchange.announce(2), Some((4, SYSTEM)));
    assert_eq!(exchange.recv(2, 3), Err(Errno::BufferTooSmall));
    assert_eq!(exchange.recv(2, 32).expect("the end").kind, TERMINATED);
    assert_eq!(exchange.watch(2, 5), Ok(()));
    // A call whose answer by the host was not read stays one of the two.
    let ask = |id| request(id, 7, Value::Null, None);
    assert_eq!(exchange.send(0, 2, 4, RPC_REQUEST, &ask(1)), Ok(()));
    assert_eq!(exchange.send(0, 2, 5, RPC_REQUEST, &ask(2)), Ok(()));
    assert_eq!(exchange.leave(0, 4, 0), [2]);
    exchange.join(6, 6, member(Trust::Trusted));
    assert_eq!(
        exchange.send(0, 2, 6, RPC_REQUEST, &ask(3)),
        Err(Errno::QuotaExceeded)
    );
    // The answer before the end, of the same instance.
    assert!(exchange.unannounced(2));
    assert_eq!(exchange.recv(2, 32).expect("the reply").kind, RPC_REPLY);
    assert_eq!(exchange.recv(2, 32).expect("the end").kind, TERMINATED);
    assert_eq!(exchange.recv(2, 32), Err(Errno::WouldBlock));
    assert_eq!(exchange.send(0, 2, 6, RPC_REQUEST, &ask(3)), Ok(()));
}

#[test]
fn a_call_past_its_deadline_is_not_kept() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, member(Trust::Trusted));
    exchange.join(3, 3, member(Trust::Trusted));
    // Many more than the two pending calls, each given up before the next.
    for round in 0..50u64 {
        let brief = request(1, 7, Value::Null, Some(1));
        assert_eq!(
            exchange.send(round * 2000, 3, 2, RPC_REQUEST, &brief),
            Ok(())
        );
        exchange.recv(2, 32).expect("the request");
    }
    let kept: usize = exchange
        .peers
        .iter()
        .map(|peer| peer.unanswered.len())
        .sum();
    assert_eq!(kept, 1);
}

#[test]
fn what_an_event_said_is_what_is_read() {
    let mut exchange = Exchange::new();
    for pid in 2..=5 {
        exchange.join(pid, pid, member(Trust::Trusted));
    }
    // A message was said; a provider ends, and its answer waits.
    assert_eq!(
        exchange.send(0, 2, 3, RPC_REQUEST, &request(1, 7, Value::Null, None)),
        Ok(())
    );
    assert_eq!(exchange.send(0, 4, 2, 64, b"x"), Ok(()));
    assert_eq!(exchange.announce(2), Some((1, 4)));
    assert_eq!(exchange.leave(0, 3, 0), [2]);
    assert_eq!(exchange.announce(2), None);
    assert_eq!(exchange.recv(2, 1).expect("what was said").payload, b"x");
    // The end of a watched one was said; another's answer waits.
    assert_eq!(exchange.watch(2, 4), Ok(()));
    assert_eq!(
        exchange.send(0, 2, 5, RPC_REQUEST, &request(2, 7, Value::Null, None)),
        Ok(())
    );
    assert_eq!(exchange.recv(2, 32).expect("the reply of 3").from, 3);
    assert_eq!(exchange.leave(0, 4, 0), [2]);
    assert_eq!(exchange.announce(2), Some((4, SYSTEM)));
    assert_eq!(exchange.leave(0, 5, 0), [2]);
    assert_eq!(exchange.recv(2, 4).expect("what was said").kind, TERMINATED);
    assert_eq!(exchange.announce(2).map(|(_, from)| from), Some(5));
    assert_eq!(
        exchange.recv(2, 32).expect("the reply of 5").kind,
        RPC_REPLY
    );
}

#[test]
fn a_provider_takes_the_requests_its_services_have_room_for() {
    let mut exchange = Exchange::new();
    let mut serves = provider(2, Trust::Trusted, 10);
    serves.provides[0].concurrency = 1;
    serves.provides[0].queue = 2;
    exchange.join(2, 2, serves);
    let asks = || Member {
        pending_calls: 8,
        ..member(Trust::Trusted)
    };
    exchange.join(3, 3, asks());
    exchange.join(4, 4, asks());
    let ask = |id| request(id, 7, Value::Null, None);
    // Before it listens it is no provider, and nothing bounds it here.
    for id in 1..=4 {
        assert_eq!(exchange.send(0, 3, 2, RPC_REQUEST, &ask(id)), Ok(()));
        exchange.recv(2, 32).expect("the request");
        let reply = Value::Array(vec![Value::Int(id), Value::Bool(false), Value::Null]).encode();
        assert_eq!(exchange.send(0, 2, 3, RPC_REPLY, &reply), Ok(()));
        exchange.recv(3, 32).expect("the reply");
    }
    exchange
        .listen(2, SERVICE, 1, 2, 10, None)
        .expect("listens");
    // One at work and two that wait, whoever asks; the fourth is refused.
    assert_eq!(exchange.send(0, 3, 2, RPC_REQUEST, &ask(1)), Ok(()));
    assert_eq!(exchange.send(0, 4, 2, RPC_REQUEST, &ask(1)), Ok(()));
    assert_eq!(exchange.send(0, 3, 2, RPC_REQUEST, &ask(2)), Ok(()));
    assert_eq!(
        exchange.send(0, 4, 2, RPC_REQUEST, &ask(2)),
        Err(Errno::Busy)
    );
    // An answer makes room, and other messages are not counted.
    assert_eq!(exchange.send(0, 4, 2, 64, b""), Ok(()));
    let reply = Value::Array(vec![Value::Int(1), Value::Bool(false), Value::Null]).encode();
    assert_eq!(exchange.send(0, 2, 3, RPC_REPLY, &reply), Ok(()));
    exchange.recv(2, 32).expect("room in the mailbox");
    assert_eq!(exchange.send(0, 4, 2, RPC_REQUEST, &ask(2)), Ok(()));
}

#[test]
fn the_system_is_an_instance_anyone_may_write_to() {
    let mut exchange = Exchange::new();
    let mut system = provider(0, Trust::System, 200);
    system.provides[0].uuid = *b"edge-sys-time\0\0\0";
    exchange.join(SYSTEM, SYSTEM, system);
    exchange
        .listen(SYSTEM, *b"edge-sys-time\0\0\0", 1, 0, 200, None)
        .expect("listens");
    exchange.join(2, 2, member(Trust::Untrusted));
    assert_eq!(exchange.send(0, 2, SYSTEM, 64, b"x"), Ok(()));
    let read = exchange.recv(SYSTEM, 32).expect("the message");
    assert_eq!((read.from, read.kind), (2, 64));
    assert_eq!(exchange.send(0, SYSTEM, 2, RPC_REPLY, b""), Ok(()));
}

#[test]
fn a_reply_reaches_only_who_still_waits_for_it() {
    let mut exchange = Exchange::new();
    exchange.join(2, 2, member(Trust::Trusted));
    exchange.join(3, 3, member(Trust::Trusted));
    let reply = |id| Value::Array(vec![Value::Int(id), Value::Bool(false), Value::Null]).encode();
    let ask = |exchange: &mut Exchange, now, id, deadline| {
        let asked = request(id, 302, Value::Null, deadline);
        assert_eq!(exchange.send(now, 2, 3, RPC_REQUEST, &asked), Ok(()));
        exchange.recv(3, 64).expect("the request");
    };
    // In time it is delivered, and once only.
    ask(&mut exchange, 0, 1, Some(10));
    assert_eq!(exchange.send(9_999, 3, 2, RPC_REPLY, &reply(1)), Ok(()));
    assert_eq!(exchange.recv(2, 64).expect("the reply").kind, RPC_REPLY);
    assert_eq!(exchange.send(9_999, 3, 2, RPC_REPLY, &reply(1)), Ok(()));
    assert_eq!(exchange.recv(2, 64).err(), Some(Errno::WouldBlock));
    // Past the deadline the caller has given up.
    ask(&mut exchange, 20_000, 2, Some(10));
    assert_eq!(exchange.send(30_000, 3, 2, RPC_REPLY, &reply(2)), Ok(()));
    assert_eq!(exchange.recv(2, 64).err(), Some(Errno::WouldBlock));
    // So it has when it cancelled.
    ask(&mut exchange, 40_000, 3, None);
    assert_eq!(exchange.send(40_000, 2, 3, RPC_CANCEL, &ints(&[3])), Ok(()));
    assert_eq!(exchange.send(40_000, 3, 2, RPC_REPLY, &reply(3)), Ok(()));
    assert_eq!(exchange.recv(2, 64).err(), Some(Errno::WouldBlock));
    // None of them is pending.
    assert_eq!(exchange.leave(50_000, 3, 0), []);
}
