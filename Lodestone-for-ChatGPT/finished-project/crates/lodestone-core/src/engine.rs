//! Durable collections on disk.
//!
//! ```text
//! <data dir>/collections/<name>/config.json   collection settings
//!                               snapshot.bin  full state up to some sequence number
//!                               wal.log       changes after that snapshot
//! ```
//!
//! A write takes the collection's write lock, appends to the log (and fsyncs it when configured
//! to), then applies the change in memory, so acknowledged writes are always in the log. On start
//! the snapshot is loaded and the log replayed. A snapshot is written under the read lock (searches
//! continue), then the log is cut down to the records the snapshot does not include.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Instant;

use crate::collection::{
    Collection, CollectionConfig, CollectionInfo, Hit, HybridSearchRequest, Point, SearchRequest,
    TextSearchRequest,
};
use crate::error::{Error, Result};
use crate::wal::{self, Op, Record, Wal};

/// When the log is flushed to stable storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fsync {
    /// Before every write is acknowledged: survives power loss.
    Always,
    /// Only when [`Engine::sync_all`] is called (the server does so on a timer). A crash of the
    /// process loses nothing; a power loss can lose the writes since the last sync.
    Periodic,
}

#[derive(Debug, Clone)]
pub struct EngineOptions {
    pub fsync: Fsync,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self { fsync: Fsync::Always }
    }
}

pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

struct State {
    coll: Collection,
    wal: Wal,
    seq: u64,
    snapshot_seq: u64,
}

/// One collection with its log. Cheap to clone through `Arc`.
pub struct Durable {
    name: String,
    dir: PathBuf,
    fsync: Fsync,
    state: RwLock<State>,
    /// Serialises snapshots and optimisation.
    maintenance: Mutex<()>,
}

/// Write result: the sequence number the change was logged under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteAck {
    pub seq: u64,
    pub affected: usize,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct DurableInfo {
    #[serde(flatten)]
    pub info: CollectionInfo,
    pub seq: u64,
    pub snapshot_seq: u64,
    pub wal_bytes: u64,
}

fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<fs::File>) -> std::io::Result<()>,
) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut w = BufWriter::new(fs::File::create(&tmp)?);
        write(&mut w)?;
        w.flush()?;
        w.get_ref().sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

impl Durable {
    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(|e| e.into_inner())
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn create(dir: PathBuf, name: &str, config: CollectionConfig, fsync: Fsync) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        write_atomic(&dir.join("config.json"), |w| Ok(serde_json::to_writer_pretty(w, &config)?))?;
        let (wal, _) = Wal::open(&dir.join("wal.log"))?;
        let state = State { coll: Collection::new(config), wal, seq: 0, snapshot_seq: 0 };
        Ok(Self { name: name.into(), dir, fsync, state: RwLock::new(state), maintenance: Mutex::new(()) })
    }

    fn load(dir: PathBuf, name: &str, fsync: Fsync) -> Result<Self> {
        let started = Instant::now();
        let corrupt = |reason: String| Error::Corrupt { path: dir.clone(), reason };
        let config: CollectionConfig = serde_json::from_slice(&fs::read(dir.join("config.json"))?)?;
        let snap_path = dir.join("snapshot.bin");
        let (mut coll, snapshot_seq) = if snap_path.exists() {
            let r = BufReader::new(fs::File::open(&snap_path)?);
            Collection::read_snapshot(r, config.clone()).map_err(|e| corrupt(format!("snapshot.bin: {e}")))?
        } else {
            (Collection::new(config), 0)
        };
        let (wal, records) = Wal::open(&dir.join("wal.log"))?;
        let mut seq = snapshot_seq;
        let mut replayed = 0;
        for rec in records {
            if rec.seq <= seq {
                continue; // already in the snapshot
            }
            if rec.seq != seq + 1 {
                return Err(corrupt(format!("log jumps from sequence {seq} to {}", rec.seq)));
            }
            apply(&mut coll, &rec.op);
            seq = rec.seq;
            replayed += 1;
        }
        tracing::info!(
            collection = name,
            points = coll.len(),
            snapshot_seq,
            replayed,
            ms = started.elapsed().as_millis() as u64,
            "collection loaded"
        );
        let state = State { coll, wal, seq, snapshot_seq };
        Ok(Self { name: name.into(), dir, fsync, state: RwLock::new(state), maintenance: Mutex::new(()) })
    }

    fn log(&self, st: &mut State, seq: u64, frame: &[u8]) -> Result<()> {
        st.wal.append(seq, frame)?;
        if self.fsync == Fsync::Always {
            st.wal.sync()?;
        }
        Ok(())
    }

    pub fn upsert(&self, points: Vec<Point>) -> Result<WriteAck> {
        let mut st = self.write();
        st.coll.check(&points)?;
        let seq = st.seq + 1;
        let frame = wal::encode_upsert(seq, &points)?;
        self.log(&mut st, seq, &frame)?;
        st.coll.apply_upsert(&points);
        st.seq = seq;
        Ok(WriteAck { seq, affected: points.len() })
    }

    pub fn delete(&self, ids: Vec<u64>) -> Result<WriteAck> {
        let mut st = self.write();
        let seq = st.seq + 1;
        let frame = wal::encode_delete(seq, &ids)?;
        self.log(&mut st, seq, &frame)?;
        let affected = st.coll.apply_delete(&ids);
        st.seq = seq;
        Ok(WriteAck { seq, affected })
    }

    pub fn get(&self, id: u64) -> Option<Point> {
        self.read().coll.get(id)
    }

    pub fn search(&self, req: &SearchRequest) -> Result<Vec<Hit>> {
        self.read().coll.search(req)
    }

    pub fn text_search(&self, req: &TextSearchRequest) -> Result<Vec<Hit>> {
        self.read().coll.text_search(req)
    }

    pub fn hybrid_search(&self, req: &HybridSearchRequest) -> Result<Vec<Hit>> {
        self.read().coll.hybrid_search(req)
    }

    pub fn config(&self) -> CollectionConfig {
        self.read().coll.config().clone()
    }

    pub fn info(&self) -> DurableInfo {
        let st = self.read();
        DurableInfo {
            info: st.coll.info(),
            seq: st.seq,
            snapshot_seq: st.snapshot_seq,
            wal_bytes: st.wal.len_bytes(),
        }
    }

    pub fn seq(&self) -> u64 {
        self.read().seq
    }

    pub fn wal_bytes(&self) -> u64 {
        self.read().wal.len_bytes()
    }

    pub fn sync(&self) -> Result<()> {
        self.write().wal.sync()
    }

    /// Writes a snapshot and drops the log records it covers.
    pub fn snapshot(&self) -> Result<u64> {
        let _guard = self.maintenance.lock().unwrap_or_else(|e| e.into_inner());
        self.snapshot_locked()
    }

    fn snapshot_locked(&self) -> Result<u64> {
        let started = Instant::now();
        let path = self.dir.join("snapshot.bin");
        let seq = {
            let st = self.read();
            if st.seq == st.snapshot_seq && path.exists() {
                return Ok(st.seq);
            }
            write_atomic(&path, |w| st.coll.write_snapshot(w, st.seq))?;
            st.seq
        };
        let mut st = self.write();
        st.wal.compact(seq)?;
        st.snapshot_seq = seq;
        tracing::info!(collection = %self.name, seq, ms = started.elapsed().as_millis() as u64, "snapshot written");
        Ok(seq)
    }

    /// Rebuilds the index without the old versions of updated and deleted points. Searches and
    /// writes continue while the new index is built; writes made meanwhile are replayed onto it.
    pub fn optimize(&self) -> Result<CollectionInfo> {
        let _guard = self.maintenance.lock().unwrap_or_else(|e| e.into_inner());
        let started = Instant::now();
        let (points, config, from_seq) = {
            let st = self.read();
            (st.coll.live_points(), st.coll.config().clone(), st.seq)
        };
        let mut fresh = Collection::new(config);
        for chunk in points.chunks(1024) {
            fresh.apply_upsert(chunk);
        }
        drop(points);
        let info = {
            let mut st = self.write();
            let (records, _, _) = wal::decode_frames(&st.wal.frames_after(from_seq, usize::MAX)?);
            for (rec, _) in &records {
                apply(&mut fresh, &rec.op);
            }
            st.coll = fresh;
            st.coll.info()
        };
        tracing::info!(collection = %self.name, points = info.points, ms = started.elapsed().as_millis() as u64, "optimized");
        self.snapshot_locked()?;
        Ok(info)
    }

    /// Raw log frames after `after`, for a follower. Fails with [`Error::Compacted`] when the
    /// follower is so far behind that a snapshot already replaced those records.
    pub fn frames_after(&self, after: u64, max_bytes: usize) -> Result<(Vec<u8>, u64)> {
        let st = self.read();
        if after < st.snapshot_seq {
            return Err(Error::Compacted { first: st.snapshot_seq + 1 });
        }
        Ok((st.wal.frames_after(after, max_bytes)?, st.seq))
    }

    /// The current state as snapshot bytes, for a follower that must start over.
    pub fn snapshot_bytes(&self) -> Result<Vec<u8>> {
        let st = self.read();
        let mut buf = Vec::new();
        st.coll.write_snapshot(&mut buf, st.seq)?;
        Ok(buf)
    }

    /// Applies frames from the leader. Records already applied are skipped; a gap is an error.
    pub fn apply_frames(&self, frames: &[u8]) -> Result<u64> {
        let (records, _, torn) = wal::decode_frames(frames);
        if torn {
            return Err(Error::Invalid("incomplete or corrupt log frames from the leader".into()));
        }
        let mut st = self.write();
        let mut pos = 0;
        for (rec, start) in &records {
            let end = records.iter().map(|(_, s)| *s).find(|s| s > start).unwrap_or(frames.len());
            pos = end;
            if rec.seq <= st.seq {
                continue;
            }
            if rec.seq != st.seq + 1 {
                return Err(Error::Invalid(format!(
                    "expected sequence {}, leader sent {}",
                    st.seq + 1,
                    rec.seq
                )));
            }
            if let Op::Upsert(points) = &rec.op {
                st.coll.check(points)?;
            }
            self.log(&mut st, rec.seq, &frames[*start..end])?;
            apply(&mut st.coll, &rec.op);
            st.seq = rec.seq;
        }
        debug_assert!(records.is_empty() || pos == frames.len());
        Ok(st.seq)
    }

    /// Replaces the whole collection with snapshot bytes from the leader.
    pub fn install_snapshot(&self, bytes: &[u8]) -> Result<u64> {
        let _guard = self.maintenance.lock().unwrap_or_else(|e| e.into_inner());
        let config = self.config();
        let (coll, seq) = Collection::read_snapshot(bytes, config)
            .map_err(|e| Error::Invalid(format!("snapshot from the leader: {e}")))?;
        let mut st = self.write();
        write_atomic(&self.dir.join("snapshot.bin"), |w| w.write_all(bytes))?;
        st.wal.compact(u64::MAX)?;
        st.coll = coll;
        st.seq = seq;
        st.snapshot_seq = seq;
        tracing::info!(collection = %self.name, seq, "installed snapshot from the leader");
        Ok(seq)
    }
}

fn apply(coll: &mut Collection, op: &Op) {
    match op {
        Op::Upsert(points) => coll.apply_upsert(points),
        Op::Delete(ids) => {
            coll.apply_delete(ids);
        }
    }
}

/// All collections under one data directory.
pub struct Engine {
    root: PathBuf,
    options: EngineOptions,
    collections: RwLock<BTreeMap<String, Arc<Durable>>>,
    /// Serialises creating and dropping collections.
    catalog: Mutex<()>,
}

impl Engine {
    pub fn open(data_dir: &Path, options: EngineOptions) -> Result<Self> {
        let root = data_dir.join("collections");
        fs::create_dir_all(&root)?;
        let mut collections = BTreeMap::new();
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if !entry.file_type()?.is_dir() {
                continue;
            }
            if name.contains(".dropped-") {
                fs::remove_dir_all(&path)?; // a drop that was interrupted
                continue;
            }
            if !valid_name(&name) || !path.join("config.json").exists() {
                tracing::warn!(path = %path.display(), "ignoring a directory that is not a collection");
                continue;
            }
            for leftover in ["snapshot.tmp", "wal.log.tmp", "config.tmp"] {
                let _ = fs::remove_file(path.join(leftover));
            }
            let d = Durable::load(path, &name, options.fsync)?;
            collections.insert(name, Arc::new(d));
        }
        Ok(Self { root, options, collections: RwLock::new(collections), catalog: Mutex::new(()) })
    }

    pub fn create(&self, name: &str, config: CollectionConfig) -> Result<Arc<Durable>> {
        if !valid_name(name) {
            return Err(Error::Invalid(
                "collection names are 1 to 64 characters: letters, digits, '_' and '-'".into(),
            ));
        }
        config.validate()?;
        let _guard = self.catalog.lock().unwrap_or_else(|e| e.into_inner());
        if self.collections.read().unwrap_or_else(|e| e.into_inner()).contains_key(name) {
            return Err(Error::CollectionExists(name.into()));
        }
        let d = Arc::new(Durable::create(self.root.join(name), name, config, self.options.fsync)?);
        self.collections.write().unwrap_or_else(|e| e.into_inner()).insert(name.into(), d.clone());
        Ok(d)
    }

    /// Deletes a collection and its files. Returns `false` if it did not exist.
    pub fn drop_collection(&self, name: &str) -> Result<bool> {
        let _guard = self.catalog.lock().unwrap_or_else(|e| e.into_inner());
        let Some(d) = self.collections.write().unwrap_or_else(|e| e.into_inner()).remove(name) else {
            return Ok(false);
        };
        // Wait for writers to finish and close the log before moving the directory.
        let st = d.write();
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let gone = self.root.join(format!("{name}.dropped-{nanos}"));
        drop(st);
        drop(d);
        fs::rename(self.root.join(name), &gone)?;
        fs::remove_dir_all(&gone)?;
        Ok(true)
    }

    pub fn get(&self, name: &str) -> Result<Arc<Durable>> {
        self.collections
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
            .ok_or_else(|| Error::NoSuchCollection(name.into()))
    }

    pub fn list(&self) -> Vec<Arc<Durable>> {
        self.collections.read().unwrap_or_else(|e| e.into_inner()).values().cloned().collect()
    }

    pub fn sync_all(&self) -> Result<()> {
        for c in self.list() {
            c.sync()?;
        }
        Ok(())
    }
}

/// Applies a decoded record to a collection; used by replication tests and tools.
pub fn apply_record(coll: &mut Collection, rec: &Record) {
    apply(coll, &rec.op);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::distance::Metric;
    use crate::hnsw::HnswParams;
    use serde_json::json;

    fn config() -> CollectionConfig {
        CollectionConfig {
            dim: 3,
            metric: Metric::L2,
            hnsw: HnswParams { m: 8, ef_construction: 40 },
            text_field: Some("text".into()),
        }
    }

    fn pts(range: std::ops::Range<u64>) -> Vec<Point> {
        range
            .map(|i| Point {
                id: i,
                vector: vec![i as f32, (i % 7) as f32, 1.0],
                payload: json!({"text": format!("item {i}")}).as_object().cloned(),
            })
            .collect()
    }

    fn top(d: &Durable, v: [f32; 3]) -> Vec<u64> {
        let r = SearchRequest { vector: v.to_vec(), k: 5, exact: true, ..Default::default() };
        d.search(&r).unwrap().iter().map(|h| h.id).collect()
    }

    #[test]
    fn writes_survive_restart_with_and_without_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        {
            let e = Engine::open(dir.path(), EngineOptions::default()).unwrap();
            let c = e.create("docs", config()).unwrap();
            assert_eq!(c.upsert(pts(0..50)).unwrap(), WriteAck { seq: 1, affected: 50 });
            c.snapshot().unwrap();
            c.upsert(pts(50..80)).unwrap();
            assert_eq!(c.delete(vec![3, 4, 999]).unwrap(), WriteAck { seq: 3, affected: 2 });
        }
        let e = Engine::open(dir.path(), EngineOptions::default()).unwrap();
        let c = e.get("docs").unwrap();
        let info = c.info();
        assert_eq!((info.info.points, info.seq, info.snapshot_seq), (78, 3, 1));
        assert!(c.get(3).is_none() && c.get(79).is_some());
        assert_eq!(top(&c, [60.0, 4.0, 1.0])[0], 60);
    }

    #[test]
    fn snapshot_compacts_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let e = Engine::open(dir.path(), EngineOptions { fsync: Fsync::Periodic }).unwrap();
        let c = e.create("a", config()).unwrap();
        for i in 0..10 {
            c.upsert(pts(i * 10..i * 10 + 10)).unwrap();
        }
        let before = c.wal_bytes();
        assert_eq!(c.snapshot().unwrap(), 10);
        assert_eq!(c.wal_bytes(), 0);
        assert!(before > 0);
        assert!(matches!(c.frames_after(5, 1 << 20), Err(Error::Compacted { first: 11 })));
        c.upsert(pts(100..101)).unwrap();
        assert_eq!(c.frames_after(10, 1 << 20).unwrap().1, 11);
        e.sync_all().unwrap();
    }

    #[test]
    fn optimize_drops_old_versions_and_keeps_results() {
        let dir = tempfile::tempdir().unwrap();
        let e = Engine::open(dir.path(), EngineOptions::default()).unwrap();
        let c = e.create("a", config()).unwrap();
        c.upsert(pts(0..100)).unwrap();
        c.upsert(pts(0..50)).unwrap(); // update half
        c.delete((90..100).collect()).unwrap();
        assert_eq!(c.info().info.deleted, 60);
        let before = top(&c, [20.0, 6.0, 1.0]);
        let info = c.optimize().unwrap();
        assert_eq!((info.points, info.deleted), (90, 0));
        assert_eq!(top(&c, [20.0, 6.0, 1.0]), before);
        drop(c);
        drop(e);
        let e = Engine::open(dir.path(), EngineOptions::default()).unwrap();
        assert_eq!(e.get("a").unwrap().info().info.points, 90);
    }

    #[test]
    fn follower_catches_up_from_frames_and_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let leader = Engine::open(&dir.path().join("leader"), EngineOptions::default()).unwrap();
        let follower = Engine::open(&dir.path().join("follower"), EngineOptions::default()).unwrap();
        let l = leader.create("a", config()).unwrap();
        let f = follower.create("a", config()).unwrap();
        l.upsert(pts(0..20)).unwrap();
        l.delete(vec![1]).unwrap();
        let (frames, leader_seq) = l.frames_after(f.seq(), 1 << 20).unwrap();
        assert_eq!(f.apply_frames(&frames).unwrap(), leader_seq);
        assert_eq!(f.apply_frames(&frames).unwrap(), leader_seq, "applying twice is harmless");
        assert_eq!(f.info().info, l.info().info);

        // The leader snapshots past what the follower has: the follower must take a snapshot.
        l.upsert(pts(20..30)).unwrap();
        l.snapshot().unwrap();
        l.upsert(pts(30..35)).unwrap();
        assert!(matches!(l.frames_after(f.seq(), 1 << 20), Err(Error::Compacted { .. })));
        f.install_snapshot(&l.snapshot_bytes().unwrap()).unwrap();
        assert_eq!(f.seq(), l.seq());
        assert_eq!(top(&f, [31.0, 3.0, 1.0]), top(&l, [31.0, 3.0, 1.0]));

        // A gap is refused.
        let (later, _) = {
            l.upsert(pts(35..36)).unwrap();
            l.upsert(pts(36..37)).unwrap();
            l.frames_after(l.seq() - 1, 1 << 20).unwrap()
        };
        assert!(f.apply_frames(&later).is_err());

        drop(f);
        drop(follower);
        let follower = Engine::open(&dir.path().join("follower"), EngineOptions::default()).unwrap();
        assert_eq!(follower.get("a").unwrap().info().info.points, 34);
    }

    #[test]
    fn catalog_rules() {
        let dir = tempfile::tempdir().unwrap();
        let e = Engine::open(dir.path(), EngineOptions::default()).unwrap();
        assert!(e.create("bad name", config()).is_err());
        assert!(e.create(&"x".repeat(65), config()).is_err());
        let mut bad = config();
        bad.dim = 0;
        assert!(e.create("a", bad).is_err());
        e.create("a", config()).unwrap();
        assert!(matches!(e.create("a", config()), Err(Error::CollectionExists(_))));
        assert!(matches!(e.get("b"), Err(Error::NoSuchCollection(_))));
        assert!(e.drop_collection("a").unwrap());
        assert!(!e.drop_collection("a").unwrap());
        assert!(!dir.path().join("collections/a").exists());
        e.create("a", config()).unwrap(); // the name can be reused
        assert_eq!(e.list().len(), 1);
    }

    #[test]
    fn failed_batch_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let e = Engine::open(dir.path(), EngineOptions::default()).unwrap();
        let c = e.create("a", config()).unwrap();
        let mut batch = pts(0..5);
        batch[3].vector = vec![1.0];
        assert!(c.upsert(batch).is_err());
        assert_eq!((c.seq(), c.info().info.points, c.wal_bytes()), (0, 0, 0));
    }
}
