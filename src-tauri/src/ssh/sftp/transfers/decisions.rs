//! Pure choices for transfer conflicts, retries, names, and outcomes.
use std::collections::HashSet;

use uuid::Uuid;

use super::{Conflict, Direction, JobMeta, Transfer, TransferState, Transfers, Write};
use crate::ssh::sftp::{join, stem_ext};

/// Failed files listed on a partial transfer, at most.
const MAX_FAILURES: usize = 20;

pub(super) fn claim_retry(t: &mut Transfers, id: Uuid, skipped: bool) -> Result<(Transfer, JobMeta), String> {
    let row = t.list.iter().find(|x| x.id == id).ok_or("no-such-transfer")?;
    let fits = if skipped {
        row.state == TransferState::Skipped
    } else {
        matches!(row.state, TransferState::Failed | TransferState::Cancelled)
    };
    let blocked = row.direction == Direction::DragOut || (skipped && row.direction == Direction::Download);
    if !fits || blocked {
        return Err("not-retryable".into());
    }
    let row = row.clone();
    if !t.claimed.insert(id) {
        return Err("not-retryable".into()); // a retry of it is starting
    }
    let meta = t.jobs.get(&id).cloned().unwrap_or_default();
    Ok((row, meta))
}

/// Returns whether the old row should emit `file-transfer-removed`.
pub(super) fn settle_retry(t: &mut Transfers, id: Uuid, queued: bool) -> bool {
    t.claimed.remove(&id);
    if !queued {
        return false;
    }
    t.list.retain(|x| x.id != id);
    t.jobs.remove(&id);
    true
}

/// A Replace keeps replacing what the earlier run did not finish. A job
/// that made its target itself merges into it keeping what is there.
/// One that never got that far starts over with its first choice, so a
/// name someone else took meanwhile is never taken for finished.
pub(super) fn retry_conflict(requested: Option<Conflict>, meta: &JobMeta) -> Conflict {
    requested.unwrap_or(match meta.conflict {
        Some(Conflict::Replace) => Conflict::Replace,
        _ if meta.owns => Conflict::Resume,
        Some(first) => first,
        None => Conflict::Skip,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum UploadChoice {
    Write(Write),
    Skip,
    FreeName,
}

pub(super) fn upload_choice(taken: bool, conflict: Conflict) -> UploadChoice {
    match (taken, conflict) {
        (false, _) => UploadChoice::Write(Write::New),
        (true, Conflict::Skip) => UploadChoice::Skip,
        (true, Conflict::Replace) => UploadChoice::Write(Write::Replace),
        (true, Conflict::Resume) => UploadChoice::Write(Write::Resume),
        (true, Conflict::KeepBoth) => UploadChoice::FreeName,
    }
}

/// Pick the next name to probe; the caller holds its reservation during I/O.
pub(super) fn reserve_remote_candidate(dir: &str, name: &str, machine: &str, reserved: &mut HashSet<String>, from: u32) -> Option<(u32, String, String)> {
    let (stem, ext) = stem_ext(name);
    (from..10_000).find_map(|n| {
        let path = join(dir, &format!("{stem} ({n}){ext}"));
        let key = format!("{machine} {path}");
        reserved.insert(key.clone()).then_some((n, path, key))
    })
}

pub(super) fn release_remote_candidate(reserved: &mut HashSet<String>, key: &str) {
    reserved.remove(key);
}

/// Errors that mean the connection (or the whole job) is gone, not one
/// file: the codes `err` and the jobs produce. Read after the last ": ", the
/// one before the error itself (a path may hold any word, and the path in
/// front may be the source's or the target's); codes hold no ": ".
pub(super) fn stops_all(e: &str) -> bool {
    let bare = e.rsplit_once(": ").map_or(e, |(_, code)| code);
    matches!(bare, "cancelled" | "timeout" | "not-connected" | "target-changed" | "connection-lost")
}

pub(super) fn record_failure(f: &mut (u32, Vec<String>), path: &str, e: String) {
    f.0 += 1;
    if f.1.len() < MAX_FAILURES {
        let text = if e.starts_with(path) { e } else { format!("{path}: {e}") };
        f.1.push(text);
    }
}

pub(super) fn partial_result(result: Result<(), String>, failed: u32) -> Result<(), String> {
    if failed > 0 && result.is_ok() {
        Err("partial".to_string())
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(state: TransferState, direction: Direction) -> Transfer {
        Transfer { id: Uuid::new_v4(), tunnel_id: Uuid::new_v4(), dest_tunnel_id: None, route: None,
            direction, name: String::new(), remote_path: String::new(), local_path: String::new(),
            done: 0, total: 0, state, error: None, open_when_done: false, files_done: 0,
            files_failed: 0, failures: Vec::new(), endpoint: None, dest_endpoint: None }
    }

    #[test]
    fn retry_claim_and_settlement_keep_refused_row() {
        let mut t = Transfers::default();
        let old = row(TransferState::Failed, Direction::Upload);
        t.list.push(old.clone());
        assert!(claim_retry(&mut t, old.id, false).is_ok());
        assert_eq!(claim_retry(&mut t, old.id, false).err().as_deref(), Some("not-retryable"));
        assert!(!settle_retry(&mut t, old.id, false));
        assert_eq!(t.list.len(), 1);
        assert!(claim_retry(&mut t, old.id, false).is_ok());
        assert!(settle_retry(&mut t, old.id, true));
        assert!(t.list.is_empty());
        assert_eq!(claim_retry(&mut t, old.id, false).err().as_deref(), Some("no-such-transfer"));
    }

    #[test]
    fn retry_eligibility_and_choice() {
        let mut t = Transfers::default();
        let skipped = row(TransferState::Skipped, Direction::Download);
        t.list.push(skipped.clone());
        assert!(claim_retry(&mut t, skipped.id, true).is_err());
        let mut meta = JobMeta { conflict: Some(Conflict::KeepBoth), ..Default::default() };
        assert_eq!(retry_conflict(None, &meta), Conflict::KeepBoth);
        meta.owns = true;
        assert_eq!(retry_conflict(None, &meta), Conflict::Resume);
        meta.conflict = Some(Conflict::Replace);
        assert_eq!(retry_conflict(None, &meta), Conflict::Replace);
        assert_eq!(retry_conflict(Some(Conflict::KeepBoth), &meta), Conflict::KeepBoth);
    }

    #[test]
    fn conflict_and_reserved_names() {
        assert_eq!(upload_choice(false, Conflict::Skip), UploadChoice::Write(Write::New));
        assert_eq!(upload_choice(true, Conflict::Skip), UploadChoice::Skip);
        assert_eq!(upload_choice(true, Conflict::Replace), UploadChoice::Write(Write::Replace));
        assert_eq!(upload_choice(true, Conflict::Resume), UploadChoice::Write(Write::Resume));
        assert_eq!(upload_choice(true, Conflict::KeepBoth), UploadChoice::FreeName);
        let mut held = HashSet::new();
        held.insert("host /dir/name (1).txt".to_string());
        assert_eq!(reserve_remote_candidate("/dir", "name.txt", "host", &mut held, 1),
            Some((2, "/dir/name (2).txt".into(), "host /dir/name (2).txt".into())));
        assert!(held.contains("host /dir/name (2).txt"));
        release_remote_candidate(&mut held, "host /dir/name (2).txt");
        assert!(!held.contains("host /dir/name (2).txt"));
    }

    #[test]
    fn failures_and_stops() {
        assert!(stops_all("a: b: connection-lost"));
        assert!(!stops_all("a: permission denied"));
        let mut f = (0, Vec::new());
        for n in 0..22 { record_failure(&mut f, "a", format!("problem {n}")); }
        assert_eq!(f.0, 22);
        assert_eq!(f.1.len(), 20);
        assert_eq!(f.1[0], "a: problem 0");
        assert_eq!(partial_result(Ok(()), f.0), Err("partial".into()));
        assert_eq!(partial_result(Err("cancelled".into()), f.0), Err("cancelled".into()));
    }
}
