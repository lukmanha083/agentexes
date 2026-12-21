//! The HTTP the development channel needs and no more: one signed request
//! over one connection, and its answer. Written out here because it is some
//! eighty lines, against an HTTP client crate and what that would bring in.

use std::cell::Cell;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use edge_proto::{ABI, ABI_HEADER, AUTH_HEADER, Token};

/// A device's development agent and the token to sign requests with.
pub struct Client {
    address: String,
    token: Token,
    last_nonce: Cell<u64>,
}

/// An answer: its status and its body, which the agent always sends as text.
#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

/// Time to connect. A device on the same network answers in milliseconds.
const CONNECT: Duration = Duration::from_secs(5);
/// Time for the answer. `PUT /v1/run` answers once the container before it
/// has stopped and the new module has loaded.
const ANSWER: Duration = Duration::from_secs(20);

impl Client {
    /// A client for the agent at `address`, which is `host:port`.
    pub fn new(address: String, token: Token) -> Client {
        Client {
            address,
            token,
            last_nonce: Cell::new(0),
        }
    }

    /// The agent's address.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The time in milliseconds, or one more than the last nonce if the
    /// clock has not moved on: a device refuses a nonce that is not higher
    /// than every one before it, also across runs of this program. A clock
    /// set before 1970 gives no nonce a device would take, so it is an error.
    fn nonce(&self) -> Result<u64, String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "this computer's clock is set before 1970".to_string())?
            .as_millis() as u64;
        let nonce = now.max(self.last_nonce.get() + 1);
        self.last_nonce.set(nonce);
        Ok(nonce)
    }

    /// Sends one request and gives the answer, whatever its status.
    pub fn request(&self, method: &str, target: &str, body: &[u8]) -> Result<Response, String> {
        let failed = |what: &str, e: io::Error| format!("{what} {}: {e}", self.address);
        let address = self
            .address
            .to_socket_addrs()
            .map_err(|e| failed("cannot resolve", e))?
            .next()
            .ok_or_else(|| format!("{} has no address", self.address))?;
        let mut stream =
            TcpStream::connect_timeout(&address, CONNECT).map_err(|e| failed("cannot reach", e))?;
        stream
            .set_read_timeout(Some(ANSWER))
            .and_then(|()| stream.set_write_timeout(Some(ANSWER)))
            .map_err(|e| failed("cannot set a timeout for", e))?;

        let auth = edge_proto::authorization(&self.token, method, target, self.nonce()?, body);
        let head = format!(
            "{method} {target} HTTP/1.1\r\nHost: {}\r\n{ABI_HEADER}: {ABI}\r\n{AUTH_HEADER}: {auth}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.address,
            body.len(),
        );
        stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(body))
            .map_err(|e| failed("cannot send to", e))?;
        read_response(BufReader::new(stream)).map_err(|e| failed("no answer from", e))
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// Reads one line without its line ending.
fn line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut text = String::new();
    if reader.read_line(&mut text)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(text.trim_end_matches(['\r', '\n']).to_string())
}

/// Bodies are small text. A larger one is not from a development agent.
const MAX_BODY: usize = 1024 * 1024;

/// Reads a response whose body has a length, is chunked, or runs to the
/// end of the connection.
fn read_response(mut reader: impl BufRead) -> io::Result<Response> {
    let status_line = line(&mut reader)?;
    let status = status_line
        .strip_prefix("HTTP/1.")
        .and_then(|rest| rest.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| invalid("not an HTTP response"))?;

    let (mut length, mut chunked) = (None, false);
    loop {
        let header = line(&mut reader)?;
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            return Err(invalid("a header without a colon"));
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| invalid("a bad length"))?,
            );
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.eq_ignore_ascii_case("chunked");
        }
    }

    let mut body = Vec::new();
    let take = |reader: &mut dyn BufRead, body: &mut Vec<u8>, size: usize| {
        if body.len() + size > MAX_BODY {
            return Err(invalid("the body is too large"));
        }
        let start = body.len();
        body.resize(start + size, 0);
        reader.read_exact(&mut body[start..])
    };
    if chunked {
        loop {
            let size_line = line(&mut reader)?;
            let size = size_line.split(';').next().unwrap_or_default().trim();
            let size = usize::from_str_radix(size, 16).map_err(|_| invalid("a bad chunk size"))?;
            if size == 0 {
                break;
            }
            take(&mut reader, &mut body, size)?;
            line(&mut reader)?;
        }
    } else if let Some(length) = length {
        take(&mut reader, &mut body, length)?;
    } else {
        reader.take(MAX_BODY as u64).read_to_end(&mut body)?;
    }
    Ok(Response {
        status,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(raw: &str) -> io::Result<Response> {
        read_response(raw.as_bytes())
    }

    fn answer(status: u16, body: &str) -> Response {
        Response {
            status,
            body: body.to_string(),
        }
    }

    #[test]
    fn a_body_with_a_length() {
        let raw = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nrun=1\nleft on the wire";
        assert_eq!(read(raw).expect("reads"), answer(200, "run=1\n"));
    }

    #[test]
    fn a_chunked_body() {
        let raw = "HTTP/1.1 400 Bad Request\r\ntransfer-encoding: Chunked\r\n\r\n4\r\nno i\r\nA;x=y\r\nnstance: x\r\n0\r\n\r\n";
        assert_eq!(read(raw).expect("reads"), answer(400, "no instance: x"));
    }

    #[test]
    fn a_body_to_the_end_of_the_connection() {
        assert_eq!(
            read("HTTP/1.0 200 OK\r\n\r\nall of it").expect("reads"),
            answer(200, "all of it")
        );
        assert_eq!(
            read("HTTP/1.1 204 No Content\r\n\r\n").expect("reads"),
            answer(204, "")
        );
    }

    #[test]
    fn what_is_cut_short_or_not_http_is_an_error() {
        for raw in [
            "",
            "SSH-2.0-OpenSSH\r\n",
            "HTTP/1.1 OK\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nrun",
            "HTTP/1.1 200 OK\r\nContent-Length: six\r\n\r\n",
            "HTTP/1.1 200 OK\r\nno colon\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffff\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\n\r\n",
        ] {
            assert!(read(raw).is_err(), "{raw:?}");
        }
    }

    #[test]
    fn nonces_only_grow() {
        let client = Client::new("localhost:9000".into(), [0; 32]);
        let first = client.nonce().expect("a clock after 1970");
        assert!(first > 1_700_000_000_000, "the time in milliseconds");
        client.last_nonce.set(u64::MAX - 5);
        assert_eq!(client.nonce(), Ok(u64::MAX - 4));
    }
}
