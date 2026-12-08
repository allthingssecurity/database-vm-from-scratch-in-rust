//! The framing of protocol 3 (PostgreSQL's "Message Formats"): after the
//! startup packet, every message is a one-byte type, a four-byte length
//! that counts itself and the body but not the type byte, then the body.
//! Integers are big-endian; strings end with a zero byte.

use std::io::{self, Read};

/// The longest message we accept: one statement's text and its
/// arguments. PostgreSQL's own limit is 1 GB; a client that sends more
/// than this is cut off rather than allowed to fill the memory.
pub const MAX_MESSAGE: usize = 64 << 20;

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// Reads exactly `n` bytes, or None at a clean end of the stream before
/// the first byte.
fn exact(r: &mut impl Read, n: usize) -> io::Result<Option<Vec<u8>>> {
    let mut buf = vec![0; n];
    let mut got = 0;
    while got < n {
        match r.read(&mut buf[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(bad("connection closed in a message")),
            Ok(k) => got += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Some(buf))
}

fn length(b: &[u8], min: usize) -> io::Result<usize> {
    let n = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
    if n < min || n > MAX_MESSAGE {
        return Err(bad("invalid message length"));
    }
    Ok(n)
}

/// The startup packet (and SSLRequest, GSSENCRequest, CancelRequest):
/// a length, then the body, which starts with a four-byte code.
pub fn startup(r: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let Some(len) = exact(r, 4)? else {
        return Ok(None);
    };
    let n = length(&len, 8)?;
    exact(r, n - 4)?
        .map(Some)
        .ok_or_else(|| bad("connection closed in the startup packet"))
}

/// One message after startup: its type byte and its body.
pub fn message(r: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let Some(head) = exact(r, 5)? else {
        return Ok(None);
    };
    let n = length(&head[1..], 4)?;
    let body = exact(r, n - 4)?
        .ok_or_else(|| bad("connection closed in a message"))?;
    Ok(Some((head[0], body)))
}

/// Reads the fields of a message body in order.
pub struct Fields<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Fields<'a> {
    pub fn new(b: &'a [u8]) -> Fields<'a> {
        Fields { b, at: 0 }
    }

    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len());
        let end = end.ok_or_else(|| bad("message too short"))?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }

    pub fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn i16(&mut self) -> io::Result<i16> {
        let b = self.take(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }

    pub fn i32(&mut self) -> io::Result<i32> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// A count (of parameters, formats): never negative.
    pub fn count(&mut self) -> io::Result<usize> {
        let n = self.i16()?;
        usize::try_from(n).map_err(|_| bad("negative count"))
    }

    pub fn bytes(&mut self, n: usize) -> io::Result<&'a [u8]> {
        self.take(n)
    }

    /// A zero-terminated string, which must be UTF-8 (the only client
    /// encoding we offer).
    pub fn str(&mut self) -> io::Result<String> {
        let rest = &self.b[self.at..];
        let end = rest
            .iter()
            .position(|&c| c == 0)
            .ok_or_else(|| bad("string without its terminator"))?;
        self.at += end + 1;
        String::from_utf8(rest[..end].to_vec())
            .map_err(|_| bad("string is not UTF-8"))
    }

    pub fn done(&self) -> bool {
        self.at == self.b.len()
    }
}

/// Messages to the client, gathered in a buffer that goes out at
/// ReadyForQuery (or a Flush), as PostgreSQL's server does.
#[derive(Default)]
pub struct Out {
    pub buf: Vec<u8>,
}

impl Out {
    /// Starts a message of type `t`; `end` fills in its length.
    pub fn begin(&mut self, t: u8) -> usize {
        self.buf.push(t);
        let at = self.buf.len();
        self.buf.extend_from_slice(&[0; 4]);
        at
    }

    pub fn end(&mut self, at: usize) {
        let n = (self.buf.len() - at) as u32;
        self.buf[at..at + 4].copy_from_slice(&n.to_be_bytes());
    }

    pub fn i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn str(&mut self, s: &str) {
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }

    /// A message with no body: ParseComplete, BindComplete and so on.
    pub fn empty(&mut self, t: u8) {
        let at = self.begin(t);
        self.end(at);
    }
}
