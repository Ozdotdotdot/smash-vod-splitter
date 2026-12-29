use std::io::{self, BufRead, BufReader, Read};

/// Reads raw video frames wrapped in a Matroska stream emitted by FFmpeg so every
/// frame carries its exact presentation timestamp without stderr log scraping.
pub struct MatroskaReader<R: Read> {
    r: BufReader<R>,
    cluster_ms: i64,
}

const ID_SEGMENT: u64 = 0x1853_8067;
const ID_CLUSTER: u64 = 0x1F43_B675;
const ID_BLOCK_GROUP: u64 = 0xA0;
const ID_TIMESTAMP: u64 = 0xE7;
const ID_SIMPLE_BLOCK: u64 = 0xA3;
const ID_BLOCK: u64 = 0xA1;

impl<R: Read> MatroskaReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            r: BufReader::with_capacity(1 << 20, reader),
            cluster_ms: 0,
        }
    }

    pub fn into_inner(self) -> BufReader<R> {
        self.r
    }

    fn read_byte(&mut self) -> io::Result<Option<u8>> {
        let mut b = [0u8; 1];
        match self.r.read(&mut b)? {
            0 => Ok(None),
            _ => Ok(Some(b[0])),
        }
    }

    fn read_byte_exact(&mut self) -> io::Result<u8> {
        let mut b = [0u8; 1];
        self.r.read_exact(&mut b)?;
        Ok(b[0])
    }

    /// Reads an EBML VINT (1..=8 bytes). Returns Ok(None) on clean EOF before the first byte.
    fn vint(&mut self, keep_marker: bool) -> io::Result<Option<(u64, bool)>> {
        let Some(first) = self.read_byte()? else {
            return Ok(None);
        };
        let mut n = 1usize;
        let mut mask = 0x80u8;
        while n <= 8 && (first & mask) == 0 {
            mask >>= 1;
            n += 1;
        }
        if n > 8 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "damaged Matroska stream (invalid VINT)",
            ));
        }
        let mut v = if keep_marker {
            u64::from(first)
        } else {
            u64::from(first & !mask)
        };
        let mut all_ones = (first & !mask) == (mask - 1);
        for _ in 1..n {
            let b = self.read_byte_exact()?;
            v = (v << 8) | u64::from(b);
            all_ones = all_ones && b == 0xFF;
        }
        Ok(Some((v, all_ones)))
    }

    fn skip_exact(&mut self, mut n: u64) -> io::Result<()> {
        while n > 0 {
            let buf = self.r.fill_buf()?;
            if buf.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "unexpected EOF skipping Matroska element",
                ));
            }
            let take = (buf.len() as u64).min(n) as usize;
            self.r.consume(take);
            n -= take as u64;
        }
        Ok(())
    }

    /// Reads the next raw video frame into `buf` and returns `Ok(Some(pts_seconds))`.
    /// Returns `Ok(None)` on clean EOF.
    pub fn next_frame(&mut self, buf: &mut [u8]) -> io::Result<Option<f64>> {
        loop {
            let Some((id, _)) = self.vint(true)? else {
                return Ok(None);
            };
            let Some((size, unknown)) = self.vint(false)? else {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "unexpected EOF reading Matroska size",
                ));
            };
            match id {
                ID_SEGMENT | ID_CLUSTER | ID_BLOCK_GROUP => continue,
                ID_TIMESTAMP => {
                    let mut ts = 0i64;
                    for _ in 0..size {
                        let b = self.read_byte_exact()?;
                        ts = (ts << 8) | i64::from(b);
                    }
                    self.cluster_ms = ts;
                }
                ID_SIMPLE_BLOCK | ID_BLOCK => {
                    let want = (buf.len() + 4) as u64;
                    if size != want {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("frame block has {size} bytes, expected {want}"),
                        ));
                    }
                    let mut head = [0u8; 4];
                    self.r.read_exact(&mut head)?;
                    self.r.read_exact(buf)?;
                    let rel = i16::from_be_bytes([head[1], head[2]]) as i64;
                    return Ok(Some((self.cluster_ms + rel) as f64 / 1000.0));
                }
                _ => {
                    if unknown {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "damaged Matroska stream (unknown size on skipped element)",
                        ));
                    }
                    self.skip_exact(size)?;
                }
            }
        }
    }
}
