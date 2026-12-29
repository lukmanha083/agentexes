//! The Edge Data Model (contract C3 §2) written into and read from a
//! buffer, one item after the other, in the deterministic encoding.

/// Writes items into a buffer. What does not fit is not written, and
/// [`Writer::done`] then says so.
pub struct Writer<'a> {
    buf: &'a mut [u8],
    len: usize,
    full: bool,
}

impl<'a> Writer<'a> {
    /// A writer at the start of `buf`.
    pub fn new(buf: &'a mut [u8]) -> Writer<'a> {
        Writer {
            buf,
            len: 0,
            full: false,
        }
    }

    fn put(&mut self, bytes: &[u8]) {
        match self.buf.get_mut(self.len..self.len + bytes.len()) {
            Some(room) => {
                room.copy_from_slice(bytes);
                self.len += bytes.len();
            }
            None => self.full = true,
        }
    }

    fn head(&mut self, major: u8, n: u64) {
        let m = major << 5;
        match n {
            0..=23 => self.put(&[m | n as u8]),
            24..=0xff => self.put(&[m | 24, n as u8]),
            0x100..=0xffff => {
                self.put(&[m | 25]);
                self.put(&(n as u16).to_be_bytes());
            }
            0x1_0000..=0xffff_ffff => {
                self.put(&[m | 26]);
                self.put(&(n as u32).to_be_bytes());
            }
            _ => {
                self.put(&[m | 27]);
                self.put(&n.to_be_bytes());
            }
        }
    }

    /// The head of an array of `len` items, which follow.
    pub fn array(&mut self, len: usize) -> &mut Self {
        self.head(4, len as u64);
        self
    }

    /// The head of a map of `len` entries: their keys and values follow, the
    /// keys in the order of their encoded bytes.
    pub fn map(&mut self, len: usize) -> &mut Self {
        self.head(5, len as u64);
        self
    }

    /// An integer that is not negative.
    pub fn uint(&mut self, n: u64) -> &mut Self {
        self.head(0, n);
        self
    }

    /// An integer.
    pub fn int(&mut self, n: i64) -> &mut Self {
        match n {
            0.. => self.head(0, n as u64),
            _ => self.head(1, !(n as u64)),
        }
        self
    }

    /// A bool.
    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.put(&[0xf4 + u8::from(value)]);
        self
    }

    /// Null.
    pub fn null(&mut self) -> &mut Self {
        self.put(&[0xf6]);
        self
    }

    /// Bytes.
    pub fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.head(2, bytes.len() as u64);
        self.put(bytes);
        self
    }

    /// A text.
    pub fn text(&mut self, text: &str) -> &mut Self {
        self.head(3, text.len() as u64);
        self.put(text.as_bytes());
        self
    }

    /// An item that is already encoded.
    pub fn raw(&mut self, item: &[u8]) -> &mut Self {
        self.put(item);
        self
    }

    /// How many bytes were written.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether nothing was written.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Forgets what was written after the first `len` bytes.
    pub fn truncate(&mut self, len: usize) {
        self.len = self.len.min(len);
        self.full = false;
    }

    /// The length of what was written, or `None` if it did not all fit.
    pub fn done(&self) -> Option<usize> {
        (!self.full).then_some(self.len)
    }
}

/// Reads items from bytes. A read of an item that is not there, or is of
/// another type, gives `None` and reads nothing.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    /// A reader at the start of `bytes`.
    pub fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader { bytes }
    }

    /// What is not read yet.
    pub fn rest(&self) -> &'a [u8] {
        self.bytes
    }

    /// The major type and the argument of the next item, and the length of
    /// its head.
    fn head(&self) -> Option<(u8, u64, usize)> {
        let first = *self.bytes.first()?;
        let width = match first & 0x1f {
            info @ 0..=23 => return Some((first >> 5, u64::from(info), 1)),
            24 => 1,
            25 => 2,
            26 => 4,
            27 => 8,
            _ => return None,
        };
        let mut n = 0u64;
        for byte in self.bytes.get(1..1 + width)? {
            n = n << 8 | u64::from(*byte);
        }
        Some((first >> 5, n, 1 + width))
    }

    fn take(&mut self, major: u8) -> Option<u64> {
        let (found, n, len) = self.head()?;
        (found == major).then(|| {
            self.bytes = &self.bytes[len..];
            n
        })
    }

    /// The length of the array that starts here; its items follow.
    pub fn array(&mut self) -> Option<usize> {
        self.take(4).and_then(|n| usize::try_from(n).ok())
    }

    /// An integer that is not negative.
    pub fn uint(&mut self) -> Option<u64> {
        self.take(0)
    }

    /// An integer.
    pub fn int(&mut self) -> Option<i64> {
        match self.head()? {
            (0, n, _) => i64::try_from(n).ok().inspect(|_| {
                self.take(0);
            }),
            (1, n, _) => i64::try_from(n).ok().map(|n| {
                self.take(1);
                -1 - n
            }),
            _ => None,
        }
    }

    /// A bool.
    pub fn bool(&mut self) -> Option<bool> {
        let value = match *self.bytes.first()? {
            0xf4 => false,
            0xf5 => true,
            _ => return None,
        };
        self.bytes = &self.bytes[1..];
        Some(value)
    }

    /// Whether a null is next, which is then read.
    pub fn null(&mut self) -> bool {
        let null = self.bytes.first() == Some(&0xf6);
        if null {
            self.bytes = &self.bytes[1..];
        }
        null
    }

    fn string(&mut self, major: u8) -> Option<&'a [u8]> {
        let (found, n, len) = self.head()?;
        let end = len.checked_add(usize::try_from(n).ok()?)?;
        let string = self.bytes.get(len..end).filter(|_| found == major)?;
        self.bytes = &self.bytes[end..];
        Some(string)
    }

    /// Bytes.
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        self.string(2)
    }

    /// A text.
    pub fn text(&mut self) -> Option<&'a str> {
        let mut ahead = *self;
        let text = core::str::from_utf8(ahead.string(3)?).ok()?;
        *self = ahead;
        Some(text)
    }

    /// Reads over one item, whatever it is, and gives its bytes.
    pub fn skip(&mut self) -> Option<&'a [u8]> {
        let start = self.bytes;
        let mut ahead = *self;
        // Items still to read over: those of arrays and maps count too.
        let mut items = 1u64;
        while items > 0 {
            items -= 1;
            let (major, n, len) = ahead.head()?;
            let size = match major {
                2 | 3 => len.checked_add(usize::try_from(n).ok()?)?,
                _ => len,
            };
            ahead.bytes = ahead.bytes.get(size..)?;
            items = match major {
                4 => items.checked_add(n)?,
                5 => items.checked_add(n.checked_mul(2)?)?,
                _ => items,
            };
        }
        *self = ahead;
        Some(&start[..start.len() - ahead.bytes.len()])
    }
}
