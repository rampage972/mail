use crate::{
    config::Settings,
    mail::{self, Body, Draft, Folder, Session, Snapshot},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

pub enum Command {
    Configure(u64, Settings, String, u64),
    SelectFolder {
        folder: String,
        view: u64,
    },
    Refresh,
    Preload,
    Move {
        folder: String,
        view: u64,
        validity: u32,
        uids: Vec<u32>,
        destination: String,
    },
    Poll,
    Read {
        folder: String,
        view: u64,
        uid: u32,
        validity: u32,
    },
    Mark {
        folder: String,
        view: u64,
        uid: u32,
        validity: u32,
        unread: bool,
    },
    MarkRead {
        folder: String,
        view: u64,
        validity: u32,
        uids: Option<Vec<u32>>,
    },
    Delete {
        folder: String,
        view: u64,
        validity: u32,
        uids: Vec<u32>,
        trash: Option<String>,
    },
    Send(Draft),
}

pub enum Event {
    Busy(u64, u64),
    Snapshot(u64, u64, Snapshot),
    Inbox(u64, Snapshot, String),
    Cached(u64, Snapshot),
    Moved(u64, u64, Vec<u32>, String),
    Quota(u64, Result<Option<crate::quota::StorageQuota>, String>),
    Folders(u64, Vec<Folder>),
    Body(u64, u64, Body),
    Marked(u64, u64, usize),
    Deleted(u64, u64, Vec<u32>, bool),
    Sent(u64),
    SentStored(u64, Option<String>),
    InvalidateFolder(u64, String),
    Error(u64, u64, String),
}

pub fn start(ctx: eframe::egui::Context) -> (Sender<Command>, Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let (events, output) = mpsc::channel();
    thread::spawn(move || {
        let (mut settings, mut session): (Option<Settings>, Option<Session>) = (None, None);
        let mut revision = 0;
        let mut folder = "INBOX".to_string();
        let mut view = 0;
        let mut folders_due = Instant::now();
        let mut quota_due = Instant::now();
        let mut due = Instant::now();
        let mut failures: u32 = 0;
        let mut cache = BTreeMap::<String, Snapshot>::new();
        let mut pending = VecDeque::<String>::new();
        let mut known_folders = Vec::<Folder>::new();
        let mut notification_tracker = NewMailTracker::default();
        let mut sent_copies = Vec::new();
        loop {
            let wait = if !pending.is_empty() {
                Duration::ZERO
            } else if settings.is_some() {
                due.saturating_duration_since(Instant::now())
            } else {
                Duration::from_secs(3600)
            };
            let command = match rx.recv_timeout(wait) {
                Ok(c) => c,
                Err(mpsc::RecvTimeoutError::Timeout) if !pending.is_empty() => Command::Preload,
                Err(mpsc::RecvTimeoutError::Timeout) if settings.is_some() => Command::Poll,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if let Command::Configure(rev, config, selected, epoch) = command {
                cache.clear();
                pending.clear();
                known_folders.clear();
                notification_tracker = NewMailTracker::default();
                sent_copies = crate::sent_store::directory(&config)
                    .and_then(|directory| crate::sent_store::load(&directory))
                    .unwrap_or_default();
                revision = rev;
                folder = selected;
                view = epoch;
                folders_due = Instant::now();
                quota_due = Instant::now();
                settings = Some(config);
                // Dropping closes the socket immediately; LOGOUT can block during an outage.
                session = None;
                failures = 0;
                due = Instant::now();
                continue;
            }
            let Some(config) = &settings else {
                continue;
            };
            if matches!(command, Command::Refresh) {
                folders_due = Instant::now();
                quota_due = Instant::now();
            }
            if let Command::SelectFolder {
                folder: selected,
                view: epoch,
            } = &command
            {
                folder = selected.clone();
                view = *epoch;
                if let Some(snapshot) = cache.get(&folder) {
                    let _ = events.send(Event::Snapshot(revision, view, snapshot.clone()));
                    ctx.request_repaint();
                    continue;
                }
            }
            let command_context = match &command {
                Command::Read { folder, view, .. }
                | Command::Mark { folder, view, .. }
                | Command::MarkRead { folder, view, .. }
                | Command::Delete { folder, view, .. }
                | Command::Move { folder, view, .. } => Some((folder, view)),
                _ => None,
            };
            if command_context
                .is_some_and(|(selected, epoch)| *selected != folder || *epoch != view)
            {
                continue;
            }
            let background = matches!(command, Command::Preload);
            if !background {
                let _ = events.send(Event::Busy(revision, view));
            }
            ctx.request_repaint();
            let result: anyhow::Result<()> = (|| {
                if let Command::Send(draft) = &command {
                    sent_copies.push(mail::send(config, draft)?);
                    let _ = events.send(Event::Sent(revision));
                    let result = flush_sent_copies(
                        &mut sent_copies,
                        config,
                        &mut session,
                        &mut cache,
                        &events,
                        revision,
                    );
                    if result.is_err() {
                        session = None;
                    }
                    let _ = events.send(Event::SentStored(
                        revision,
                        result.err().map(|error| format!("{error:#}")),
                    ));
                    return Ok(());
                }
                if session.is_none() {
                    session = Some(mail::connect(config)?);
                }
                let connection = session.as_mut().unwrap();
                if background {
                    if let Some(path) = pending.pop_front() {
                        let snapshot = mail::snapshot(connection, &path, true)?;
                        cache.insert(path, snapshot.clone());
                        let _ = events.send(Event::Cached(revision, snapshot));
                    }
                    return Ok(());
                }
                let refresh_all = matches!(
                    command,
                    Command::Poll
                        | Command::Refresh
                        | Command::Move { .. }
                        | Command::Delete { .. }
                );
                let retry_sent = matches!(command, Command::Poll | Command::Refresh);
                let mut marked = None;
                match command {
                    Command::Move {
                        validity,
                        uids,
                        destination,
                        ..
                    } => {
                        mail::move_messages(connection, &folder, validity, &uids, &destination)?;
                        cache.remove(&destination);
                        cache.remove(&folder);
                        let _ = events.send(Event::Moved(revision, view, uids, destination));
                    }
                    Command::Read { uid, validity, .. } => {
                        let body = mail::read(connection, &folder, validity, uid)?;
                        let _ = events.send(Event::Body(revision, view, body));
                    }
                    Command::Mark {
                        uid,
                        validity,
                        unread,
                        ..
                    } => {
                        mail::mark(connection, &folder, validity, uid, unread)?;
                        if !unread {
                            marked = Some(1);
                        }
                    }
                    Command::MarkRead { validity, uids, .. } => {
                        marked = Some(mail::mark_read(
                            connection,
                            &folder,
                            validity,
                            uids.as_deref(),
                        )?)
                    }
                    Command::Delete {
                        validity,
                        uids,
                        trash,
                        ..
                    } => {
                        mail::delete(connection, &folder, validity, &uids, trash.as_deref())?;
                        if let Some(destination) = &trash {
                            cache.remove(destination);
                        }
                        // Report mutation before refreshing: a refresh failure must
                        // not leave an already deleted message open in the reader.
                        let _ = events.send(Event::Deleted(revision, view, uids, trash.is_none()));
                    }
                    _ => {}
                }
                let inbox = mail::snapshot(connection, "INBOX", true)?;
                cache.insert("INBOX".into(), inbox.clone());
                let new_uids = notification_tracker.observe(&inbox);
                let latest = inbox
                    .headers
                    .iter()
                    .filter(|header| new_uids.contains(&header.uid))
                    .map(|header| header.uid)
                    .max();
                let preview = if config.notifications {
                    latest
                        .and_then(|uid| {
                            mail::notification_preview(connection, inbox.validity, uid).ok()
                        })
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let _ = events.send(Event::Inbox(revision, inbox.clone(), preview));
                if Instant::now() >= folders_due {
                    known_folders = mail::folders(connection)?;
                    let _ = events.send(Event::Folders(revision, known_folders.clone()));
                    folders_due = Instant::now() + Duration::from_secs(120);
                }
                let snapshot = if folder == "INBOX" {
                    inbox
                } else {
                    mail::snapshot(connection, &folder, true)?
                };
                cache.insert(folder.clone(), snapshot.clone());
                let _ = events.send(Event::Snapshot(revision, view, snapshot));
                if refresh_all
                    || cache.len() < known_folders.iter().filter(|f| f.selectable).count()
                {
                    pending = known_folders
                        .iter()
                        .filter(|f| f.selectable && f.path != folder)
                        .map(|f| f.path.clone())
                        .collect();
                }
                if let Some(count) = marked {
                    let _ = events.send(Event::Marked(revision, view, count));
                }
                if retry_sent && !sent_copies.is_empty() {
                    let result = flush_sent_copies(
                        &mut sent_copies,
                        config,
                        &mut session,
                        &mut cache,
                        &events,
                        revision,
                    );
                    if result.is_err() {
                        session = None;
                    }
                    let _ = events.send(Event::SentStored(
                        revision,
                        result.err().map(|error| format!("{error:#}")),
                    ));
                }
                if Instant::now() >= quota_due {
                    quota_due = Instant::now() + Duration::from_secs(120);
                    let config = config.clone();
                    let events = events.clone();
                    let ctx = ctx.clone();
                    thread::spawn(move || {
                        let result =
                            crate::quota::fetch(&config).map_err(|error| error.to_string());
                        let _ = events.send(Event::Quota(revision, result));
                        ctx.request_repaint();
                    });
                }
                Ok(())
            })();
            match result {
                Ok(()) => {
                    failures = 0;
                }
                Err(error) => {
                    session = None;
                    if background {
                        // Retry remaining folders on the next scheduled poll, respecting backoff.
                        pending.clear();
                    }
                    failures = failures.saturating_add(1);
                    if !background {
                        let _ = events.send(Event::Error(revision, view, format!("{error:#}")));
                    }
                }
            }
            let backoff = config
                .poll_seconds
                .saturating_mul(1u64 << failures.min(4))
                .min(900);
            if !background || failures > 0 {
                due = Instant::now() + Duration::from_secs(backoff);
            }
            ctx.request_repaint();
        }
    });
    (tx, output)
}

fn flush_sent_copies(
    copies: &mut Vec<crate::sent_store::SentCopy>,
    config: &Settings,
    session: &mut Option<Session>,
    cache: &mut BTreeMap<String, Snapshot>,
    events: &Sender<Event>,
    revision: u64,
) -> anyhow::Result<()> {
    if session.is_none() {
        *session = Some(mail::connect(config)?);
    }
    let connection = session.as_mut().unwrap();
    let mut folders = mail::folders(connection)?;
    while let Some(copy) = copies.first_mut() {
        copy.confirm_delivery()?;
        let destination = mail::archive_sent(connection, &folders, &copy.raw)?;
        cache.remove(&destination);
        let _ = events.send(Event::InvalidateFolder(revision, destination.clone()));
        copy.finish()?;
        copies.remove(0);
        if let Ok(snapshot) = mail::snapshot(connection, &destination, true) {
            cache.insert(destination, snapshot.clone());
            let _ = events.send(Event::Cached(revision, snapshot));
        }
        folders = mail::folders(connection)?;
    }
    let _ = events.send(Event::Folders(revision, folders));
    Ok(())
}

#[derive(Default)]
pub struct NewMailTracker {
    watermark: Option<(u32, u32)>,
}
impl NewMailTracker {
    pub fn observe(&mut self, snapshot: &Snapshot) -> Vec<u32> {
        let count = match self.watermark {
            Some((validity, next)) if validity == snapshot.validity => snapshot
                .unseen_uids
                .iter()
                .filter(|uid| **uid >= next)
                .copied()
                .collect(),
            _ => Vec::new(),
        };
        // Mail can arrive between SELECT (UIDNEXT) and SEARCH/FETCH. Never notify
        // twice for a UID already observed in that same snapshot.
        let observed_next = snapshot
            .unseen_uids
            .iter()
            .copied()
            .chain(snapshot.headers.iter().map(|h| h.uid))
            .max()
            .map(|uid| uid.saturating_add(1))
            .unwrap_or(0)
            .max(snapshot.next_uid);
        let next = match self.watermark {
            Some((validity, previous)) if validity == snapshot.validity => {
                previous.max(observed_next)
            }
            _ => observed_next,
        };
        self.watermark = Some((snapshot.validity, next));
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snap(validity: u32, next_uid: u32, unseen: &[u32]) -> Snapshot {
        Snapshot {
            folder: "INBOX".into(),
            headers: vec![],
            unread: unseen.len(),
            total: 0,
            validity,
            next_uid,
            unseen_uids: unseen.to_vec(),
        }
    }
    #[test]
    fn notify_new_uids_even_when_unread_count_does_not_increase() {
        let mut t = NewMailTracker::default();
        assert_eq!(t.observe(&snap(1, 10, &[2, 3])).len(), 0);
        assert_eq!(t.observe(&snap(1, 11, &[3, 10])).len(), 1);
        assert_eq!(t.observe(&snap(1, 11, &[3, 10])).len(), 0);
        assert_eq!(t.observe(&snap(2, 30, &[28, 29])).len(), 0);
    }
    #[test]
    fn arrival_between_select_and_search_is_not_announced_twice() {
        let mut tracker = NewMailTracker::default();
        assert_eq!(tracker.observe(&snap(1, 10, &[2])).len(), 0);
        assert_eq!(tracker.observe(&snap(1, 10, &[2, 10])).len(), 1);
        assert_eq!(tracker.observe(&snap(1, 11, &[2, 10])).len(), 0);
    }
}
