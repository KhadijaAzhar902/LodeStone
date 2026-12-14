//! Little-endian binary encoding for the write-ahead log and snapshots.

use std::io::{self, Read, Write};

/// A writer that keeps a CRC32 of everything written through it.
pub struct CrcWriter<W: Write> {
    inner: W,
    hasher: crc32fast::Hasher,
}

impl<W: Write> CrcWriter<W> {
    pub fn new(inner: W) -> Self {
        Self { inner, hasher: crc32fast::Hasher::new() }
    }

    /// Writes the checksum of everything so far (not itself checksummed) and returns the inner writer.
    pub fn finish(mut self) -> io::Result<W> {
        let crc = self.hasher.clone().finalize();
        self.inner.write_all(&crc.to_le_bytes())?;
        Ok(self.inner)
    }
}

impl<W: Write> Write for CrcWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// A reader that keeps a CRC32 of everything read through it.
pub struct CrcReader<R: Read> {
    inner: R,
    hasher: crc32fast::Hasher,
}

impl<R: Read> CrcReader<R> {
    pub fn new(inner: R) -> Self {
        Self { inner, hasher: crc32fast::Hasher::new() }
    }

    /// Reads the trailing checksum and compares it with what was read.
    pub fn verify(mut self) -> io::Result<bool> {
        let expected = self.hasher.clone().finalize();
        let mut buf = [0u8; 4];
        self.inner.read_exact(&mut buf)?;
        Ok(u32::from_le_bytes(buf) == expected)
    }
}

impl<R: Read> Read for CrcReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

pub fn put_u8(w: &mut impl Write, v: u8) -> io::Result<()> {
    w.write_all(&[v])
}

pub fn put_u32(w: &mut impl Write, v: u32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

pub fn put_u64(w: &mut impl Write, v: u64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

pub fn put_f32s(w: &mut impl Write, v: &[f32]) -> io::Result<()> {
    // Written in chunks so a large vector store does not need a second copy in memory.
    let mut buf = Vec::with_capacity(4096);
    for chunk in v.chunks(1024) {
        buf.clear();
        for x in chunk {
            buf.extend_from_slice(&x.to_le_bytes());
        }
        w.write_all(&buf)?;
    }
    Ok(())
}

pub fn put_bytes(w: &mut impl Write, v: &[u8]) -> io::Result<()> {
    put_u32(w, len_u32(v.len())?)?;
    w.write_all(v)
}

pub fn len_u32(n: usize) -> io::Result<u32> {
    u32::try_from(n)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "length does not fit in 32 bits"))
}

pub fn get_u8(r: &mut impl Read) -> io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

pub fn get_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

pub fn get_u64(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

pub fn get_f32s(r: &mut impl Read, n: usize, out: &mut Vec<f32>) -> io::Result<()> {
    out.reserve(n);
    let mut buf = vec![0u8; 4096];
    let mut left = n;
    while left > 0 {
        let take = left.min(1024);
        r.read_exact(&mut buf[..take * 4])?;
        out.extend(buf[..take * 4].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
        left -= take;
    }
    Ok(())
}

/// Reads a length-prefixed byte string, refusing lengths above `limit` (corrupt input).
pub fn get_bytes(r: &mut impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let n = get_u32(r)? as usize;
    if n > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("length {n} is larger than {limit}")));
    }
    let mut v = vec![0u8; n];
    r.read_exact(&mut v)?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_checksum() {
        let mut w = CrcWriter::new(Vec::new());
        put_u8(&mut w, 7).unwrap();
        put_u64(&mut w, u64::MAX - 1).unwrap();
        let floats: Vec<f32> = (0..3000).map(|i| i as f32 / 7.0).collect();
        put_f32s(&mut w, &floats).unwrap();
        put_bytes(&mut w, b"hello").unwrap();
        let bytes = w.finish().unwrap();

        let mut r = CrcReader::new(bytes.as_slice());
        assert_eq!(get_u8(&mut r).unwrap(), 7);
        assert_eq!(get_u64(&mut r).unwrap(), u64::MAX - 1);
        let mut back = Vec::new();
        get_f32s(&mut r, floats.len(), &mut back).unwrap();
        assert_eq!(back, floats);
        assert_eq!(get_bytes(&mut r, 100).unwrap(), b"hello");
        assert!(r.verify().unwrap());
    }

    #[test]
    fn detects_a_flipped_bit() {
        let mut w = CrcWriter::new(Vec::new());
        put_u64(&mut w, 42).unwrap();
        let mut bytes = w.finish().unwrap();
        bytes[3] ^= 0x10;
        let mut r = CrcReader::new(bytes.as_slice());
        get_u64(&mut r).unwrap();
        assert!(!r.verify().unwrap());
    }

    #[test]
    fn refuses_oversized_lengths() {
        let mut buf = Vec::new();
        put_u32(&mut buf, 1_000_000).unwrap();
        assert!(get_bytes(&mut buf.as_slice(), 1000).is_err());
    }
}
