//! The staged batches of the runtime: one per [`StageKey`], in memory only,
//! never saved, so nothing survives a restart. The store wraps the pure
//! [`Batch`] and adds what a batch cannot check by itself: a generation that
//! is never reused, so an answer for a gone batch cannot hit a new one.
//!
//! Applying goes through [`apply`]; this file holds no write API.

use std::path::PathBuf;
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    path::Path,
};

use super::{
    apply::{self, ApplyResult, Disk, WriteOps},
    staged::StagedView,
};
use crate::core::ai::{
    chat::review::{Badge, BatchReview, ReviewDoc},
    orchestra::{RunId, WorkerKey},
    tools::{
        paths::SecretRoots,
        stage::{Batch, BatchId, Outcome, StageError, StageKey, State},
    },
};
use crate::core::layout::PaneId;

/// The generation counter ran out: no new batch can be made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Exhausted;

/// Why [`Stages::stage_with`] did not stage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StageFailed<E = StageError> {
    Exhausted,
    Batch(E),
}

/// The disk read of a path could not be made or is not allowed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Unreadable;

/// What the file `real` holds now, for staging: `None` when the name is free.
/// The same checked read the apply preflight makes, so staging and apply judge
/// a path alike. It reads and never writes.
pub fn disk_bytes(roots: &SecretRoots, real: &Path) -> Result<Option<Vec<u8>>, Unreadable> {
    Disk::new(roots).probe(real).map_err(|_| Unreadable)
}

/// The live batches, by key.
#[derive(Debug, Default)]
pub struct Stages {
    /// The real paths the model's applied batches wrote, by writer: what a
    /// command must not run unasked after.
    edited: HashMap<StageKey, HashSet<PathBuf>>,
    batches: HashMap<StageKey, Batch>,
    /// The generation of the next batch. One counter for every key: it only
    /// grows, so a generation is never handed out twice.
    next: u64,
    /// The worker label a sealed batch was headed with, by key and the
    /// generation it belongs to: an orphan review shows it again.
    labels: HashMap<StageKey, (u64, WorkerLabel)>,
    /// The keys whose last closed batch was applied whole (W6: a worker's
    /// command runs only then). A discard or a partial apply clears it.
    applied: HashSet<StageKey>,
}

/// The ask label, worker and receipt line a worker's review is headed with.
pub type WorkerLabel = (String, WorkerKey, Option<String>);

impl Stages {
    /// The batch of `key` open for staging, or a new one when the key has none.
    /// A proposed batch is returned as it is: the batch itself refuses staging.
    pub fn stage(&mut self, key: StageKey) -> Result<&mut Batch, Exhausted> {
        self.open(key).map(|(batch, _)| batch)
    }

    /// Runs `staging` on the batch of `key`. When it fails and this call made
    /// the batch, the empty batch is removed again; a batch that was already
    /// there stays as it was.
    pub fn stage_with<T, E>(
        &mut self,
        key: StageKey,
        staging: impl FnOnce(&mut Batch) -> Result<T, E>,
    ) -> Result<T, StageFailed<E>> {
        let (batch, created) = self.open(key).map_err(|_| StageFailed::Exhausted)?;
        let result = staging(batch);
        if result.is_err() && created {
            self.batches.remove(&key);
        }
        result.map_err(StageFailed::Batch)
    }

    /// The batch of `key` and whether this call made it.
    fn open(&mut self, key: StageKey) -> Result<(&mut Batch, bool), Exhausted> {
        match self.batches.entry(key) {
            Entry::Occupied(slot) => Ok((slot.into_mut(), false)),
            Entry::Vacant(slot) => {
                let generation = self.next;
                self.next = generation.checked_add(1).ok_or(Exhausted)?;
                Ok((slot.insert(Batch::new(BatchId { key, generation })), true))
            }
        }
    }

    /// What each pane with a batch shows: the entries all its keys hold, an
    /// orphan when `live` says no turn of the pane runs. An empty batch shows
    /// nothing.
    pub fn badges(&self, live: impl Fn(PaneId) -> bool) -> HashMap<PaneId, Badge> {
        let mut held: HashMap<PaneId, (usize, bool)> = HashMap::new();
        for (key, batch) in &self.batches {
            let pane = key.pane();
            let n = batch.entries().len();
            if n > 0 {
                let slot = held.entry(pane).or_default();
                slot.0 += n;
                slot.1 |= batch.orphan(live(pane)).is_some();
            }
        }
        (held.into_iter())
            .map(|(pane, (n, orphan))| {
                let badge = if orphan {
                    Badge::Orphan(n)
                } else {
                    Badge::Staged(n)
                };
                (pane, badge)
            })
            .collect()
    }

    pub fn batch(&self, key: StageKey) -> Option<&Batch> {
        self.batches.get(&key)
    }

    /// A snapshot of what `key` has staged, for the read tools. Empty when the
    /// key has no batch.
    pub fn view(&self, key: StageKey) -> StagedView {
        self.batches
            .get(&key)
            .map_or_else(StagedView::default, StagedView::from_batch)
    }

    /// Closes staging for the batch `id` and hands it to the user, again if
    /// its earlier ask is gone. A stale id, from a gone batch of the same
    /// key, is refused.
    pub fn seal(&mut self, id: BatchId) -> Result<BatchId, StageError> {
        self.current(id)?.ask()
    }

    /// Remembers the head of the review of the sealed batch `id`, for the
    /// review of its orphan. A stale id is ignored.
    pub fn label(&mut self, id: BatchId, label: WorkerLabel) {
        if self.current(id).is_ok() {
            self.labels.insert(id.key, (id.generation, label));
        }
    }

    /// Remembers the head of the review of the batch `key` holds now, while a
    /// worker stages it: a batch the worker never proposes is never sealed,
    /// and its orphan review is still headed by the worker. It carries no
    /// receipt: no review covered a batch that was not sealed. Staging is
    /// refused once the batch is sealed, so this never replaces the head a
    /// seal gave. Kept by the batch's generation, so it never heads a later
    /// batch of the key. A key with no batch is ignored.
    pub fn label_staging(&mut self, key: StageKey, label: WorkerLabel) {
        if let Some(batch) = self.batches.get(&key) {
            self.labels.insert(key, (batch.id().generation, label));
        }
    }

    /// The ask for the batch `id` is over without an answer (see
    /// [`Batch::ask_gone`]). A stale id is ignored.
    pub fn ask_gone(&mut self, id: BatchId) {
        if let Ok(batch) = self.current(id) {
            batch.ask_gone();
        }
    }

    /// The orphan of `key` for the user (see [`Batch::review_orphan`]): a
    /// batch the turn never proposed is sealed now, a proposed one is shown
    /// as it is. A live turn, an empty batch or no batch is an error.
    fn review(
        &mut self,
        key: StageKey,
        turn_live: bool,
    ) -> Result<(BatchId, BatchReview), StageError> {
        let batch = self.batches.get_mut(&key).ok_or(StageError::NotOrphan)?;
        let id = batch.review_orphan(turn_live)?;
        let doc = ReviewDoc::build(batch);
        let review = match self.labels.get(&key) {
            Some((generation, (label, worker, receipt))) if *generation == id.generation => {
                BatchReview::labelled(doc, label.clone(), *worker).with_receipt(receipt.clone())
            }
            _ => BatchReview::new(doc),
        };
        Ok((id, review))
    }

    /// Applies the proposed batch `id` to the disk below `roots`.
    pub fn apply(&mut self, id: BatchId, roots: &SecretRoots) -> Result<ApplyResult, StageError> {
        self.apply_with(id, &Disk::new(roots))
    }

    fn apply_with(&mut self, id: BatchId, ops: &dyn WriteOps) -> Result<ApplyResult, StageError> {
        let batch = self.current(id)?;
        if batch.state() != State::Proposed {
            return Err(StageError::NotProposed);
        }
        let result = apply::apply(ops, batch.entries());
        // Partly applied counts too: what it may have written is what matters.
        let written: Vec<PathBuf> = (batch.entries().iter())
            .map(|entry| entry.target.real.clone())
            .collect();
        // Drift, a refusal or a clean failure left the disk as it was: the
        // batch stays proposed. An apply or a failed undo closes it.
        let closed = match result {
            ApplyResult::Applied(_) => Some(Outcome::Applied),
            ApplyResult::Partial { .. } => Some(Outcome::Discarded),
            _ => None,
        };
        if let Some(outcome) = closed {
            batch.resolve(id, outcome)?;
            self.edited.entry(id.key).or_default().extend(written);
            self.batches.remove(&id.key);
            self.labels.remove(&id.key);
            if outcome == Outcome::Applied {
                self.applied.insert(id.key);
            } else {
                self.applied.remove(&id.key);
            }
        }
        Ok(result)
    }

    /// Drops the batch `id`, staged or proposed.
    pub fn discard(&mut self, id: BatchId) -> Result<(), StageError> {
        self.current(id)?.discard();
        self.batches.remove(&id.key);
        self.labels.remove(&id.key);
        self.applied.remove(&id.key);
        Ok(())
    }

    /// What the model wrote on the pane of `key`, its workers included.
    pub fn edited(&self, key: StageKey) -> Vec<PathBuf> {
        (self.edited.iter())
            .filter(|(writer, _)| writer.pane() == key.pane())
            .flat_map(|(_, paths)| paths.iter().cloned())
            .collect()
    }

    /// Forgets what the model wrote on `pane`: its conversation is over.
    pub fn forget_edited(&mut self, pane: PaneId) {
        self.edited.retain(|writer, _| writer.pane() != pane);
    }

    /// Whether the last batch `key` closed was applied, and none is open
    /// since: what a worker's command needs (W6).
    pub fn applied(&self, key: StageKey) -> bool {
        self.applied.contains(&key) && !self.batches.contains_key(&key)
    }

    /// Marks `key`'s last batch applied without one, for tests of a worker
    /// command that need no batch review first.
    #[cfg(test)]
    pub fn applied_for_test(&mut self, key: StageKey) {
        self.applied.insert(key);
    }

    /// Drops whatever `key` holds. How many entries were lost; `None` when
    /// nothing worth a notice was: an empty batch is no loss. A worker's split
    /// (W9b) discards its batch here; a pane close goes through
    /// [`Stages::discard_pane`].
    pub fn discard_key(&mut self, key: StageKey) -> Option<usize> {
        let lost = self.batches.remove(&key)?.entries().len();
        (lost > 0).then_some(lost)
    }

    /// Drops whatever any key of `pane` holds (a pane close). How many
    /// entries were lost; `None` when nothing worth a notice was.
    pub fn discard_pane(&mut self, pane: PaneId) -> Option<usize> {
        let mut lost = 0;
        self.labels.retain(|key, _| key.pane() != pane);
        self.applied.retain(|key| key.pane() != pane);
        self.batches.retain(|key, batch| {
            let ours = key.pane() == pane;
            if ours {
                lost += batch.entries().len();
            }
            !ours
        });
        (lost > 0).then_some(lost)
    }

    /// Drops the batches the workers of run `run` of `pane` proposed to the
    /// user: the run ended and denied them, so they are not orphans to apply
    /// later. A batch a worker staged and never proposed stays an orphan.
    /// How many were dropped.
    pub fn discard_asked(&mut self, pane: PaneId, run: RunId) -> usize {
        let ours =
            |key: &StageKey| matches!(key, StageKey::Worker(p, w) if *p == pane && w.run == run);
        let gone: Vec<StageKey> = (self.batches.iter())
            .filter(|(key, batch)| ours(key) && batch.asked())
            .map(|(key, _)| *key)
            .collect();
        for key in &gone {
            self.batches.remove(key);
            self.labels.remove(key);
            self.applied.remove(key);
        }
        gone.len()
    }

    /// The oldest orphan of `pane` for the user, by arrival (generation): the
    /// user reviews one worker batch at a time, and an unanswered one is
    /// shown again until it is. A live turn, an empty batch or no batch is an
    /// error (see [`Stages::review`]).
    pub fn review_pane(
        &mut self,
        pane: PaneId,
        turn_live: bool,
    ) -> Result<(BatchId, BatchReview), StageError> {
        let oldest = (self.batches.iter())
            .filter(|(key, batch)| key.pane() == pane && batch.orphan(turn_live).is_some())
            .min_by_key(|(_, batch)| batch.id().generation)
            .map(|(&key, _)| key)
            .ok_or(StageError::NotOrphan)?;
        self.review(oldest, turn_live)
    }

    /// The live batch with exactly this id.
    fn current(&mut self, id: BatchId) -> Result<&mut Batch, StageError> {
        match self.batches.get_mut(&id.key) {
            Some(batch) if batch.id() == id => Ok(batch),
            _ => Err(StageError::Stale),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::tools::{
        paths::WriteTarget,
        stage::{Existing, State},
    };
    use crate::core::layout::PaneId;
    use crate::runtime::tools::write::WriteError;
    use std::{
        cell::RefCell,
        path::{Path, PathBuf},
    };

    fn key(n: u32) -> StageKey {
        StageKey::Pane(PaneId::for_test(n))
    }

    fn target(path: &str) -> WriteTarget {
        WriteTarget {
            real: PathBuf::from("/home/u/proj").join(path),
            build_file: false,
        }
    }

    /// Stages one new file in the batch of `key`.
    fn put(stages: &mut Stages, key: StageKey, path: &str) -> BatchId {
        let batch = stages.stage(key).unwrap();
        batch
            .stage_file(&target(path), "x\n", Existing::Absent)
            .unwrap();
        batch.id()
    }

    /// A disk where every name is free and every write succeeds; it records
    /// the writes it was asked for.
    #[derive(Default)]
    struct Rec {
        log: RefCell<Vec<String>>,
        drift: bool,
        /// Files a create left behind: a later probe finds them.
        made: RefCell<Vec<PathBuf>>,
    }

    impl WriteOps for Rec {
        fn probe(&self, real: &Path) -> Result<Option<Vec<u8>>, WriteError> {
            if self.drift {
                return Err(WriteError::Drifted);
            }
            Ok(self
                .made
                .borrow()
                .iter()
                .any(|p| p == real)
                .then(|| b"x\n".to_vec()))
        }
        fn make_dir(&self, real: &Path) -> Result<(), WriteError> {
            self.log
                .borrow_mut()
                .push(format!("mkdir {}", real.display()));
            Ok(())
        }
        fn create_file(&self, real: &Path, _: &[u8]) -> Result<(), WriteError> {
            self.made.borrow_mut().push(real.to_path_buf());
            self.log
                .borrow_mut()
                .push(format!("create {}", real.display()));
            Ok(())
        }
        fn replace_file(&self, _: &Path, _: &[u8], _: &[u8]) -> Result<(), WriteError> {
            Ok(())
        }
        fn delete_file(&self, _: &Path, _: &[u8]) -> Result<(), WriteError> {
            Ok(())
        }
        fn delete_dir(&self, _: &Path) -> Result<(), WriteError> {
            Ok(())
        }
    }

    #[test]
    fn badges_count_the_entries_and_call_an_orphan_only_when_no_turn_runs() {
        use crate::core::ai::chat::review::Badge;
        let mut stages = Stages::default();
        assert!(stages.badges(|_| false).is_empty());
        put(&mut stages, key(1), "a.txt");
        put(&mut stages, key(1), "b.txt");
        let id = put(&mut stages, key(2), "c.txt");
        // An empty batch is nothing to show.
        stages.stage(key(3)).unwrap();
        let live = |pane: PaneId| pane == PaneId::for_test(1);
        let badges = stages.badges(live);
        assert_eq!(badges.len(), 2, "{badges:?}");
        assert_eq!(badges[&PaneId::for_test(1)], Badge::Staged(2));
        assert_eq!(badges[&PaneId::for_test(2)], Badge::Orphan(1));
        // A sealed batch whose ask is gone is an orphan too; answered, it goes.
        stages.seal(id).unwrap();
        assert_eq!(
            stages.badges(|_| false)[&PaneId::for_test(2)],
            Badge::Orphan(1)
        );
        stages.discard(id).unwrap();
        assert!(!stages.badges(|_| false).contains_key(&PaneId::for_test(2)));
    }

    fn worker(pane: u32, worker: u32) -> StageKey {
        StageKey::Worker(
            PaneId::for_test(pane),
            crate::core::ai::orchestra::WorkerKey::for_test(1, worker),
        )
    }

    #[test]
    fn a_pane_with_several_batches_shows_one_badge_with_the_sum() {
        use crate::core::ai::chat::review::Badge;
        let mut stages = Stages::default();
        put(&mut stages, worker(1, 1), "a.txt");
        put(&mut stages, worker(1, 1), "b.txt");
        put(&mut stages, worker(1, 2), "c.txt");
        put(&mut stages, worker(1, 2), "d.txt");
        put(&mut stages, worker(1, 2), "e.txt");
        // A sibling pane and an empty batch of the same pane.
        put(&mut stages, key(2), "f.txt");
        stages.stage(worker(1, 3)).unwrap();
        stages.stage(worker(3, 1)).unwrap();
        let badges = stages.badges(|pane| pane == PaneId::for_test(1));
        assert_eq!(badges.len(), 2, "{badges:?}");
        assert_eq!(badges[&PaneId::for_test(1)], Badge::Staged(5));
        assert_eq!(badges[&PaneId::for_test(2)], Badge::Orphan(1));
        assert_eq!(
            stages.badges(|_| false)[&PaneId::for_test(1)],
            Badge::Orphan(5)
        );
        assert!(!stages.badges(|_| false).contains_key(&PaneId::for_test(3)));
    }

    #[test]
    fn a_pane_close_drops_every_key_of_the_pane_and_sums_the_entries() {
        let mut stages = Stages::default();
        put(&mut stages, key(1), "a.txt");
        put(&mut stages, worker(1, 1), "b.txt");
        put(&mut stages, worker(1, 1), "c.txt");
        put(&mut stages, worker(2, 1), "d.txt");
        stages.stage(worker(3, 1)).unwrap();
        stages.stage(worker(3, 2)).unwrap();
        assert_eq!(stages.discard_pane(PaneId::for_test(1)), Some(3));
        assert_eq!(stages.discard_pane(PaneId::for_test(1)), None);
        assert!(stages.batch(worker(2, 1)).is_some(), "a sibling pane stays");
        // Empty batches are no loss, but they go too.
        assert_eq!(stages.discard_pane(PaneId::for_test(3)), None);
        assert!(stages.batch(worker(3, 1)).is_none());
    }

    #[test]
    fn a_stale_worker_label_never_heads_a_later_batch_of_the_key() {
        let mut stages = Stages::default();
        let k = worker(1, 1);
        let first = put(&mut stages, k, "a.txt");
        let wkey = crate::core::ai::orchestra::WorkerKey::for_test(1, 1);
        stages.label_staging(k, ("1/1 code x>y".into(), wkey, None));
        // The batch goes without its label being dropped with it.
        stages.discard_key(k);
        let second = put(&mut stages, k, "b.txt");
        assert!(second.generation > first.generation);
        let (_, review) = stages.review_pane(PaneId::for_test(1), false).unwrap();
        assert_eq!(review.label(), None);
        // Labelled while it stages, the batch's own label heads its review.
        stages.label_staging(k, ("1/2 code x>y".into(), wkey, None));
        let (_, review) = stages.review_pane(PaneId::for_test(1), false).unwrap();
        assert_eq!(review.label(), Some("1/2 code x>y"));
    }

    #[test]
    fn the_orphan_review_of_a_pane_opens_the_oldest_batch_first() {
        let mut stages = Stages::default();
        let pane = PaneId::for_test(1);
        let second = put(&mut stages, worker(1, 2), "b.txt");
        let first = put(&mut stages, worker(1, 1), "a.txt");
        let other = put(&mut stages, key(2), "z.txt");
        assert!(first.generation > second.generation, "arrival, not worker");
        // A live turn owns the batches; an empty one is nothing to review.
        assert!(stages.review_pane(pane, true).is_err());
        stages.stage(worker(1, 3)).unwrap();
        let (id, _) = stages.review_pane(pane, false).unwrap();
        assert_eq!(id, second);
        // Not answered yet: the same batch again.
        assert_eq!(stages.review_pane(pane, false).unwrap().0, id);
        stages.discard(id).unwrap();
        assert_eq!(stages.review_pane(pane, false).unwrap().0, first);
        stages.discard(first).unwrap();
        assert!(stages.review_pane(pane, false).is_err());
        assert_eq!(
            stages.review_pane(PaneId::for_test(2), false).unwrap().0,
            other
        );
    }

    #[test]
    fn a_key_holds_one_batch_and_staging_again_reaches_the_same_one() {
        let mut stages = Stages::default();
        let first = put(&mut stages, key(1), "a.txt");
        let second = put(&mut stages, key(1), "b.txt");
        assert_eq!(first, second);
        assert_eq!(stages.batch(key(1)).unwrap().entries().len(), 2);
        assert!(stages.batch(key(2)).is_none());
    }

    #[test]
    fn two_keys_hold_two_independent_batches() {
        let mut stages = Stages::default();
        let a = put(&mut stages, key(1), "a.txt");
        let b = put(&mut stages, key(2), "b.txt");
        assert_ne!(a, b);
        stages.discard(a).unwrap();
        assert!(stages.batch(key(1)).is_none());
        assert_eq!(stages.batch(key(2)).unwrap().entries().len(), 1);
    }

    #[test]
    fn seal_proposes_the_batch_and_an_empty_one_is_refused() {
        let mut stages = Stages::default();
        let gone = BatchId {
            key: key(1),
            generation: 0,
        };
        assert_eq!(stages.seal(gone), Err(StageError::Stale));
        let empty = stages.stage(key(1)).unwrap().id();
        assert_eq!(stages.seal(empty), Err(StageError::Empty));
        let id = put(&mut stages, key(1), "a.txt");
        assert_eq!(stages.seal(id), Ok(id));
        assert_eq!(stages.batch(key(1)).unwrap().state(), State::Proposed);
        let batch = stages.stage(key(1)).unwrap();
        let again = batch.stage_file(&target("b.txt"), "y\n", Existing::Absent);
        assert_eq!(again, Err(StageError::Proposed));
    }

    #[test]
    fn apply_writes_the_proposed_batch_once_and_closes_it() {
        let mut stages = Stages::default();
        let id = put(&mut stages, key(1), "a.txt");
        stages.seal(id).unwrap();
        let disk = Rec::default();
        let result = stages.apply_with(id, &disk).unwrap();
        assert!(matches!(result, ApplyResult::Applied(ref c) if c.len() == 1));
        assert_eq!(*disk.log.borrow(), ["create /home/u/proj/a.txt"]);
        assert!(stages.batch(key(1)).is_none());
        // The same answer again is stale: nothing is written twice.
        assert_eq!(stages.apply_with(id, &disk).err(), Some(StageError::Stale));
        assert_eq!(disk.log.borrow().len(), 1);
    }

    /// A disk whose second create fails and whose undo fails too: the apply
    /// leaves the first file changed (`Partial`).
    #[derive(Default)]
    struct Broken {
        creates: RefCell<usize>,
    }

    impl WriteOps for Broken {
        fn probe(&self, _: &Path) -> Result<Option<Vec<u8>>, WriteError> {
            Ok(None)
        }
        fn make_dir(&self, _: &Path) -> Result<(), WriteError> {
            Ok(())
        }
        fn create_file(&self, _: &Path, _: &[u8]) -> Result<(), WriteError> {
            *self.creates.borrow_mut() += 1;
            match *self.creates.borrow() {
                1 => Ok(()),
                _ => Err(WriteError::Denied),
            }
        }
        fn replace_file(&self, _: &Path, _: &[u8], _: &[u8]) -> Result<(), WriteError> {
            Ok(())
        }
        fn delete_file(&self, _: &Path, _: &[u8]) -> Result<(), WriteError> {
            Err(WriteError::Denied)
        }
        fn delete_dir(&self, _: &Path) -> Result<(), WriteError> {
            Ok(())
        }
    }

    /// Stages `a.txt` and `b.txt` in the batch of `key` and proposes it.
    fn proposed_pair(stages: &mut Stages, key: StageKey) -> BatchId {
        put(stages, key, "a.txt");
        let id = put(stages, key, "b.txt");
        stages.seal(id).unwrap();
        id
    }

    // Spec "Worker commands [W6]" (B1 of the W6a review): a worker's command
    // runs only after its own batch was applied whole. A partly applied batch
    // closes without that, and clears an earlier applied one.
    #[test]
    fn a_partly_applied_batch_does_not_count_as_applied() {
        let mut stages = Stages::default();
        let key = worker(1, 1);
        let first = put(&mut stages, key, "first.txt");
        stages.seal(first).unwrap();
        stages.apply_with(first, &Rec::default()).unwrap();
        assert!(stages.applied(key), "a whole apply counts");
        let id = proposed_pair(&mut stages, key);
        let result = stages.apply_with(id, &Broken::default()).unwrap();
        assert!(matches!(result, ApplyResult::Partial { .. }), "{result:?}");
        assert!(stages.batch(key).is_none(), "a partial apply closes it");
        assert!(!stages.applied(key));
    }

    // ... and a new batch opened after an applied one is not applied until it
    // is applied itself.
    #[test]
    fn a_new_batch_after_an_applied_one_is_not_applied() {
        let mut stages = Stages::default();
        let key = worker(1, 1);
        let first = put(&mut stages, key, "first.txt");
        stages.seal(first).unwrap();
        stages.apply_with(first, &Rec::default()).unwrap();
        let second = put(&mut stages, key, "second.txt");
        assert!(!stages.applied(key), "staging");
        stages.seal(second).unwrap();
        assert!(!stages.applied(key), "proposed");
        stages.apply_with(second, &Rec::default()).unwrap();
        assert!(stages.applied(key), "applied whole again");
        assert!(!stages.applied(worker(1, 2)), "another worker is not");
    }

    #[test]
    fn apply_refuses_a_batch_that_was_not_proposed_and_writes_nothing() {
        let mut stages = Stages::default();
        let id = put(&mut stages, key(1), "a.txt");
        let disk = Rec::default();
        assert_eq!(
            stages.apply_with(id, &disk).err(),
            Some(StageError::NotProposed)
        );
        assert!(disk.log.borrow().is_empty());
        assert_eq!(stages.batch(key(1)).unwrap().state(), State::Staging);
    }

    #[test]
    fn a_drifted_apply_leaves_the_batch_proposed_so_the_user_can_discard_it() {
        let mut stages = Stages::default();
        let id = put(&mut stages, key(1), "a.txt");
        stages.seal(id).unwrap();
        let disk = Rec {
            drift: true,
            ..Rec::default()
        };
        let result = stages.apply_with(id, &disk).unwrap();
        assert!(matches!(result, ApplyResult::Drifted(_)));
        assert!(disk.log.borrow().is_empty());
        assert_eq!(stages.batch(key(1)).unwrap().state(), State::Proposed);
        assert_eq!(stages.discard(id), Ok(()));
        assert!(stages.batch(key(1)).is_none());
    }

    // GUARD (passes by design; spec "Same file, drift refused"): two keys can
    // stage one path. The first apply wins; the second, approved, writes
    // nothing, stays proposed for the user and reports the drift.
    #[test]
    fn two_batches_of_one_path_apply_once_and_the_second_reports_drift() {
        let mut stages = Stages::default();
        let first = put(&mut stages, worker(1, 1), "same.txt");
        let second = put(&mut stages, worker(1, 2), "same.txt");
        stages.seal(first).unwrap();
        stages.seal(second).unwrap();
        let disk = Rec::default();
        assert!(matches!(
            stages.apply_with(first, &disk).unwrap(),
            ApplyResult::Applied(_)
        ));
        let result = stages.apply_with(second, &disk).unwrap();
        assert!(
            matches!(result, ApplyResult::Drifted(ref p) if p.len() == 1),
            "{result:?}"
        );
        assert_eq!(disk.log.borrow().len(), 1, "the second wrote nothing");
        assert_eq!(stages.batch(worker(1, 2)).unwrap().state(), State::Proposed);
        assert!(stages.batch(worker(1, 1)).is_none());
    }

    #[test]
    fn discard_drops_a_staging_or_a_proposed_batch_by_its_id() {
        let mut stages = Stages::default();
        let staging = put(&mut stages, key(1), "a.txt");
        assert_eq!(stages.discard(staging), Ok(()));
        assert!(stages.batch(key(1)).is_none());
        let proposed = put(&mut stages, key(1), "a.txt");
        stages.seal(proposed).unwrap();
        assert_eq!(stages.discard(proposed), Ok(()));
        assert!(stages.batch(key(1)).is_none());
        assert_eq!(stages.discard(proposed), Err(StageError::Stale));
    }

    // Obligation from the Wc review: a generation is never reused, so an
    // answer for a gone batch cannot hit the new batch of the same key.
    #[test]
    fn an_old_batch_id_is_refused_by_the_new_batch_of_the_same_key() {
        let mut stages = Stages::default();
        let old = put(&mut stages, key(1), "a.txt");
        stages.seal(old).unwrap();
        stages.discard(old).unwrap();
        let new = put(&mut stages, key(1), "b.txt");
        stages.seal(new).unwrap();
        assert_eq!(old.key, new.key);
        assert!(new.generation > old.generation);
        let disk = Rec::default();
        assert_eq!(stages.apply_with(old, &disk).err(), Some(StageError::Stale));
        assert_eq!(stages.discard(old), Err(StageError::Stale));
        assert!(disk.log.borrow().is_empty());
        // The new batch took none of it.
        assert_eq!(stages.batch(key(1)).unwrap().state(), State::Proposed);
        assert!(stages.apply_with(new, &disk).is_ok());
    }

    #[test]
    fn generations_grow_across_applied_batches_and_across_keys() {
        let mut stages = Stages::default();
        let mut seen = Vec::new();
        for n in 0..3 {
            let id = put(&mut stages, key(n % 2), "a.txt");
            stages.seal(id).unwrap();
            stages.apply_with(id, &Rec::default()).unwrap();
            seen.push(id.generation);
        }
        assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
    }

    #[test]
    fn a_counter_at_its_end_refuses_a_new_batch_instead_of_wrapping() {
        let mut stages = Stages {
            next: u64::MAX,
            ..Stages::default()
        };
        assert!(stages.stage(key(1)).is_err());
        assert!(stages.batch(key(1)).is_none());
        stages.next = u64::MAX - 1;
        let id = stages.stage(key(1)).unwrap().id();
        assert_eq!(id.generation, u64::MAX - 1);
        assert!(stages.stage(key(2)).is_err());
    }

    #[test]
    fn a_pane_close_discards_the_batch_and_says_whether_there_was_one() {
        let mut stages = Stages::default();
        assert_eq!(stages.discard_key(key(1)), None);
        stages.stage(key(1)).unwrap();
        assert_eq!(
            stages.discard_key(key(1)),
            None,
            "an empty batch is no loss"
        );
        let id = put(&mut stages, key(1), "a.txt");
        put(&mut stages, key(1), "b.txt");
        assert_eq!(stages.discard_key(key(1)), Some(2));
        assert!(stages.batch(key(1)).is_none());
        assert_eq!(stages.discard(id), Err(StageError::Stale));
    }

    #[test]
    fn the_view_of_a_key_shows_its_live_batch_and_nothing_once_it_is_gone() {
        let mut stages = Stages::default();
        let id = put(&mut stages, key(1), "a.txt");
        put(&mut stages, key(2), "b.txt");
        let path = target("a.txt").real;
        assert_eq!(stages.view(key(1)).text(&path), Some("x\n"));
        assert_eq!(stages.view(key(2)).text(&path), None);
        assert_eq!(stages.view(key(3)).text(&path), None);
        stages.discard(id).unwrap();
        assert_eq!(stages.view(key(1)).text(&path), None);
    }

    // Review fix: seal is checked against the generation, like apply.
    #[test]
    fn an_old_id_cannot_seal_the_newer_staging_batch_of_the_same_key() {
        let mut stages = Stages::default();
        let old = put(&mut stages, key(1), "a.txt");
        stages.discard(old).unwrap();
        let new = put(&mut stages, key(1), "b.txt");
        assert_eq!(stages.seal(old), Err(StageError::Stale));
        assert_eq!(stages.batch(key(1)).unwrap().state(), State::Staging);
        assert_eq!(stages.seal(new), Ok(new));
    }

    // Review fix: a batch the failed call just made does not stay behind.
    #[test]
    fn a_failed_first_staging_leaves_no_empty_batch_but_an_old_batch_stays() {
        let mut stages = Stages::default();
        let failed = stages.stage_with(key(1), |_| Err::<(), _>(StageError::FileTooLarge));
        assert_eq!(failed, Err(StageFailed::Batch(StageError::FileTooLarge)));
        assert!(stages.batch(key(1)).is_none());
        put(&mut stages, key(2), "a.txt");
        let failed = stages.stage_with(key(2), |_| Err::<(), _>(StageError::FileTooLarge));
        assert_eq!(failed, Err(StageFailed::Batch(StageError::FileTooLarge)));
        assert_eq!(stages.batch(key(2)).unwrap().entries().len(), 1);
        // An empty batch that was already there is not this call's to remove.
        stages.stage(key(3)).unwrap();
        let _ = stages.stage_with(key(3), |_| Err::<(), _>(StageError::FileTooLarge));
        assert!(stages.batch(key(3)).is_some());
        // A success keeps its batch.
        assert_eq!(stages.stage_with(key(4), |_| Ok::<_, StageError>(7)), Ok(7));
        assert!(stages.batch(key(4)).is_some());
    }
}
