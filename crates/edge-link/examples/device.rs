//! A device on a computer, for `npm run device` of `edge/gateway/`: the
//! link of the firmware with real signatures, driven by lines on stdin.
//!
//! ```text
//! device ID SEED SERVER_KEY        all in hex; prints the public key
//! publish TOPIC HEX                ok, or the error
//! request                          the request in hex
//! answer HEX                       how many messages it lets drop, or why not
//! restart                          what is in memory is gone
//! ```

use std::io::{BufRead, Write, stdin, stdout};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use edge_link::{Link, Marks, Status};

fn bytes(hex: &str) -> Vec<u8> {
    let byte = |pair: &[u8]| u8::from_str_radix(str::from_utf8(pair).expect("hex"), 16);
    let bytes = hex.as_bytes().chunks(2).map(byte);
    bytes.collect::<Result<_, _>>().expect("hex")
}

fn array<const N: usize>(hex: &str) -> [u8; N] {
    bytes(hex).try_into().expect("the right length")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [id, seed, server] = args.as_slice() else {
        panic!("device ID SEED SERVER_KEY")
    };
    let id = array(id);
    let key = SigningKey::from_bytes(&array(seed));
    let server: [u8; 32] = array(server);
    println!("{}", hex(key.verifying_key().as_bytes()));

    // What would be in flash.
    let mut flash = Marks::default();
    let mut link = Link::new(id, flash);
    let mut sent = None;
    for line in stdin().lock().lines() {
        let line = line.expect("a line");
        let words: Vec<&str> = line.split(' ').collect();
        let said = match words.as_slice() {
            ["publish", topic, payload] => match link.publish(topic, &bytes(payload)) {
                Ok(()) => "ok".to_owned(),
                Err(errno) => format!("{errno:?}"),
            },
            ["request"] => {
                if let Some(marks) = link.wants() {
                    flash = marks;
                    link.reserved(marks);
                }
                let status = Status {
                    firmware: "0.1.0",
                    wake: "interval",
                };
                let unsent = link.request(status).expect("numbers are reserved");
                let signature = key.sign(unsent.signed()).to_bytes();
                let request = unsent.sign(&signature);
                let body = hex(request.body());
                sent = Some(request);
                body
            }
            ["answer", response] => {
                let sent = sent.as_ref().expect("a request before its answer");
                let verify = |signed: &[u8], signature: &[u8; 64]| {
                    let key = VerifyingKey::from_bytes(&server).expect("a key");
                    let signature = Signature::from_bytes(signature);
                    key.verify_strict(signed, &signature).is_ok()
                };
                match sent.answer(&bytes(response), &server, verify) {
                    Ok(answer) => format!("{} {}", link.take(&answer), answer.now_ms),
                    Err(error) => format!("{error:?}"),
                }
            }
            ["restart"] => {
                link = Link::new(id, flash);
                "ok".to_owned()
            }
            _ => panic!("no such line: {line}"),
        };
        println!("{said}");
        stdout().flush().expect("someone listens");
    }
}
