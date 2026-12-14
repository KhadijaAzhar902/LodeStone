//! Write-ahead log.
//!
//! Every change is appended as a frame before it is applied in memory:
//!
//! ```text
//! frame  = len: u32 | crc32(body): u32 | body
//! body   = op: u8 | seq: u64 | data
//! upsert = count: u32 | (id: u64 | dim: u32 | dim × f32 | payload_len: u32 | payload JSON)*
//! delete = count: u32 | id: u64*
//! ```
//!
//! On open the log is read up to the first frame that is short or fails its checksum, which is
//! what a crash in the middle of a write leaves behind, and the file is cut there.

use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::codec;
use crate::collection::Point;
use crate::error::{Error, Result};

const OP_UPSERT: u8 = 1;
const OP_DELETE: u8 = 2;
const MAX_FRAME: usize = 256 << 20;

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Upsert(Vec<Point>),
    Delete(Vec<u64>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub seq: u64,
    pub op: Op,
}

fn frame(body: Vec<u8>) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len() + 8);
    codec::put_u32(&mut out, codec::len_u32(body.len())?)?;
    codec::put_u32(&mut out, crc32fast::hash(&body))?;
    out.extend_from_slice(&body);
    Ok(out)
}

pub fn encode_upsert(seq: u64, points: &[Point]) -> io::Result<Vec<u8>> {
    let mut b = Vec::new();
    codec::put_u8(&mut b, OP_UPSERT)?;
    codec::put_u64(&mut b, seq)?;
    codec::put_u32(&mut b, codec::len_u32(points.len())?)?;
    for p in points {
        codec::put_u64(&mut b, p.id)?;
        codec::put_u32(&mut b, codec::len_u32(p.vector.len())?)?;
        codec::put_f32s(&mut b, &p.vector)?;
        match &p.payload {
            Some(payload) => codec::put_bytes(&mut b, &serde_json::to_vec(payload)?)?,
            None => codec::put_u32(&mut b, 0)?,
        }
    }
    frame(b)
}

pub fn encode_delete(seq: u64, ids: &[u64]) -> io::Result<Vec<u8>> {
    let mut b = Vec::new();
    codec::put_u8(&mut b, OP_DELETE)?;
    codec::put_u64(&mut b, seq)?;
    codec::put_u32(&mut b, codec::len_u32(ids.len())?)?;
    for id in ids {
        codec::put_u64(&mut b, *id)?;
    }
    frame(b)
}

fn decode_body(mut b: &[u8]) -> io::Result<Record> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let op = codec::get_u8(&mut b)?;
    let seq = codec::get_u64(&mut b)?;
    let count = codec::get_u32(&mut b)? as usize;
    let op = match op {
        OP_UPSERT => {
            let mut points = Vec::with_capacity(count.min(1 << 16));
            for _ in 0..count {
                let id = codec::get_u64(&mut b)?;
                let dim = codec::get_u32(&mut b)? as usize;
                if dim * 4 > b.len() {
                    return Err(bad("vector longer than the record"));
                }
                let mut vector = Vec::new();
                codec::get_f32s(&mut b, dim, &mut vector)?;
                let payload = codec::get_bytes(&mut b, MAX_FRAME)?;
                let payload = if payload.is_empty() { None } else { Some(serde_json::from_slice(&payload)?) };
                points.push(Point { id, vector, payload });
            }
            Op::Upsert(points)
        }
        OP_DELETE => {
            let mut ids = Vec::with_capacity(count.min(1 << 16));
            for _ in 0..count {
                ids.push(codec::get_u64(&mut b)?);
            }
            Op::Delete(ids)
        }
        other => return Err(bad(&format!("unknown operation {other}"))),
    };
    if !b.is_empty() {
        return Err(bad("trailing bytes in record"));
    }
    Ok(Record { seq, op })
}

/// Splits a byte buffer into records. Returns the records, the length of the valid prefix, and
/// whether something invalid followed it.
pub fn decode_frames(buf: &[u8]) -> (Vec<(Record, usize)>, usize, bool) {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        if buf.len() - pos < 8 {
            return (out, pos, true);
        }
        let len = u32::from_le_bytes(buf[pos..pos + 4].try_into().expect("4 bytes")) as usize;
        let crc = u32::from_le_bytes(buf[pos + 4..pos + 8].try_into().expect("4 bytes"));
        if len > MAX_FRAME || buf.len() - pos - 8 < len {
            return (out, pos, true);
        }
        let body = &buf[pos + 8..pos + 8 + len];
        if crc32fast::hash(body) != crc {
            return (out, pos, true);
        }
        match decode_body(body) {
            Ok(rec) => out.push((rec, pos)),
            Err(_) => return (out, pos, true),
        }
        pos += 8 + len;
    }
    (out, pos, false)
}

/// The log file of one collection, with an in-memory index from sequence number to file offset.
#[derive(Debug)]
pub struct Wal {
    path: PathBuf,
    file: File,
    len: u64,
    index: Vec<(u64, u64)>,
    unsynced: bool,
}

impl Wal {
    /// Opens (or creates) the log and returns the records it holds, cutting off a torn tail.
    pub fn open(path: &Path) -> Result<(Self, Vec<Record>)> {
        // Not opened in append mode: Windows refuses to truncate a file opened that way.
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        let mut buf = Vec::new();
        BufReader::new(&mut file).read_to_end(&mut buf)?;
        let (records, valid, torn) = decode_frames(&buf);
        if torn {
            tracing::warn!(
                path = %path.display(),
                kept = valid,
                dropped = buf.len() - valid,
                "write-ahead log ends with an incomplete or corrupt record; cutting it off"
            );
            file.set_len(valid as u64)?;
            file.sync_data()?;
        }
        let mut last = 0;
        for (r, _) in &records {
            if r.seq <= last {
                return Err(Error::Corrupt {
                    path: path.into(),
                    reason: "sequence numbers out of order".into(),
                });
            }
            last = r.seq;
        }
        let index = records.iter().map(|(r, off)| (r.seq, *off as u64)).collect();
        file.seek(SeekFrom::End(0))?;
        let wal = Self { path: path.into(), file, len: valid as u64, index, unsynced: false };
        Ok((wal, records.into_iter().map(|(r, _)| r).collect()))
    }

    pub fn len_bytes(&self) -> u64 {
        self.len
    }

    pub fn first_seq(&self) -> Option<u64> {
        self.index.first().map(|(s, _)| *s)
    }

    pub fn last_seq(&self) -> Option<u64> {
        self.index.last().map(|(s, _)| *s)
    }

    /// Appends an encoded frame for `seq`. The data reaches the operating system at once (it
    /// survives a crash of the process); call [`Wal::sync`] to survive a power loss.
    pub fn append(&mut self, seq: u64, frame: &[u8]) -> Result<()> {
        if self.last_seq().is_some_and(|last| seq <= last) {
            return Err(Error::Invalid(format!("sequence {seq} is not after the last one in the log")));
        }
        self.file.write_all(frame)?;
        self.index.push((seq, self.len));
        self.len += frame.len() as u64;
        self.unsynced = true;
        Ok(())
    }

    pub fn sync(&mut self) -> Result<()> {
        if self.unsynced {
            self.file.sync_data()?;
            self.unsynced = false;
        }
        Ok(())
    }

    /// Raw frames of every record after `after`, up to about `max_bytes` (at least one frame).
    pub fn frames_after(&self, after: u64, max_bytes: usize) -> Result<Vec<u8>> {
        let start = self.index.partition_point(|(s, _)| *s <= after);
        if start == self.index.len() {
            return Ok(Vec::new());
        }
        let from = self.index[start].1;
        let mut to = self.len;
        // Stop at the first frame boundary past max_bytes.
        if let Some((_, off)) = self.index[start + 1..].iter().find(|(_, off)| off - from > max_bytes as u64)
        {
            to = *off;
        }
        let mut f = File::open(&self.path)?;
        f.seek(SeekFrom::Start(from))?;
        let mut buf = vec![0u8; (to - from) as usize];
        f.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Replaces the log with only the records after `after` (called once a snapshot holds the rest).
    pub fn compact(&mut self, after: u64) -> Result<()> {
        let keep = self.frames_after(after, usize::MAX)?;
        let tmp = self.path.with_extension("log.tmp");
        {
            let mut f = File::create(&tmp)?;
            f.write_all(&keep)?;
            f.sync_all()?;
        }
        // Windows cannot replace a file that is open here: swap the handle for the new file's.
        let placeholder = File::open(&tmp)?;
        drop(std::mem::replace(&mut self.file, placeholder));
        std::fs::rename(&tmp, &self.path)?;
        let (fresh, records) = Wal::open(&self.path)?;
        debug_assert!(records.iter().all(|r| r.seq > after));
        *self = fresh;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn points(ids: &[u64]) -> Vec<Point> {
        ids.iter()
            .map(|id| Point {
                id: *id,
                vector: vec![*id as f32, 0.5],
                payload: json!({"n": id}).as_object().cloned(),
            })
            .collect()
    }

    fn write(wal: &mut Wal, seq: u64, frame: Vec<u8>) {
        wal.append(seq, &frame).unwrap();
    }

    #[test]
    fn records_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wal.log");
        let (mut wal, recs) = Wal::open(&path).unwrap();
        assert!(recs.is_empty());
        write(&mut wal, 1, encode_upsert(1, &points(&[1, 2])).unwrap());
        write(&mut wal, 2, encode_delete(2, &[1]).unwrap());
        wal.sync().unwrap();
        drop(wal);
        let (wal, recs) = Wal::open(&path).unwrap();
        assert_eq!(
            recs,
            vec![
                Record { seq: 1, op: Op::Upsert(points(&[1, 2])) },
                Record { seq: 2, op: Op::Delete(vec![1]) },
            ]
        );
        assert_eq!((wal.first_seq(), wal.last_seq()), (Some(1), Some(2)));
    }

    #[test]
    fn torn_tail_is_cut_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wal.log");
        let (mut wal, _) = Wal::open(&path).unwrap();
        write(&mut wal, 1, encode_upsert(1, &points(&[1])).unwrap());
        let good_len = wal.len_bytes();
        let second = encode_upsert(2, &points(&[2])).unwrap();
        wal.file.write_all(&second[..second.len() - 3]).unwrap(); // crash mid-write
        drop(wal);
        let (mut wal, recs) = Wal::open(&path).unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), good_len);
        write(&mut wal, 2, second); // the log is usable again
        drop(wal);
        assert_eq!(Wal::open(&path).unwrap().1.len(), 2);
    }

    #[test]
    fn corrupt_record_ends_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wal.log");
        let (mut wal, _) = Wal::open(&path).unwrap();
        write(&mut wal, 1, encode_delete(1, &[5]).unwrap());
        write(&mut wal, 2, encode_delete(2, &[6]).unwrap());
        drop(wal);
        let mut bytes = std::fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(Wal::open(&path).unwrap().1, vec![Record { seq: 1, op: Op::Delete(vec![5]) }]);
    }

    #[test]
    fn frames_after_and_compact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wal.log");
        let (mut wal, _) = Wal::open(&path).unwrap();
        for seq in 1..=5 {
            write(&mut wal, seq, encode_delete(seq, &[seq]).unwrap());
        }
        let (recs, _, torn) = decode_frames(&wal.frames_after(3, usize::MAX).unwrap());
        assert!(!torn);
        assert_eq!(recs.iter().map(|(r, _)| r.seq).collect::<Vec<_>>(), [4, 5]);
        let one = decode_frames(&wal.frames_after(0, 1).unwrap()).0;
        assert_eq!(one.len(), 1, "max_bytes still returns one frame");
        assert!(wal.frames_after(5, 100).unwrap().is_empty());
        assert!(wal.append(5, &encode_delete(5, &[1]).unwrap()).is_err());

        wal.compact(3).unwrap();
        assert_eq!((wal.first_seq(), wal.last_seq()), (Some(4), Some(5)));
        write(&mut wal, 6, encode_delete(6, &[6]).unwrap());
        drop(wal);
        let seqs: Vec<u64> = Wal::open(&path).unwrap().1.iter().map(|r| r.seq).collect();
        assert_eq!(seqs, [4, 5, 6]);
    }
}
