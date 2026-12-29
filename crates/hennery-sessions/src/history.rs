//! The transcript index (the redesign's dynamic history): every item a
//! session's events ever made, numbered as it first appeared (its
//! `entry`), kept as it last stood. A page of the transcript is a range of
//! entries read back, not a fold of events, so it costs what it holds
//! whatever the turn's length; and a turn is never elided for its size.
//!
//! The index is derived, and built behind the events, never in their
//! transaction: `after_startup`'s task folds what each session's events
//! added, rung by the hub, newest session first at startup and every
//! `SCAN_EVERY`; a reader that needs a session whole first catches it up
//! (`Store::catch_up`). An error here is logged and tried again later, and
//! no event waits on it or is undone by it.
//!
//! The fold is `hennery_view`'s, windowed (`Fold::windowed_from`,
//! `Window::DEFAULT`): it holds a session's newest items only, reads an
//! older one back from `view_entries` when an event changes it, and goes
//! on from where it stood (`view_index_state`'s `fold_state`) after each
//! batch and each restart. Events are folded in `event_id` order, as a
//! page folds them: an event is stored applied or not and only ever
//! becomes unapplied in the transaction that stored it (`mark_unapplied`),
//! and the store's one writer gives ids in commit order, so every applied
//! event up to `indexed_to` is in. A late steering admission is the one
//! event that changes what came before it (a page shows the admitted
//! message at its attempt's place, `EVENTS_BETWEEN`): its group is folded
//! again and the session's `generation` moves on, so a cursor into it is
//! refused and the client reads afresh.
//!
//! Its tables are a schema component of their own (`COMPONENT`,
//! `hennery_kernel::db::migrate_component`): a binary from before it opens
//! the database as ever and leaves them be, and one from after rebuilds a
//! session whose `fold_version` is not its own. What the older binary
//! does meanwhile is caught up with afterwards: events it stored are
//! indexed (`indexed_to` is behind them), and the index of a session it
//! deleted, which it does not know to clear, is forgotten at the next
//! start (`Store::sweep_history`).

use crate::AppState;
use crate::store::Store;
use anyhow::Result;
use hennery_proto::rest::EventDto;
use hennery_view::api::PageTurn;
use hennery_view::{FOLD_VERSION, Fold, FoldState, Hydrate, Item, Window};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// The schema component (`schema_versions.component`).
pub const COMPONENT: &str = "history";

/// Its migrations: `view_index_state`, where each session's fold stands;
/// `view_entries`, its items (`item`: the item's JSON, deflated from
/// `PACK_MIN_BYTES` up, see `pack`), and on a group's first entry when its
/// turn ended (`ended_at`, from the `turn_ended` event: a page's turn
/// strip reads the index alone); `view_entry_events`, the events that
/// changed an entry from a later group than its own (a question answered
/// in a later turn), which a group's re-fold needs to put the entry back
/// as it stood: an entry's own group's events are found by the group.
pub const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE view_index_state (
        owner_id TEXT NOT NULL,
        session_id TEXT NOT NULL,
        fold_version INTEGER NOT NULL,
        generation INTEGER NOT NULL,
        indexed_to INTEGER NOT NULL,
        next_entry INTEGER NOT NULL,
        fold_state TEXT NOT NULL,
        PRIMARY KEY (owner_id, session_id));
    CREATE TABLE view_entries (
        owner_id TEXT NOT NULL,
        session_id TEXT NOT NULL,
        entry INTEGER NOT NULL,
        item_id TEXT NOT NULL,
        group_id TEXT NOT NULL,
        first_event_id INTEGER NOT NULL,
        version INTEGER NOT NULL,
        item BLOB NOT NULL,
        terminal_bytes BLOB,
        ended_at TEXT,
        PRIMARY KEY (owner_id, session_id, entry),
        UNIQUE (owner_id, session_id, item_id));
    CREATE INDEX view_entries_by_group ON view_entries(owner_id, session_id, group_id, entry);
    CREATE TABLE view_entry_events (
        event_id INTEGER NOT NULL REFERENCES events(event_id) ON DELETE CASCADE,
        entry INTEGER NOT NULL,
        owner_id TEXT NOT NULL,
        session_id TEXT NOT NULL,
        PRIMARY KEY (event_id, entry)) WITHOUT ROWID;
    CREATE INDEX view_entry_events_by_entry ON view_entry_events(owner_id, session_id, entry, event_id);
",
    "
    CREATE TABLE hat_history (
        owner_id TEXT NOT NULL,
        hat_id TEXT NOT NULL,
        entries_per_turn INTEGER NOT NULL CHECK (entries_per_turn BETWEEN 100 AND 100000),
        PRIMARY KEY (owner_id, hat_id),
        FOREIGN KEY (hat_id, owner_id) REFERENCES hats(id, owner_id) ON DELETE CASCADE);
",
    // The admissions the entries account for (`IndexState::admitted_to`):
    // an index from before this column reads 0 and folds a late admission's
    // group again once, then remembers.
    "ALTER TABLE view_index_state ADD COLUMN admitted_to INTEGER NOT NULL DEFAULT 0;",
];

/// The least and the most a hat's history limit can be
/// (`hat_history.entries_per_turn`, as the table's check has it).
pub const HISTORY_LIMIT_MIN: i64 = 100;
pub const HISTORY_LIMIT_MAX: i64 = 100_000;

/// What `Store::set_hat_history` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HatHistoryChange {
    /// Stored: the limit as it stands.
    Done(Option<i64>),
    /// No such hat of the owner's.
    NotFound,
    /// A limit outside `HISTORY_LIMIT_MIN..=HISTORY_LIMIT_MAX`.
    Invalid,
}

/// Events folded under one hold of the store's lock: the writers get it
/// back between batches, and a batch's fold holds this many events at
/// most.
pub const BATCH: u32 = 500;
/// How often the task looks for a session the hub did not ring for (one
/// it rang for while the receiver lagged, or whose index predates this
/// version), besides at startup.
pub const SCAN_EVERY: Duration = Duration::from_secs(30);
/// How long a session whose indexing failed is left alone before the task
/// tries it again.
pub const RETRY_AFTER: Duration = Duration::from_secs(60);
/// How long after a session's index was reset and built again (it could
/// not be read back) a second such failure is the session's, and not
/// another rebuild: the scan, a page and `session_read` would otherwise
/// rebuild the same index on every try, and the sessions behind it
/// would wait for ever.
pub const REBUILD_AGAIN_AFTER: Duration = Duration::from_secs(3600);
/// The event that ends a session (plan 9a): it makes no item.
const SESSION_DELETED: &str = "session_deleted";
/// The events that end a turn: their time is the group's `ended_at`.
const TURN_ENDED: [&str; 2] = ["turn_ended", "turn_ended_synthesized"];
/// The most of a turn's prompt its strip shows (`PageTurn::text`).
pub const TURN_TEXT_MAX_BYTES: usize = 240;
/// An item's JSON of this many bytes or more is stored deflated (`pack`);
/// a smaller one as text, where deflate's overhead would eat the gain.
pub const PACK_MIN_BYTES: usize = 256;
/// The most an item's JSON may unpack to: items are capped by the fold
/// (`cap`), so this is only against a row that is not one.
const UNPACK_MAX_BYTES: u64 = 64 << 20;

/// An item's JSON as `view_entries.item` stores it: text under
/// `PACK_MIN_BYTES`, deflate (fast) from there, where the tool output
/// held twice (`content` and `output`) and the keys go away. One of
/// `UNPACK_MAX_BYTES` or more is refused (`Corrupt`): `unpack` could not
/// give it back whole.
fn pack(text: &str, id: &str) -> Result<rusqlite::types::Value> {
    use std::io::Write;
    if text.len() as u64 >= UNPACK_MAX_BYTES {
        return Err(Corrupt(format!(
            "the entry of {id} is {} bytes, past what is stored",
            text.len()
        ))
        .into());
    }
    if text.len() < PACK_MIN_BYTES {
        return Ok(rusqlite::types::Value::Text(text.to_string()));
    }
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::with_capacity(text.len() / 3), flate2::Compression::fast());
    // Writing to a Vec cannot fail.
    encoder.write_all(text.as_bytes()).expect("deflate into memory");
    Ok(rusqlite::types::Value::Blob(
        encoder.finish().expect("deflate into memory"),
    ))
}

/// `pack` undone: an item's JSON from its stored value. A value that is
/// neither text nor deflate is `Corrupt`, as is one that inflates to
/// `UNPACK_MAX_BYTES` or more: never cut and given back as if whole.
fn unpack(value: rusqlite::types::Value, id: &str) -> Result<String> {
    use std::io::Read;
    match value {
        rusqlite::types::Value::Text(text) => Ok(text),
        rusqlite::types::Value::Blob(bytes) => {
            let mut text = String::new();
            flate2::read::DeflateDecoder::new(bytes.as_slice())
                .take(UNPACK_MAX_BYTES)
                .read_to_string(&mut text)
                .map_err(|err| Corrupt(format!("the entry of {id} does not inflate: {err}")))?;
            if text.len() as u64 >= UNPACK_MAX_BYTES {
                return Err(Corrupt(format!("the entry of {id} inflates past what is stored")).into());
            }
            Ok(text)
        }
        other => Err(Corrupt(format!("the entry of {id} is {other:?}, not text or bytes")).into()),
    }
}

/// The fold's `answerable` input: none. A question's `answerable` is the
/// reader's overlay, as for a page (`view::overlay`).
fn unanswerable(_: &str) -> bool {
    false
}

/// Where a session's index stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexState {
    pub fold_version: i64,
    /// Moves on whenever entries are renumbered or rebuilt: a cursor
    /// carries it, and one from another generation is refused.
    pub generation: i64,
    /// Every applied event up to it is folded in.
    pub indexed_to: i64,
    /// Every steering admission (`user_steering` with a `display_at`) up
    /// to this event is shown where its attempt was: the entries up to
    /// `indexed_to` were folded with the admissions up to here in place.
    /// An admission past it whose place is folded already folds its
    /// group again (`refold_group_in`), which sets this to the revision
    /// the group was folded again under, so the same admission, met
    /// again a batch later, is known to be in and folds nothing twice.
    pub admitted_to: i64,
    /// The number the next new item gets: entries so far are 1 to one
    /// less.
    pub next_entry: i64,
    pub fold_state: FoldState,
}

/// What one `index_session` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Events folded.
    pub folded: u32,
    /// Every applied event of the session is in.
    pub done: bool,
    pub generation: i64,
    /// Every applied event up to it is in, after this.
    pub indexed_to: i64,
}

/// A hat's history limit (`hat_history`): how many entries of one turn
/// the transcript loads by itself in the hat's sessions. The limit is the
/// client's: the index keeps every entry and a page serves what is asked.
impl Store {
    /// The hat's limit: `None` for no hat of the owner's by that id,
    /// `Some(None)` for a hat without a limit (the default).
    pub fn hat_history(&self, hat_id: &str) -> Result<Option<Option<i64>>> {
        let conn = self.conn();
        let owner = self.owner_id();
        let known: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM hats WHERE id = ?1 AND owner_id = ?2)",
            params![hat_id, owner],
            |r| r.get(0),
        )?;
        if !known {
            return Ok(None);
        }
        let limit = conn
            .query_row(
                "SELECT entries_per_turn FROM hat_history WHERE owner_id = ?1 AND hat_id = ?2",
                params![owner, hat_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(Some(limit))
    }

    /// Set the hat's limit, or clear it with `None`.
    pub fn set_hat_history(&self, hat_id: &str, limit: Option<i64>) -> Result<HatHistoryChange> {
        if limit.is_some_and(|limit| !(HISTORY_LIMIT_MIN..=HISTORY_LIMIT_MAX).contains(&limit)) {
            return Ok(HatHistoryChange::Invalid);
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let owner = self.owner_id();
        let known: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM hats WHERE id = ?1 AND owner_id = ?2)",
            params![hat_id, owner],
            |r| r.get(0),
        )?;
        if !known {
            return Ok(HatHistoryChange::NotFound);
        }
        match limit {
            Some(limit) => tx.execute(
                "INSERT INTO hat_history(owner_id, hat_id, entries_per_turn) VALUES (?1, ?2, ?3)
                 ON CONFLICT(owner_id, hat_id) DO UPDATE SET entries_per_turn = excluded.entries_per_turn",
                params![owner, hat_id, limit],
            )?,
            None => tx.execute(
                "DELETE FROM hat_history WHERE owner_id = ?1 AND hat_id = ?2",
                params![owner, hat_id],
            )?,
        };
        tx.commit()?;
        Ok(HatHistoryChange::Done(limit))
    }

    /// Every hat's limit, by hat id: the hats without one are not here.
    pub fn hat_history_limits(&self) -> Result<HashMap<String, i64>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT hat_id, entries_per_turn FROM hat_history WHERE owner_id = ?1")?;
        let rows = stmt.query_map([self.owner_id()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
    }

    /// The limit of the session's hat, on `conn`: what an entry page tells.
    pub(crate) fn session_history_limit_in(&self, conn: &Connection, session_id: &str) -> Result<Option<i64>> {
        let owner = self.owner_id();
        Ok(conn
            .query_row(
                "SELECT h.entries_per_turn FROM sessions s
                 JOIN hat_history h ON h.owner_id = ?2 AND h.hat_id = s.hat_id
                 WHERE s.id = ?1 AND s.owner_id = ?2",
                params![session_id, owner],
                |r| r.get(0),
            )
            .optional()?)
    }
}

/// The entries `rows` gives, in its order: at most `limit`, and no more
/// than hold within `budget` bytes of stored item text (the first
/// always); read a row at a time, stopping at the first that does not
/// fit, so a page costs what it holds. Whether a row was left beyond them.
fn read_entries(mut rows: rusqlite::Rows<'_>, limit: u32, budget: usize) -> Result<(Vec<Entry>, bool)> {
    let mut out: Vec<Entry> = Vec::new();
    let mut bytes = 0;
    while let Some(row) = rows.next()? {
        if out.len() >= limit as usize {
            return Ok((out, true));
        }
        let (entry, group_id, item): (i64, String, rusqlite::types::Value) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let item = unpack(item, &format!("#{entry}"))?;
        if !out.is_empty() && bytes + item.len() > budget {
            return Ok((out, true));
        }
        bytes += item.len();
        out.push(Entry {
            entry,
            group_id,
            item: parse_item(&item, &format!("#{entry}"))?,
        });
    }
    Ok((out, false))
}

/// An entry as read back: its item and its number.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub entry: i64,
    pub group_id: String,
    pub item: Item,
}

/// An item as the index last wrote it (`Store::indexed_item`).
#[derive(Debug, Clone, PartialEq)]
pub struct IndexedItem {
    pub entry: i64,
    pub group: String,
    /// The event that made it.
    pub first_event_id: i64,
    pub item: Item,
    pub terminal_bytes: Vec<u8>,
}

/// An index row that cannot be read back (a fold state or an item that
/// does not parse): the session's index is rebuilt from its events
/// (`Store::reset_index`), where any other error is tried again later.
#[derive(Debug)]
pub struct Corrupt(pub String);

impl std::fmt::Display for Corrupt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Corrupt {}

/// Whether the error is an index row that cannot be read back.
pub fn is_corrupt(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| cause.downcast_ref::<Corrupt>().is_some())
}

/// The fold's `Hydrate` over the index: an item the window let go, as the
/// index last wrote it, with a terminal's bytes. The fold's hook cannot
/// fail, so a read that does is kept (`failed`) and the item is withheld;
/// the batch checks after each event and gives up with the error, rolling
/// back, rather than fold the item again from nothing and write that over
/// the good entry.
struct Indexed<'a> {
    tx: &'a Transaction<'a>,
    owner: &'a str,
    session: &'a str,
    failed: Rc<RefCell<Option<anyhow::Error>>>,
}

impl Hydrate for Indexed<'_> {
    fn hydrate(&self, id: &str) -> Option<(Item, Vec<u8>)> {
        match entry_item(self.tx, self.owner, self.session, id) {
            Ok(kept) => kept,
            Err(err) => {
                let mut failed = self.failed.borrow_mut();
                if failed.is_none() {
                    *failed = Some(err.context(format!("reading the entry of {id} back")));
                }
                None
            }
        }
    }
}

/// What a group's re-fold keeps of the items its window let go: the
/// wanted ones as they last stood (the answer), and no other. An item let
/// go that the group's own events address again is made anew under its
/// own id, which, not wanted, nothing keeps and nothing reads: the
/// memory is the window and the wanted items, whatever the turn's length.
#[derive(Clone)]
struct Memory(Rc<MemoryInner>);

struct MemoryInner {
    kept: RefCell<Kept>,
    wanted: HashSet<String>,
    /// The most items held at once: the window's and the kept.
    peak: std::cell::Cell<usize>,
}

impl Memory {
    fn new(wanted: HashSet<String>) -> Self {
        Self(Rc::new(MemoryInner {
            kept: RefCell::new(HashMap::new()),
            wanted,
            peak: std::cell::Cell::new(0),
        }))
    }
}

/// Items by id, each with its terminal bytes.
type Kept = HashMap<String, (Item, Vec<u8>)>;

impl Hydrate for Memory {
    fn hydrate(&self, id: &str) -> Option<(Item, Vec<u8>)> {
        self.0.kept.borrow().get(id).cloned()
    }
}

fn entry_item(tx: &Connection, owner: &str, session: &str, id: &str) -> Result<Option<(Item, Vec<u8>)>> {
    let row: Option<(rusqlite::types::Value, Option<Vec<u8>>)> = tx
        .query_row(
            "SELECT item, terminal_bytes FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND item_id = ?3",
            params![owner, session, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        Some((item, bytes)) => Ok(Some((parse_item(&unpack(item, id)?, id)?, bytes.unwrap_or_default()))),
        None => Ok(None),
    }
}

/// An entry's item from its stored text; one that does not parse is
/// `Corrupt`.
fn parse_item(text: &str, id: &str) -> Result<Item> {
    serde_json::from_str(text).map_err(|err| Corrupt(format!("the entry of {id} does not parse: {err}")).into())
}

fn entry_number(tx: &Connection, owner: &str, session: &str, id: &str) -> Result<Option<i64>> {
    Ok(entry_row(tx, owner, session, id)?.map(|(entry, _)| entry))
}

/// The entry and the group of the session's item `id`, if indexed.
fn entry_row(tx: &Connection, owner: &str, session: &str, id: &str) -> Result<Option<(i64, String)>> {
    Ok(tx
        .query_row(
            "SELECT entry, group_id FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND item_id = ?3",
            params![owner, session, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

fn state_in(tx: &Connection, owner: &str, session: &str) -> Result<Option<IndexState>> {
    let row: Option<(i64, i64, i64, i64, i64, String)> = tx
        .query_row(
            "SELECT fold_version, generation, indexed_to, admitted_to, next_entry, fold_state FROM view_index_state
             WHERE owner_id = ?1 AND session_id = ?2",
            params![owner, session],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()?;
    Ok(match row {
        Some((fold_version, generation, indexed_to, admitted_to, next_entry, fold_state)) => Some(IndexState {
            fold_version,
            generation,
            indexed_to,
            admitted_to,
            next_entry,
            fold_state: serde_json::from_str(&fold_state)
                .map_err(|err| Corrupt(format!("the index's fold state of {session} does not parse: {err}")))?,
        }),
        None => None,
    })
}

fn write_state(tx: &Connection, owner: &str, session: &str, state: &IndexState) -> Result<()> {
    tx.execute(
        "INSERT INTO view_index_state(owner_id, session_id, fold_version, generation, indexed_to, admitted_to, next_entry, fold_state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(owner_id, session_id) DO UPDATE SET fold_version = excluded.fold_version,
             generation = excluded.generation, indexed_to = excluded.indexed_to, admitted_to = excluded.admitted_to,
             next_entry = excluded.next_entry, fold_state = excluded.fold_state",
        params![
            owner,
            session,
            state.fold_version,
            state.generation,
            state.indexed_to,
            state.admitted_to,
            state.next_entry,
            serde_json::to_string(&state.fold_state)?
        ],
    )?;
    Ok(())
}

/// Forget a session's entries, keeping its generation count: what a
/// delete and a rebuild both do.
fn clear_entries(tx: &Connection, owner: &str, session: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM view_entry_events WHERE owner_id = ?1 AND session_id = ?2",
        params![owner, session],
    )?;
    tx.execute(
        "DELETE FROM view_entries WHERE owner_id = ?1 AND session_id = ?2",
        params![owner, session],
    )?;
    Ok(())
}

/// Forget the session's index and start it over under the next
/// generation, in the caller's transaction (`Store::reset_index`; the
/// collector, when a root learnt late changes how stored updates read).
/// Its generation is read on its own, so a state whose fold state does
/// not parse still moves on.
pub(crate) fn reset_index_in(tx: &Connection, owner: &str, session: &str) -> Result<()> {
    let generation: i64 = tx
        .query_row(
            "SELECT generation FROM view_index_state WHERE owner_id = ?1 AND session_id = ?2",
            params![owner, session],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    clear_entries(tx, owner, session)?;
    write_state(
        tx,
        owner,
        session,
        &IndexState {
            fold_version: i64::from(FOLD_VERSION),
            generation: generation + 1,
            indexed_to: 0,
            admitted_to: 0,
            next_entry: 1,
            fold_state: FoldState::default(),
        },
    )
}

/// What indexing a session that is not `indexable_in` comes to.
const NOT_INDEXED: Progress = Progress {
    folded: 0,
    done: true,
    generation: 0,
    indexed_to: 0,
};

/// Whether the session is the owner's and no tombstone.
fn indexable_in(tx: &Connection, owner: &str, session: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = ?1 AND owner_id = ?2 AND lifecycle <> 'deleted')",
        params![session, owner],
        |r| r.get(0),
    )?)
}

/// The session's greatest applied event id, 0 for none.
fn revision_in(tx: &Connection, owner: &str, session: &str) -> Result<i64> {
    Ok(tx
        .query_row(
            "SELECT event_id FROM events WHERE session_id = ?1 AND applied = 1 AND owner_id = ?2
             ORDER BY event_id DESC LIMIT 1",
            params![session, owner],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

impl Store {
    /// The component's migrations, at `open`: after the store's own, which
    /// make `events`.
    pub(crate) fn migrate_history(conn: &mut Connection) -> Result<()> {
        hennery_kernel::db::migrate_component(conn, COMPONENT, MIGRATIONS)
    }

    /// At `open`, after the migrations: forget the index of every session
    /// that is deleted or gone. A binary from before the component,
    /// deleting a session, leaves its entries behind (the cascade from
    /// `events` clears `view_entry_events` only), so after a return to an
    /// older version and back, a deleted session's transcript would still
    /// be in the database until this.
    pub(crate) fn sweep_history(conn: &mut Connection, owner: &str) -> Result<()> {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let orphans: Vec<String> = tx
            .prepare(
                "SELECT DISTINCT session_id FROM (
                     SELECT session_id FROM view_index_state WHERE owner_id = ?1
                     UNION SELECT session_id FROM view_entries WHERE owner_id = ?1
                     UNION SELECT session_id FROM view_entry_events WHERE owner_id = ?1)
                 WHERE session_id NOT IN (SELECT id FROM sessions WHERE owner_id = ?1 AND lifecycle <> 'deleted')",
            )?
            .query_map([owner], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for session in &orphans {
            Self::delete_history_in(&tx, owner, session)?;
        }
        if !orphans.is_empty() {
            tracing::info!(
                sessions = orphans.len(),
                "forgot the transcript index of deleted sessions"
            );
        }
        tx.commit()?;
        Ok(())
    }

    /// The session's part of a delete, on its transaction, before its
    /// events go.
    pub(crate) fn delete_history_in(tx: &Transaction<'_>, owner: &str, session: &str) -> Result<()> {
        clear_entries(tx, owner, session)?;
        tx.execute(
            "DELETE FROM view_index_state WHERE owner_id = ?1 AND session_id = ?2",
            params![owner, session],
        )?;
        Ok(())
    }

    /// Forget the session's index and start it over under the next
    /// generation: for an index that cannot be read back (`Corrupt`).
    /// Its generation is read on its own, so a state whose fold state
    /// does not parse still moves on.
    pub fn reset_index(&self, session_id: &str) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        reset_index_in(&tx, self.owner_id(), session_id)?;
        tx.commit()?;
        Ok(())
    }

    /// The generation of the session's index, for an item page's and the
    /// item stream's epoch: a session with no index yet gets its state
    /// row here, at generation 1 with nothing folded, so the first build
    /// is no change of generation and a root learnt late before it
    /// (`reset_index_in`) is one.
    ///
    /// Every page and every resume asks, so the write lock is taken only
    /// to make a missing row, and the row looked for again under it: what
    /// another connection made or reset meanwhile stands.
    pub fn index_generation(&self, session_id: &str) -> Result<i64> {
        self.index_generation_between(session_id, || {})
    }

    /// `index_generation`, with `between` run after a row was found
    /// missing and before the write lock is asked for.
    fn index_generation_between(&self, session_id: &str, between: impl FnOnce()) -> Result<i64> {
        let mut conn = self.conn();
        if let Some(state) = state_in(&conn, self.owner_id(), session_id)? {
            return Ok(state.generation);
        }
        between();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let generation = match state_in(&tx, self.owner_id(), session_id)? {
            Some(state) => state.generation,
            None => {
                write_state(
                    &tx,
                    self.owner_id(),
                    session_id,
                    &IndexState {
                        fold_version: i64::from(FOLD_VERSION),
                        generation: 1,
                        indexed_to: 0,
                        admitted_to: 0,
                        next_entry: 1,
                        fold_state: FoldState::default(),
                    },
                )?;
                1
            }
        };
        tx.commit()?;
        Ok(generation)
    }

    /// Whether the session's index is still of `generation`, for a reader
    /// of history that read it first. A generation only goes up; a session
    /// deleted meanwhile has none, and is its reader's to tell. Reads
    /// alone, making no row.
    pub(crate) fn index_generation_stands(&self, session_id: &str, generation: i64) -> Result<bool> {
        Ok(self
            .index_state(session_id)?
            .is_none_or(|state| state.generation == generation))
    }

    /// Where the session's index stands; `None` before its first batch.
    pub fn index_state(&self, session_id: &str) -> Result<Option<IndexState>> {
        self.index_state_in(&self.conn(), session_id)
    }

    pub(crate) fn index_state_in(&self, conn: &Connection, session_id: &str) -> Result<Option<IndexState>> {
        state_in(conn, self.owner_id(), session_id)
    }

    /// Fold up to `budget` of the session's events the index lacks, in one
    /// transaction. A session that is not the owner's, or a tombstone, is
    /// done at once with nothing folded. So is one with every event in,
    /// and that is found by reading alone: the write lock is taken only
    /// when there is something to write.
    pub fn index_session(&self, session_id: &str, budget: u32) -> Result<Progress> {
        let mut conn = self.conn();
        let read = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
        if let Some(progress) = self.nothing_to_index_in(&read, session_id)? {
            return Ok(progress);
        }
        // Ended before the write begins, which looks at everything again.
        drop(read);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let progress = self.index_in(&tx, session_id, budget)?;
        tx.commit()?;
        Ok(progress)
    }

    /// Fold every event of the session the index lacks, a batch at a time,
    /// the writers getting the store back between batches: what a reader
    /// does before a page.
    pub fn catch_up(&self, session_id: &str) -> Result<Progress> {
        self.catch_up_within(session_id, Duration::MAX)
    }

    /// `catch_up` that gives up once `time` has passed, after the batch
    /// under way: the progress so far, `done` false, and the caller
    /// decides (a page answers that the index is being built).
    pub fn catch_up_within(&self, session_id: &str, time: Duration) -> Result<Progress> {
        let started = Instant::now();
        loop {
            let progress = self.index_session(session_id, BATCH)?;
            if progress.done || started.elapsed() >= time {
                return Ok(progress);
            }
        }
    }

    /// The session most recently active whose index is behind or from
    /// another fold version, none of `skip`; `None` when every session is
    /// in.
    pub fn next_to_index(&self, skip: &[String]) -> Result<Option<String>> {
        let conn = self.conn();
        let skipped = serde_json::to_string(skip)?;
        Ok(conn
            .query_row(
                "SELECT s.id FROM sessions s
                 LEFT JOIN view_index_state v ON v.owner_id = s.owner_id AND v.session_id = s.id
                 WHERE s.owner_id = ?1 AND s.lifecycle <> 'deleted'
                   AND s.id NOT IN (SELECT value FROM json_each(?3))
                   AND (v.session_id IS NULL OR v.fold_version <> ?2
                        OR v.indexed_to < (SELECT COALESCE(MAX(e.event_id), 0) FROM events e
                                           WHERE e.session_id = s.id AND e.owner_id = s.owner_id AND e.applied = 1))
                 ORDER BY s.last_event_at DESC, s.id DESC LIMIT 1",
                params![self.owner_id(), i64::from(FOLD_VERSION), skipped],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// What `index_in` would answer without writing anything: the session
    /// is not the owner's, or is a tombstone, or its index is of this fold
    /// version and holds every applied event. `None` when there is
    /// something to write, a missing state row included.
    fn nothing_to_index_in(&self, tx: &Transaction<'_>, session: &str) -> Result<Option<Progress>> {
        let owner = self.owner_id();
        if !indexable_in(tx, owner, session)? {
            return Ok(Some(NOT_INDEXED));
        }
        let Some(state) = state_in(tx, owner, session)? else {
            return Ok(None);
        };
        let done =
            state.fold_version == i64::from(FOLD_VERSION) && state.indexed_to >= revision_in(tx, owner, session)?;
        Ok(done.then_some(Progress {
            folded: 0,
            done: true,
            generation: state.generation,
            indexed_to: state.indexed_to,
        }))
    }

    fn index_in(&self, tx: &Transaction<'_>, session: &str, budget: u32) -> Result<Progress> {
        let owner = self.owner_id();
        if !indexable_in(tx, owner, session)? {
            return Ok(NOT_INDEXED);
        }
        let revision = revision_in(tx, owner, session)?;
        let mut state = match state_in(tx, owner, session)? {
            Some(state) if state.fold_version == i64::from(FOLD_VERSION) => state,
            Some(stale) => {
                // Another fold version's entries: all of them again, under
                // a new generation.
                clear_entries(tx, owner, session)?;
                IndexState {
                    fold_version: i64::from(FOLD_VERSION),
                    generation: stale.generation + 1,
                    indexed_to: 0,
                    admitted_to: 0,
                    next_entry: 1,
                    fold_state: FoldState::default(),
                }
            }
            None => IndexState {
                fold_version: i64::from(FOLD_VERSION),
                generation: 1,
                indexed_to: 0,
                admitted_to: 0,
                next_entry: 1,
                fold_state: FoldState::default(),
            },
        };
        if state.indexed_to >= revision {
            write_state(tx, owner, session, &state)?;
            return Ok(Progress {
                folded: 0,
                done: true,
                generation: state.generation,
                indexed_to: state.indexed_to,
            });
        }
        if state.indexed_to == 0 {
            // A generation's start: every batch of it reads with the
            // admissions up to at least this revision in place.
            state.admitted_to = revision;
        }
        let events = self.view_events_between_in(tx, session, state.indexed_to, revision, budget, revision)?;
        let folded = events.len() as u32;
        let failed = Rc::new(RefCell::new(None));
        let hydrate = Indexed {
            tx,
            owner,
            session,
            failed: failed.clone(),
        };
        let mut fold = Fold::windowed_from(Window::DEFAULT, hydrate, state.fold_state.clone());
        // Each item's number and group, and for one made in this batch,
        // the event that made it.
        let mut numbers: HashMap<String, (i64, String)> = HashMap::new();
        let mut made: HashMap<i64, i64> = HashMap::new();
        // The events that changed an entry of an earlier group than
        // their own (`view_entry_events`).
        let mut touched: Vec<(i64, i64)> = Vec::new();
        // The turns that ended in this batch, with when.
        let mut ended: Vec<(String, String)> = Vec::new();
        let before = state.indexed_to;
        let mut last = state.indexed_to;
        let mut refold_from = None;
        for event in &events {
            if event.kind == "steering_history_changed" {
                // A late admission: a page shows its message at the
                // attempt's place. If that place is already folded without
                // it (the admission is past `admitted_to`), the group is
                // folded again from its start; if not, this batch's read,
                // or the one that folded the place, showed it admitted.
                if let Some(at) = event.body.get("display_at").and_then(serde_json::Value::as_i64)
                    && at <= state.indexed_to
                    && event.event_id > state.admitted_to
                {
                    refold_from = Some(at);
                    break;
                }
                last = event.event_id;
                continue;
            }
            if event.kind == SESSION_DELETED {
                last = event.event_id;
                continue;
            }
            if TURN_ENDED.contains(&event.kind.as_str())
                && let Some(turn_id) = event.body.get("turn_id").and_then(serde_json::Value::as_str)
            {
                ended.push((hennery_view::group_key(event.event_id, Some(turn_id)), event.ts.clone()));
            }
            fold.apply(event, &unanswerable);
            if let Some(err) = failed.borrow_mut().take() {
                return Err(err.context(format!("indexing event {} of {session}", event.event_id)));
            }
            let current = fold.turn().unwrap_or(hennery_view::fold::PREAMBLE);
            for id in fold.touched() {
                let (entry, group) = match numbers.get(id) {
                    Some(known) => known.clone(),
                    None => match entry_row(tx, owner, session, id)? {
                        Some(row) => row,
                        None => {
                            let entry = state.next_entry;
                            state.next_entry += 1;
                            made.insert(entry, event.event_id);
                            (entry, current.to_string())
                        }
                    },
                };
                if group != current {
                    touched.push((event.event_id, entry));
                }
                numbers.insert(id.clone(), (entry, group));
            }
            last = event.event_id;
        }
        for (item, bytes) in fold.drain() {
            let entry = match numbers.get(&item.id) {
                Some((entry, _)) => *entry,
                None => entry_number(tx, owner, session, &item.id)?
                    .ok_or_else(|| Corrupt(format!("entry {} handed out but never touched", item.id)))?,
            };
            let group = item
                .turn_id
                .clone()
                .unwrap_or_else(|| hennery_view::fold::PREAMBLE.to_string());
            let first = made.get(&entry).copied().unwrap_or(item.version);
            let bytes = (!bytes.is_empty()).then_some(bytes);
            tx.execute(
                "INSERT INTO view_entries(owner_id, session_id, entry, item_id, group_id, first_event_id, version, item, terminal_bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(owner_id, session_id, item_id) DO UPDATE SET
                     version = excluded.version, item = excluded.item, terminal_bytes = excluded.terminal_bytes",
                params![
                    owner,
                    session,
                    entry,
                    item.id,
                    group,
                    first,
                    item.version,
                    pack(&serde_json::to_string(&item)?, &item.id)?,
                    bytes
                ],
            )?;
        }
        for (group, ts) in &ended {
            tx.execute(
                "UPDATE view_entries SET ended_at = ?4 WHERE owner_id = ?1 AND session_id = ?2 AND group_id = ?3
                 AND entry = (SELECT MIN(entry) FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND group_id = ?3)",
                params![owner, session, group, ts],
            )?;
        }
        touched.sort_unstable();
        touched.dedup();
        {
            let mut insert = tx.prepare_cached(
                "INSERT OR IGNORE INTO view_entry_events(event_id, entry, owner_id, session_id) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (event_id, entry) in &touched {
                insert.execute(params![event_id, entry, owner, session])?;
            }
        }
        state.indexed_to = last;
        state.fold_state = fold.state();
        write_state(tx, owner, session, &state)?;
        if let Some(at) = refold_from {
            // Every admission not yet accounted for whose place is folded
            // without it, not only the first met: the re-fold starts at
            // the earliest of their places, since `admitted_to` moves
            // past all of them (an admission of an earlier turn met after
            // one of a later turn would never be folded in otherwise).
            let earliest: Option<i64> = tx.query_row(
                "SELECT MIN(json_extract(body, '$.display_at')) FROM events
                 WHERE owner_id = ?1 AND session_id = ?2 AND kind = 'user_steering' AND applied = 1
                 AND event_id > ?3 AND event_id <= ?4 AND json_extract(body, '$.display_at') <= ?5",
                params![owner, session, state.admitted_to, revision, before],
                |r| r.get(0),
            )?;
            let at = earliest.map_or(at, |earliest| earliest.min(at));
            self.refold_group_in(tx, session, at, revision, &mut state)?;
            return Ok(Progress {
                folded,
                done: false,
                generation: state.generation,
                indexed_to: state.indexed_to,
            });
        }
        Ok(Progress {
            folded,
            done: last >= revision,
            generation: state.generation,
            indexed_to: last,
        })
    }

    /// Fold again the group that holds the event at `at`, where a late
    /// admission now shows: its entries go (they are the newest, so the
    /// numbering stays dense), an older entry it changed goes back to how
    /// it stood before the group (folded from its own events), and the
    /// index resumes at the group's start under a new generation, with
    /// the admissions up to `revision` (the horizon the batches read
    /// with) known to be in place.
    fn refold_group_in(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        at: i64,
        revision: i64,
        state: &mut IndexState,
    ) -> Result<()> {
        let owner = self.owner_id();
        let start: i64 = tx
            .query_row(
                "SELECT event_id FROM events WHERE session_id = ?1 AND owner_id = ?2 AND kind = 'user_turn'
                 AND applied = 1 AND event_id < ?3 ORDER BY event_id DESC LIMIT 1",
                params![session, owner, at],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        tx.execute(
            "DELETE FROM view_entry_events WHERE owner_id = ?1 AND session_id = ?2 AND entry IN
                 (SELECT entry FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND first_event_id >= ?3)",
            params![owner, session, start],
        )?;
        tx.execute(
            "DELETE FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND first_event_id >= ?3",
            params![owner, session, start],
        )?;
        // The entries of earlier groups the group changed, by their own
        // group: each group's events are read and folded once, for every
        // entry of it that changed.
        let mut changed: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
        for row in tx
            .prepare(
                "SELECT entry, item_id, group_id FROM view_entries WHERE owner_id = ?1 AND session_id = ?2
                 AND first_event_id < ?3 AND version >= ?3",
            )?
            .query_map(params![owner, session, start], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?
        {
            let (entry, item_id, group) = row?;
            changed.entry(group).or_default().push((entry, item_id));
        }
        for (group, wanted) in changed {
            // The entries as they stood before the group.
            let (mut found, _) = self.items_before_in(tx, session, &group, &wanted, start)?;
            for (entry, item_id) in wanted {
                match found.remove(&item_id) {
                    Some((item, bytes)) => {
                        let bytes = (!bytes.is_empty()).then_some(bytes);
                        tx.execute(
                            "UPDATE view_entries SET version = ?4, item = ?5, terminal_bytes = ?6
                             WHERE owner_id = ?1 AND session_id = ?2 AND entry = ?3",
                            params![
                                owner,
                                session,
                                entry,
                                item.version,
                                pack(&serde_json::to_string(&item)?, &item.id)?,
                                bytes
                            ],
                        )?;
                    }
                    None => {
                        tx.execute(
                            "DELETE FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND entry = ?3",
                            params![owner, session, entry],
                        )?;
                    }
                }
                tx.execute(
                    "DELETE FROM view_entry_events WHERE owner_id = ?1 AND session_id = ?2 AND entry = ?3 AND event_id >= ?4",
                    params![owner, session, entry, start],
                )?;
            }
        }
        let next: i64 = tx.query_row(
            "SELECT COALESCE(MAX(entry), 0) + 1 FROM view_entries WHERE owner_id = ?1 AND session_id = ?2",
            params![owner, session],
            |r| r.get(0),
        )?;
        state.generation += 1;
        state.indexed_to = (start - 1).max(0);
        state.admitted_to = revision;
        state.next_entry = next;
        state.fold_state = FoldState::default();
        write_state(tx, owner, session, state)
    }

    /// The session's entries before `before` (every one with no bound),
    /// newest first, at most `limit`.
    pub fn entries_before(&self, session_id: &str, before: Option<i64>, limit: u32) -> Result<Vec<Entry>> {
        Ok(self
            .entries_before_in(&self.conn(), session_id, before, limit, usize::MAX)?
            .0)
    }

    /// The session's entries before `before`, newest first: at most
    /// `limit`, and no more than hold within `budget` bytes of stored
    /// item text (the newest always). They are read a row at a time and
    /// the read stops at the first row that does not fit, so a page costs
    /// what it holds, not `limit` entries. Whether an entry was left
    /// beyond them.
    pub(crate) fn entries_before_in(
        &self,
        conn: &Connection,
        session_id: &str,
        before: Option<i64>,
        limit: u32,
        budget: usize,
    ) -> Result<(Vec<Entry>, bool)> {
        let mut stmt = conn.prepare(
            "SELECT entry, group_id, item FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND entry < ?3
             ORDER BY entry DESC",
        )?;
        let rows = stmt.query(params![self.owner_id(), session_id, before.unwrap_or(i64::MAX)])?;
        read_entries(rows, limit, budget)
    }

    /// The session's entries from `from` on, oldest first: at most
    /// `limit`, within `budget` bytes as `entries_before_in` (the oldest
    /// always), and whether an entry exists before `from`. The way to a
    /// session's start without walking back to it: its first message.
    pub(crate) fn entries_from_in(
        &self,
        conn: &Connection,
        session_id: &str,
        from: i64,
        limit: u32,
        budget: usize,
    ) -> Result<(Vec<Entry>, bool)> {
        let owner = self.owner_id();
        let older: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND entry < ?3)",
            params![owner, session_id, from],
            |r| r.get(0),
        )?;
        let mut stmt = conn.prepare(
            "SELECT entry, group_id, item FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND entry >= ?3
             ORDER BY entry ASC",
        )?;
        let rows = stmt.query(params![owner, session_id, from])?;
        let (entries, _) = read_entries(rows, limit, budget)?;
        Ok((entries, older))
    }

    /// The session's item `item_id` as the index last wrote it, with a
    /// terminal's bytes and the event that made it: what a stream's fold
    /// reads back.
    pub fn indexed_item(&self, session_id: &str, item_id: &str) -> Result<Option<IndexedItem>> {
        let conn = self.conn();
        let owner = self.owner_id();
        let row = conn
            .query_row(
                "SELECT entry, group_id, first_event_id, item, terminal_bytes FROM view_entries
                 WHERE owner_id = ?1 AND session_id = ?2 AND item_id = ?3",
                params![owner, session_id, item_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, rusqlite::types::Value>(3)?,
                        r.get::<_, Option<Vec<u8>>>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((entry, group, first_event_id, item, bytes)) = row else {
            return Ok(None);
        };
        Ok(Some(IndexedItem {
            entry,
            group,
            first_event_id,
            item: parse_item(&unpack(item, item_id)?, item_id)?,
            terminal_bytes: bytes.unwrap_or_default(),
        }))
    }

    /// The session's items `wanted` (each with its entry), all of the
    /// group `group`, as they stood before the event `at`, folded from
    /// their events once for the group: its own events up to `at`, the
    /// later turns' that changed any of them before `at`
    /// (`view_entry_events`), and the turns' starts. What a group's
    /// re-fold puts back. An item `at` or a later event made is not in
    /// the answer. The fold holds a window of the group's items and the
    /// wanted ones (`Memory`), not the group: with them, the most items
    /// it held at once.
    fn items_before_in(
        &self,
        tx: &Connection,
        session: &str,
        group: &str,
        wanted: &[(i64, String)],
        at: i64,
    ) -> Result<(Kept, usize)> {
        let owner = self.owner_id();
        let own_start: i64 = tx.query_row(
            "SELECT COALESCE(MIN(first_event_id), 0) FROM view_entries
             WHERE owner_id = ?1 AND session_id = ?2 AND group_id = ?3",
            params![owner, session, group],
            |r| r.get(0),
        )?;
        let own_end: i64 = tx
            .query_row(
                "SELECT event_id FROM events WHERE owner_id = ?1 AND session_id = ?2 AND kind = 'user_turn'
                 AND applied = 1 AND event_id > ?3 AND event_id <= ?4 ORDER BY event_id LIMIT 1",
                params![owner, session, own_start, at],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(at);
        let entries = serde_json::to_string(&wanted.iter().map(|(entry, _)| *entry).collect::<Vec<_>>())?;
        let ids: Vec<i64> = tx
            .prepare(
                "SELECT event_id FROM events WHERE owner_id = ?1 AND session_id = ?2 AND applied = 1
                 AND event_id >= ?5 AND event_id < ?6
                 UNION SELECT event_id FROM view_entry_events WHERE owner_id = ?1 AND session_id = ?2
                 AND entry IN (SELECT value FROM json_each(?3)) AND event_id < ?4
                 UNION SELECT event_id FROM events WHERE owner_id = ?1 AND session_id = ?2 AND kind = 'user_turn'
                 AND applied = 1 AND event_id < ?4 ORDER BY 1",
            )?
            .query_map(params![owner, session, entries, at, own_start, own_end], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let memory = Memory::new(wanted.iter().map(|(_, id)| id.clone()).collect());
        let mut fold = Fold::windowed(Window::DEFAULT, memory.clone());
        let keep = |fold: &mut Fold<Memory>| {
            for (item, bytes) in fold.drain() {
                if memory.0.wanted.contains(&item.id) {
                    memory.0.kept.borrow_mut().insert(item.id.clone(), (item, bytes));
                }
            }
        };
        for chunk in ids.chunks(BATCH as usize) {
            for event in self.events_by_id_in(tx, session, chunk)? {
                fold.apply(&event, &unanswerable);
                let held = fold.held() + memory.0.kept.borrow().len();
                memory.0.peak.set(memory.0.peak.get().max(held));
                // What left the window since the last drain is held till
                // then: drained as soon as it is a window's worth.
                if fold.held() > Window::DEFAULT.items {
                    keep(&mut fold);
                }
            }
            keep(&mut fold);
        }
        let peak = memory.0.peak.get();
        let found = memory.0.kept.take();
        Ok((found, peak))
    }

    /// The first entry of the session's group `group_id` (a turn id, or
    /// `start` for the preamble), on `conn`: the entries before it are the
    /// transcript before the turn. `None` for a group with no entries.
    pub(crate) fn group_first_entry_in(
        &self,
        conn: &Connection,
        session_id: &str,
        group_id: &str,
    ) -> Result<Option<i64>> {
        Ok(conn.query_row(
            "SELECT MIN(entry) FROM view_entries WHERE owner_id = ?1 AND session_id = ?2 AND group_id = ?3",
            params![self.owner_id(), session_id, group_id],
            |r| r.get::<_, Option<i64>>(0),
        )?)
    }

    /// The entry of the session's item `item_id`, if indexed.
    pub fn entry_of(&self, session_id: &str, item_id: &str) -> Result<Option<i64>> {
        self.entry_of_in(&self.conn(), session_id, item_id)
    }

    pub(crate) fn entry_of_in(&self, conn: &Connection, session_id: &str, item_id: &str) -> Result<Option<i64>> {
        entry_number(conn, self.owner_id(), session_id, item_id)
    }

    /// What an entry page says of the turn its first entry (`first`, of
    /// the group `group_id`) is in (`PageTurn`): the prompt that started
    /// it, when it started and ended, and how many of its entries lie
    /// before the page. `None` for a group with no entries. All of it is
    /// read from the index: the group's first entry (the prompt, in a
    /// turn) carries `ended_at`, so the cost does not grow with the
    /// session's events.
    pub fn page_turn(&self, session_id: &str, group_id: &str, first: i64) -> Result<Option<PageTurn>> {
        self.page_turn_in(&self.conn(), session_id, group_id, first)
    }

    pub(crate) fn page_turn_in(
        &self,
        conn: &Connection,
        session_id: &str,
        group_id: &str,
        first: i64,
    ) -> Result<Option<PageTurn>> {
        let owner = self.owner_id();
        let (entries, before): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(entry < ?4), 0) FROM view_entries
             WHERE owner_id = ?1 AND session_id = ?2 AND group_id = ?3",
            params![owner, session_id, group_id, first],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if entries == 0 {
            return Ok(None);
        }
        let (entry, item, ended_at): (i64, rusqlite::types::Value, Option<String>) = conn.query_row(
            "SELECT entry, item, ended_at FROM view_entries
             WHERE owner_id = ?1 AND session_id = ?2 AND group_id = ?3 ORDER BY entry LIMIT 1",
            params![owner, session_id, group_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let item = parse_item(&unpack(item, &format!("#{entry}"))?, &format!("#{entry}"))?;
        let (entry, text) = match &item.body {
            hennery_view::Body::UserTurn { content, .. } => {
                let text = content
                    .iter()
                    .filter_map(|block| match block {
                        hennery_proto::rest::StoredBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                (Some(entry), hennery_view::cap::clip(&text, TURN_TEXT_MAX_BYTES))
            }
            _ => (None, String::new()),
        };
        Ok(Some(PageTurn {
            group_id: group_id.to_string(),
            entry,
            text,
            started_at: item.ts,
            ended_at,
            entries_before: before,
            entries,
        }))
    }

    /// How many entries the session has.
    pub fn entry_count(&self, session_id: &str) -> Result<i64> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM view_entries WHERE owner_id = ?1 AND session_id = ?2",
            params![self.owner_id(), session_id],
            |r| r.get(0),
        )?)
    }
}

/// The sessions the hub rang for, each once, and those left alone for a
/// while after a failure.
#[derive(Default)]
struct Queue {
    rung: VecDeque<String>,
    rung_set: HashSet<String>,
    failed: HashMap<String, Instant>,
}

impl Queue {
    fn ring(&mut self, session: String) {
        if self.rung_set.insert(session.clone()) {
            self.rung.push_back(session);
        }
    }

    fn next(&mut self) -> Option<String> {
        let session = self.rung.pop_front()?;
        self.rung_set.remove(&session);
        Some(session)
    }

    fn skipped(&mut self, now: Instant) -> Vec<String> {
        self.failed.retain(|_, since| now.duration_since(*since) < RETRY_AFTER);
        self.failed.keys().cloned().collect()
    }
}

/// What one step of the scan did.
#[derive(Debug)]
pub enum Scan {
    /// One batch of the session, with how far it got.
    Indexed(String, Progress),
    /// The session's index could not be read back and was reset: the
    /// next step builds it again.
    Reset(String),
    /// The session's batch failed: it is left alone for `RETRY_AFTER`,
    /// the scan goes on with the others.
    Failed(String, anyhow::Error),
    /// Every session not skipped is in.
    Done,
}

/// One step of the scan: a batch for the session most in need, none of
/// `skip`. An error is the session's (`Failed`, or `Reset` for an index
/// that cannot be read back), never the scan's, so one broken session
/// does not stop the others behind it; only not finding the next session
/// at all is an error of the scan.
pub fn scan_step(store: &Store, skip: &[String], budget: u32) -> Result<Scan> {
    let Some(session) = store.next_to_index(skip)? else {
        return Ok(Scan::Done);
    };
    match store.index_session(&session, budget) {
        Ok(progress) => {
            if progress.done {
                store.index_fine(&session);
            }
            Ok(Scan::Indexed(session, progress))
        }
        Err(err) if is_corrupt(&err) && store.rebuild_once(&session) => {
            tracing::warn!(session = %session, "the transcript index is rebuilt: {err:#}");
            store.reset_index(&session)?;
            Ok(Scan::Reset(session))
        }
        Err(err) => Ok(Scan::Failed(session, err)),
    }
}

/// Read from the session's index with `read`; an index that cannot be
/// read back (`Corrupt`) is reset and built again, once in
/// `REBUILD_AGAIN_AFTER`, and `read` tried once more. Any other error, and
/// a second `Corrupt` within that time, is the caller's: a page falls
/// back to the page by turns, `session_read` says `index_unavailable`.
/// The caller says when the rebuilt index served (`Store::index_fine`).
pub(crate) fn repairing<T>(store: &Store, session: &str, read: impl Fn() -> Result<T>) -> Result<T> {
    match read() {
        Err(err) if is_corrupt(&err) && store.rebuild_once(session) => {
            tracing::warn!(session = %session, "the transcript index is rebuilt: {err:#}");
            store.reset_index(session)?;
            read()
        }
        other => other,
    }
}

impl Store {
    /// Whether the session's index may be reset and built again now:
    /// not within `REBUILD_AGAIN_AFTER` of the last time, unless the
    /// rebuilt index served since (`index_fine`). Marks it.
    pub(crate) fn rebuild_once(&self, session_id: &str) -> bool {
        let mut rebuilt = self.rebuilt.lock().expect("rebuilt marks");
        let now = Instant::now();
        match rebuilt.get(session_id) {
            Some(at) if now.duration_since(*at) < REBUILD_AGAIN_AFTER => false,
            _ => {
                rebuilt.insert(session_id.to_string(), now);
                true
            }
        }
    }

    /// The session's index served whole after its rebuild: a later
    /// failure gets a rebuild of its own.
    pub(crate) fn index_fine(&self, session_id: &str) {
        self.rebuilt.lock().expect("rebuilt marks").remove(session_id);
    }
}

/// Called once when the collector starts: catch every session up, newest
/// first, then keep each up as the hub rings for it, until
/// `state.shutdown`. A session whose indexing fails is logged and left
/// alone for `RETRY_AFTER`; the others go on. A scan a rung session
/// interrupts goes on as soon as the rung sessions are up, not at the
/// next round: the backfill of many sessions takes minutes, not a round
/// of `SCAN_EVERY` per session.
pub fn after_startup(state: &AppState) -> tokio::task::JoinHandle<()> {
    let state = state.clone();
    tokio::spawn(async move {
        let mut rx = state.hub.subscribe();
        let mut queue = Queue::default();
        let mut scan = true;
        loop {
            while let Some(session) = queue.next() {
                if state.shutdown.is_cancelled() {
                    return;
                }
                if queue.failed.contains_key(&session) {
                    continue;
                }
                let (store, id) = (state.store.clone(), session.clone());
                let caught = tokio::task::spawn_blocking(move || store.catch_up(&id)).await;
                match caught {
                    Ok(Ok(_)) => state.store.index_fine(&session),
                    Ok(Err(err)) => {
                        tracing::warn!(session = %session, "the transcript index failed: {err:#}");
                        queue.failed.insert(session, Instant::now());
                    }
                    Err(err) => {
                        tracing::error!(session = %session, "the transcript index panicked: {err}");
                        queue.failed.insert(session, Instant::now());
                    }
                }
            }
            if scan {
                // Stays on until the scan finds nothing more to do: a
                // session rung meanwhile only interrupts it.
                loop {
                    if state.shutdown.is_cancelled() {
                        return;
                    }
                    let skip = queue.skipped(Instant::now());
                    let store = state.store.clone();
                    match tokio::task::spawn_blocking(move || scan_step(&store, &skip, BATCH)).await {
                        Ok(Ok(Scan::Indexed(session, progress))) => {
                            if !progress.done {
                                queue.ring(session);
                            }
                            // The writers get the store between batches.
                            tokio::task::yield_now().await;
                            if !queue.rung.is_empty() {
                                break;
                            }
                        }
                        Ok(Ok(Scan::Reset(_))) => {}
                        Ok(Ok(Scan::Failed(session, err))) => {
                            tracing::warn!(session = %session, "the transcript index failed: {err:#}");
                            queue.failed.insert(session, Instant::now());
                        }
                        Ok(Ok(Scan::Done)) => {
                            scan = false;
                            break;
                        }
                        Ok(Err(err)) => {
                            tracing::warn!("the transcript index scan failed: {err:#}");
                            scan = false;
                            break;
                        }
                        Err(err) => {
                            tracing::error!("the transcript index scan panicked: {err}");
                            scan = false;
                            break;
                        }
                    }
                }
                if !queue.rung.is_empty() {
                    continue;
                }
            }
            tokio::select! {
                received = rx.recv() => match received {
                    Ok(event) => {
                        queue.ring(event.session_id);
                        // Whatever else rang meanwhile, before the work.
                        while let Ok(event) = rx.try_recv() {
                            queue.ring(event.session_id);
                        }
                    }
                    Err(RecvError::Lagged(_)) => scan = true,
                    Err(RecvError::Closed) => return,
                },
                _ = tokio::time::sleep(SCAN_EVERY) => scan = true,
                _ = state.shutdown.cancelled() => return,
            }
        }
    })
}

/// The events named, in id order, enriched as a page's are.
impl Store {
    fn events_by_id_in(&self, tx: &Connection, session: &str, ids: &[i64]) -> Result<Vec<EventDto>> {
        let list = serde_json::to_string(ids)?;
        let mut stmt = tx.prepare(
            "SELECT event_id, host_seq, kind, body, ts FROM events
             WHERE owner_id = ?1 AND session_id = ?2 AND applied = 1
               AND event_id IN (SELECT value FROM json_each(?3)) ORDER BY event_id",
        )?;
        let rows = stmt.query_map(params![self.owner_id(), session, list], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (event_id, host_seq, kind, body, ts) = row?;
            out.push(EventDto {
                event_id,
                session_id: session.to_string(),
                host_seq: host_seq.map(|s| s as u64),
                kind,
                body: serde_json::from_str(&body)?,
                ts,
            });
        }
        crate::acp_view::enrich_all(tx, self.owner_id(), session, &mut out)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hennery_proto::frames::SessionBody;
    use hennery_view::fold;
    use rusqlite::Connection;
    use serde_json::{Value, json};
    use std::path::PathBuf;

    const RECORDINGS: [&str; 2] = ["claude-agent-acp-0.81.0", "codex-acp-1.13.0"];

    struct Db {
        store: Store,
        path: PathBuf,
        _dir: tempfile::TempDir,
    }

    impl Db {
        fn open() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("hennery.db");
            let store = Store::open(&path).unwrap();
            Self { store, path, _dir: dir }
        }

        fn conn(&self) -> Connection {
            let conn = Connection::open(&self.path).unwrap();
            conn.busy_timeout(Duration::from_secs(10)).unwrap();
            conn
        }

        fn session(&self, id: &str) {
            self.conn()
                .execute(
                    "INSERT INTO sessions(id, host_id, agent, cwd, lifecycle, created_at, last_event_at, owner_id)
                     VALUES (?1, 'host-1', 'fake', '/tmp', 'active', ?2, ?2, ?3)",
                    params![id, "2026-10-01T00:00:00.000Z", self.store.owner_id()],
                )
                .unwrap();
        }

        fn write(&self, session: &str, kind: &str, body: &Value) -> i64 {
            let conn = self.conn();
            conn.execute(
                "INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
                 VALUES (?1, NULL, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?4)",
                params![session, kind, body.to_string(), self.store.owner_id()],
            )
            .unwrap();
            let id = conn.last_insert_rowid();
            conn.execute(
                "UPDATE sessions SET last_event_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), last_event_id = ?1 WHERE id = ?2",
                params![id, session],
            )
            .unwrap();
            id
        }

        fn recorded(&self, fixture: &str, session: &str) {
            self.session(session);
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../hennery-view/tests/fixtures")
                .join(format!("{fixture}.jsonl"));
            for line in std::fs::read_to_string(path).unwrap().lines() {
                let event: EventDto = serde_json::from_str(line).unwrap();
                self.write(session, &event.kind, &event.body);
            }
        }

        /// The session's entries, oldest first.
        fn entries(&self, session: &str) -> Vec<Entry> {
            let mut entries = self.store.entries_before(session, None, u32::MAX).unwrap();
            entries.reverse();
            entries
        }

        /// What a page's fold makes of the session, each id once, where
        /// it first appeared, as it last stood.
        fn whole(&self, session: &str) -> Vec<Item> {
            let revision = self.store.revision(session).unwrap();
            let events = self.store.events_between(session, 0, revision, u32::MAX).unwrap();
            let mut order = Vec::new();
            let mut by_id: HashMap<String, Item> = HashMap::new();
            for item in fold(&events, &unanswerable) {
                if !by_id.contains_key(&item.id) {
                    order.push(item.id.clone());
                }
                by_id.insert(item.id.clone(), item);
            }
            order.into_iter().map(|id| by_id.remove(&id).unwrap()).collect()
        }

        fn state(&self, session: &str) -> IndexState {
            self.store.index_state(session).unwrap().unwrap()
        }
    }

    fn turn(turn_id: &str) -> Value {
        json!({"turn_id": turn_id, "content": [{"type": "text", "text": "go"}]})
    }

    fn acp(update: Value) -> Value {
        json!({"kind": "acp_update", "indexed": {}, "payload": {"sessionId": "a", "update": update}})
    }

    fn chunk(text: &str) -> Value {
        acp(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}))
    }

    fn tool(call: &str, status: &str) -> Value {
        acp(json!({"sessionUpdate": "tool_call_update", "toolCallId": call, "title": call, "status": status}))
    }

    fn same(label: &str, got: &[Entry], want: &[Item]) {
        assert_eq!(got.len(), want.len(), "{label}: how many");
        for (at, (got, want)) in got.iter().zip(want).enumerate() {
            assert_eq!(got.entry, at as i64 + 1, "{label}: dense numbering at {at}");
            assert_eq!(got.item.id, want.id, "{label}: the id at {at}");
            assert_eq!(got.item.version, want.version, "{label}: {}'s version", want.id);
            assert_eq!(got.item.body, want.body, "{label}: {}'s content", want.id);
            assert_eq!(got.item.turn_id, want.turn_id, "{label}: {}'s turn", want.id);
            assert_eq!(got.item.ts, want.ts, "{label}: {}'s time", want.id);
            assert_eq!(
                got.group_id,
                want.turn_id.clone().unwrap_or_else(|| "start".into()),
                "{label}: {}'s group",
                want.id
            );
        }
    }

    #[test]
    fn each_recording_indexes_to_its_whole_fold() {
        let db = Db::open();
        for (n, recording) in RECORDINGS.iter().enumerate() {
            let session = format!("s{n}");
            db.recorded(recording, &session);
            let progress = db.store.catch_up(&session).unwrap();
            assert!(progress.done);
            assert_eq!(progress.generation, 1);
            let entries = db.entries(&session);
            same(recording, &entries, &db.whole(&session));
            let state = db.state(&session);
            assert_eq!(state.indexed_to, db.store.revision(&session).unwrap());
            assert_eq!(state.next_entry, entries.len() as i64 + 1);
            // Caught up, there is nothing more to do.
            assert_eq!(db.store.catch_up(&session).unwrap().folded, 0);
        }
        assert!(matches!(scan_step(&db.store, &[], BATCH).unwrap(), Scan::Done));
    }

    #[test]
    fn a_turn_past_the_group_budget_is_indexed_whole_in_small_batches() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        let made = hennery_view::cap::GROUP_MAX_ITEMS as i64 + 3000;
        db.conn()
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                 INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
                 SELECT 's', NULL, 'operator_resumed', '{}', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?2 FROM n",
                params![made, db.store.owner_id()],
            )
            .unwrap();
        db.write("s", "acp_update", &tool("call-1", "pending"));
        db.write("s", "user_turn", &turn("t2"));
        db.write("s", "acp_update", &tool("call-1", "completed"));
        // Fifty events at a time: the fold is taken up from its state
        // again and again, as across restarts.
        let mut batches = 0;
        loop {
            let progress = db.store.index_session("s", 50).unwrap();
            batches += 1;
            if progress.done {
                break;
            }
        }
        assert!(batches > made / 50);
        let entries = db.entries("s");
        // The prompt, every marker, the call; the second prompt and its
        // own call.
        assert_eq!(entries.len() as i64, 1 + made + 1 + 2);
        assert!(!entries.iter().any(
            |e| matches!(&e.item.body, hennery_view::Body::Marker(m) if m.marker == hennery_view::MarkerKind::Elided)
        ));
        assert_eq!(entries[made as usize].item.id, format!("t1:{made}"));
        let call = entries.iter().find(|e| e.item.id == "t1:tool:call-1").unwrap();
        let hennery_view::Body::ToolCall(call) = &call.item.body else {
            panic!()
        };
        assert_eq!(call.status.as_deref(), Some("pending"));
        // The same session indexed at once gives the same entries.
        let once = Db::open();
        once.session("s");
        for event in db.store.events("s", 0, u32::MAX).unwrap() {
            once.write("s", &event.kind, &event.body);
        }
        once.store.catch_up("s").unwrap();
        let at_once = once.entries("s");
        assert_eq!(at_once.len(), entries.len());
        for (a, b) in at_once.iter().zip(&entries) {
            assert_eq!((a.entry, &a.item.id, &a.item.body), (b.entry, &b.item.id, &b.item.body));
        }
    }

    fn labels(entries: &[Entry]) -> Vec<Option<String>> {
        entries.iter().map(|e| e.item.subagent.clone()).collect()
    }

    fn start(db: &Db, session: &str, seq: u64, root: &str) {
        db.conn()
            .execute("UPDATE sessions SET lifecycle='starting' WHERE id=?1", [session])
            .unwrap();
        let applied = db
            .store
            .ingest(session, seq, &SessionBody::session_started("r", root))
            .unwrap();
        assert!(!applied.is_empty(), "the start applied");
    }

    /// Text indexed before the session's first known root, under another
    /// id: once the root is known that text is a subagent's, so the index
    /// is built again, once, under a new generation, and reads as a page's
    /// fold does (the review's P1: the reading changed, the index did not).
    #[test]
    fn a_root_learnt_late_refolds_the_session_once() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        db.write(
            "s",
            "acp_update",
            &json!({"kind": "acp_update", "indexed": {}, "payload": {"sessionId": "x",
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "early"}}}}),
        );
        assert!(db.store.catch_up("s").unwrap().done);
        assert_eq!(db.state("s").generation, 1);
        assert_eq!(labels(&db.entries("s")), [None, None]);
        start(&db, "s", 1, "a");
        let progress = db.store.catch_up("s").unwrap();
        assert!(progress.done);
        assert_eq!(progress.generation, 2, "built again under a new generation");
        let after = db.entries("s");
        same("after", &after, &db.whole("s"));
        assert_eq!(labels(&after), [None, Some("x".into())]);
        // The next start that changes nothing leaves the index standing.
        db.conn()
            .execute("UPDATE sessions SET lifecycle='starting' WHERE id='s'", [])
            .unwrap();
        db.store
            .ingest("s", 2, &SessionBody::session_started("r", "a"))
            .unwrap();
        assert!(db.store.catch_up("s").unwrap().done);
        assert_eq!(db.state("s").generation, 2);
    }

    /// A resume under a new id adds a root; nothing indexed under the old
    /// one reads differently, so the index stands, and the stream, the
    /// index and a page agree on both ids' text.
    #[test]
    fn a_resume_under_a_new_id_leaves_the_index_standing() {
        let db = Db::open();
        db.session("s");
        start(&db, "s", 1, "a");
        db.write("s", "user_turn", &turn("t1"));
        db.write(
            "s",
            "acp_update",
            &acp(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "from a"}})),
        );
        assert!(db.store.catch_up("s").unwrap().done);
        assert_eq!(db.state("s").generation, 1);
        start(&db, "s", 2, "b");
        db.write("s", "user_turn", &turn("t2"));
        db.write(
            "s",
            "acp_update",
            &json!({"kind": "acp_update", "indexed": {}, "payload": {"sessionId": "b",
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "from b"}}}}),
        );
        db.write(
            "s",
            "acp_update",
            &json!({"kind": "acp_update", "indexed": {}, "payload": {"sessionId": "sub",
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "child"}}}}),
        );
        assert!(db.store.catch_up("s").unwrap().done);
        assert_eq!(db.state("s").generation, 1, "the index stands");
        let entries = db.entries("s");
        same("resumed", &entries, &db.whole("s"));
        assert_eq!(labels(&entries), [None, None, None, None, Some("sub".into())]);
    }

    #[test]
    fn a_late_steering_admission_refolds_its_group_under_a_new_generation() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        db.write("s", "acp_update", &chunk("one"));
        let attempt = db.write(
            "s",
            "steering_attempt",
            &json!({"request_id": "r1", "turn_id": "t1", "content": [{"type": "text", "text": "steer"}], "origin": {"kind": "operator"}}),
        );
        db.write("s", "acp_update", &chunk("two"));
        db.write("s", "acp_update", &tool("call-1", "pending"));
        db.write("s", "user_turn", &turn("t2"));
        db.write("s", "acp_update", &chunk("three"));
        assert!(db.store.catch_up("s").unwrap().done);
        let before = db.entries("s");
        same("before", &before, &db.whole("s"));
        assert_eq!(db.state("s").generation, 1);
        // Admitted late: the page shows the steering where its attempt
        // was, and the items after it move down by one.
        db.write(
            "s",
            "user_steering",
            &json!({"request_id": "r1", "turn_id": "t1", "content": [{"type": "text", "text": "steer"}],
                    "origin": {"kind": "operator"}, "display_at": attempt}),
        );
        let progress = db.store.catch_up("s").unwrap();
        assert!(progress.done);
        assert_eq!(progress.generation, 2);
        let after = db.entries("s");
        same("after", &after, &db.whole("s"));
        // The attempt itself made no item, so "one" and "two" were one
        // run; the admitted message between them splits it.
        assert_eq!(after.len(), before.len() + 2);
        assert_eq!(after[2].item.id, "t1:2");
        assert!(matches!(&after[2].item.body, hennery_view::Body::UserTurn { .. }));
        assert_eq!(db.state("s").generation, 2);
        // Admitted in its own group: no refold.
        db.write("s", "acp_update", &chunk("four"));
        db.write(
            "s",
            "steering_attempt",
            &json!({"request_id": "r2", "turn_id": "t2", "content": [{"type": "text", "text": "now"}], "origin": {"kind": "operator"}}),
        );
        db.write(
            "s",
            "user_steering",
            &json!({"request_id": "r2", "turn_id": "t2", "content": [{"type": "text", "text": "now"}], "origin": {"kind": "operator"}}),
        );
        assert!(db.store.catch_up("s").unwrap().done);
        same("in group", &db.entries("s"), &db.whole("s"));
        assert_eq!(db.state("s").generation, 2);
    }

    /// Two admissions of one turn, each more than a batch of events from
    /// its attempt, admitted once the turn is indexed: the group is folded
    /// again once, and the same admissions, met again a batch later in the
    /// fold that follows, fold nothing twice (`admitted_to`, kept with the
    /// state, so a restart between batches changes nothing). Without it
    /// each admission would fold the group again every time it came
    /// round, and the index would never finish.
    #[test]
    fn a_late_admission_met_again_a_batch_later_does_not_refold_for_ever() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        db.write("s", "acp_update", &chunk("one"));
        let filler = |n: i64| {
            db.conn()
                .execute(
                    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                     INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
                     SELECT 's', NULL, 'operator_resumed', '{}', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?2 FROM n",
                    params![n, db.store.owner_id()],
                )
                .unwrap();
        };
        let attempt = |request_id: &str| {
            db.write(
                "s",
                "steering_attempt",
                &json!({"request_id": request_id, "turn_id": "t1", "content": [{"type": "text", "text": request_id}], "origin": {"kind": "operator"}}),
            )
        };
        let first = attempt("r1");
        filler(i64::from(BATCH) + 50);
        let second = attempt("r2");
        filler(i64::from(BATCH) + 50);
        db.write("s", "acp_update", &chunk("two"));
        assert!(db.store.catch_up("s").unwrap().done);
        assert_eq!(db.state("s").generation, 1);
        for (request_id, at) in [("r1", first), ("r2", second)] {
            db.write(
                "s",
                "user_steering",
                &json!({"request_id": request_id, "turn_id": "t1", "content": [{"type": "text", "text": request_id}],
                        "origin": {"kind": "operator"}, "display_at": at}),
            );
        }
        let revision = db.store.revision("s").unwrap();
        // A batch at a time, as the scan and a restart between batches
        // do: the group folded again once, then every batch of the whole
        // turn, and done.
        let mut batches = 0;
        loop {
            let progress = db.store.index_session("s", BATCH).unwrap();
            batches += 1;
            assert!(
                batches <= 4 * (revision / i64::from(BATCH) + 2),
                "the index never finishes"
            );
            if progress.done {
                break;
            }
        }
        let state = db.state("s");
        assert_eq!(state.generation, 2);
        assert_eq!(state.admitted_to, revision);
        same("admitted", &db.entries("s"), &db.whole("s"));
        let steering: Vec<i64> = db
            .entries("s")
            .iter()
            .filter(|e| matches!(&e.item.body, hennery_view::Body::UserTurn { .. }))
            .map(|e| e.entry)
            .collect();
        // The prompt, then each message where its attempt was.
        assert_eq!(steering, vec![1, 3, 3 + i64::from(BATCH) + 51]);
        assert_eq!(db.store.catch_up("s").unwrap().folded, 0);
        assert_eq!(db.state("s").generation, 2);
    }

    /// Admissions of two turns in one revision, the later turn's met
    /// first: the re-fold starts at the earlier turn, so both messages
    /// show where their attempts were, in either order of admission.
    #[test]
    fn admissions_of_two_turns_in_one_revision_both_show_whichever_is_met_first() {
        for later_first in [true, false] {
            let db = Db::open();
            db.session("s");
            db.write("s", "user_turn", &turn("t1"));
            db.write("s", "acp_update", &chunk("one"));
            let attempt = |turn_id: &str, request_id: &str| {
                db.write(
                    "s",
                    "steering_attempt",
                    &json!({"request_id": request_id, "turn_id": turn_id, "content": [{"type": "text", "text": request_id}], "origin": {"kind": "operator"}}),
                )
            };
            let a = attempt("t1", "ra");
            db.write("s", "acp_update", &chunk("two"));
            db.write("s", "user_turn", &turn("t2"));
            db.write("s", "acp_update", &chunk("three"));
            let b = attempt("t2", "rb");
            db.write("s", "acp_update", &chunk("four"));
            assert!(db.store.catch_up("s").unwrap().done);
            let mut admissions = vec![("t1", "ra", a), ("t2", "rb", b)];
            if later_first {
                admissions.reverse();
            }
            for (turn_id, request_id, at) in admissions {
                db.write(
                    "s",
                    "user_steering",
                    &json!({"request_id": request_id, "turn_id": turn_id, "content": [{"type": "text", "text": request_id}],
                            "origin": {"kind": "operator"}, "display_at": at}),
                );
            }
            assert!(db.store.catch_up("s").unwrap().done);
            let label = if later_first { "later first" } else { "earlier first" };
            same(label, &db.entries("s"), &db.whole("s"));
            let steering: Vec<(i64, Option<String>)> = db
                .entries("s")
                .iter()
                .filter(|e| matches!(&e.item.body, hennery_view::Body::UserTurn { .. }))
                .map(|e| (e.entry, e.item.turn_id.clone()))
                .collect();
            // t1's prompt, its admitted message, t2's prompt, its message.
            assert_eq!(
                steering.iter().map(|(_, turn)| turn.as_deref()).collect::<Vec<_>>(),
                [Some("t1"), Some("t1"), Some("t2"), Some("t2")],
                "{label}"
            );
            assert_eq!(db.state("s").admitted_to, db.store.revision("s").unwrap(), "{label}");
        }
    }

    /// An entry a later turn changed (a question answered in the next
    /// turn) is put back as it stood when that turn is folded again:
    /// from its own turn's events and the later events that changed it,
    /// which are the only ones `view_entry_events` keeps.
    #[test]
    fn a_refold_puts_back_an_entry_a_later_turn_changed() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        db.write(
            "s",
            "pending_opened",
            &json!({"kind": "pending_opened", "pending_id": "p1",
                    "indexed": {"turn_id": "t1", "pending": {"id": "p1", "kind": "permission", "option_ids": ["allow"]}},
                    "payload": {"toolCall": {"toolCallId": "c1", "title": "Write a.txt"},
                                "options": [{"optionId": "allow", "name": "Yes", "kind": "allow_once"}]}}),
        );
        db.write("s", "acp_update", &chunk("one"));
        db.write("s", "user_turn", &turn("t2"));
        db.write("s", "acp_update", &chunk("two"));
        let attempt = db.write(
            "s",
            "steering_attempt",
            &json!({"request_id": "r1", "turn_id": "t2", "content": [{"type": "text", "text": "steer"}], "origin": {"kind": "operator"}}),
        );
        db.write("s", "acp_update", &chunk("three"));
        let resolved = db.write(
            "s",
            "pending_resolved",
            &json!({"pending_id": "p1", "resolution": "delivered"}),
        );
        assert!(db.store.catch_up("s").unwrap().done);
        same("before", &db.entries("s"), &db.whole("s"));
        let question = db
            .entries("s")
            .into_iter()
            .find(|e| e.item.id == "question:p1")
            .unwrap();
        assert_eq!(question.item.version, resolved);
        // The one event of a later turn that changed an entry.
        let kept: Vec<(i64, i64)> = db
            .conn()
            .prepare("SELECT event_id, entry FROM view_entry_events WHERE session_id = 's'")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(kept, vec![(resolved, question.entry)]);
        db.write(
            "s",
            "user_steering",
            &json!({"request_id": "r1", "turn_id": "t2", "content": [{"type": "text", "text": "steer"}],
                    "origin": {"kind": "operator"}, "display_at": attempt}),
        );
        let progress = db.store.catch_up("s").unwrap();
        assert!(progress.done);
        assert_eq!(progress.generation, 2);
        same("after", &db.entries("s"), &db.whole("s"));
        let question = db
            .entries("s")
            .into_iter()
            .find(|e| e.item.id == "question:p1")
            .unwrap();
        assert_eq!(question.item.version, resolved);
    }

    /// Two entries of one earlier turn changed by the turn folded again
    /// (two questions, answered there) are both put back as they stood,
    /// the earlier turn's events folded once for the two of them.
    #[test]
    fn a_refold_puts_back_every_entry_of_a_turn_a_later_turn_changed() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        for pending_id in ["p1", "p2"] {
            db.write(
                "s",
                "pending_opened",
                &json!({"kind": "pending_opened", "pending_id": pending_id,
                        "indexed": {"turn_id": "t1", "pending": {"id": pending_id, "kind": "permission", "option_ids": ["allow"]}},
                        "payload": {"toolCall": {"toolCallId": "c1", "title": "Write a.txt"},
                                    "options": [{"optionId": "allow", "name": "Yes", "kind": "allow_once"}]}}),
            );
        }
        db.write("s", "acp_update", &chunk("one"));
        db.write("s", "user_turn", &turn("t2"));
        let attempt = db.write(
            "s",
            "steering_attempt",
            &json!({"request_id": "r1", "turn_id": "t2", "content": [{"type": "text", "text": "steer"}], "origin": {"kind": "operator"}}),
        );
        db.write("s", "acp_update", &chunk("two"));
        let delivered = db.write(
            "s",
            "pending_resolved",
            &json!({"pending_id": "p1", "resolution": "delivered"}),
        );
        let cancelled = db.write(
            "s",
            "pending_cancelled",
            &json!({"pending_id": "p2", "reason": "agent_withdrew"}),
        );
        assert!(db.store.catch_up("s").unwrap().done);
        same("before", &db.entries("s"), &db.whole("s"));
        db.write(
            "s",
            "user_steering",
            &json!({"request_id": "r1", "turn_id": "t2", "content": [{"type": "text", "text": "steer"}],
                    "origin": {"kind": "operator"}, "display_at": attempt}),
        );
        let progress = db.store.catch_up("s").unwrap();
        assert!(progress.done);
        assert_eq!(progress.generation, 2);
        let after = db.entries("s");
        same("after", &after, &db.whole("s"));
        let version = |id: &str| after.iter().find(|e| e.item.id == id).unwrap().item.version;
        assert_eq!(version("question:p1"), delivered);
        assert_eq!(version("question:p2"), cancelled);
    }

    /// A re-fold reads the entries a later turn changed back from a turn
    /// of 20,000 entries holding a window of them and the wanted ones,
    /// not the turn, in a bounded time (the store's lock is held for it).
    #[test]
    fn a_refold_reads_an_entry_back_from_a_long_turn_within_a_window() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        // A question asked at the turn's start, answered in the next turn:
        // the one entry of t1 that t2 changes.
        let asked = db.write(
            "s",
            "pending_opened",
            &json!({"kind": "pending_opened", "pending_id": "p1",
                    "indexed": {"turn_id": "t1", "pending": {"id": "p1", "kind": "permission", "option_ids": ["allow"]}},
                    "payload": {"toolCall": {"toolCallId": "c1", "title": "Write a.txt"},
                                "options": [{"optionId": "allow", "name": "Yes", "kind": "allow_once"}]}}),
        );
        let made = 20_000;
        for n in 0..made {
            db.write("s", "acp_update", &tool(&format!("c{n}"), "in_progress"));
        }
        db.write("s", "user_turn", &turn("t2"));
        let attempt = db.write(
            "s",
            "steering_attempt",
            &json!({"request_id": "r1", "turn_id": "t2", "content": [{"type": "text", "text": "steer"}], "origin": {"kind": "operator"}}),
        );
        let done = db.write(
            "s",
            "pending_resolved",
            &json!({"pending_id": "p1", "resolution": "delivered"}),
        );
        assert!(db.store.catch_up("s").unwrap().done);
        let before = db.entries("s");
        let question = before.iter().find(|e| e.item.id == "question:p1").unwrap();
        assert_eq!(question.item.version, done);
        // The read alone: the question as it stood before t2, from t1's
        // events.
        let mut conn = db.conn();
        let tx = conn.transaction().unwrap();
        let started = Instant::now();
        let (found, peak) = db
            .store
            .items_before_in(
                &tx,
                "s",
                "t1",
                &[(question.entry, question.item.id.clone())],
                attempt - 1,
            )
            .unwrap();
        let read = started.elapsed();
        drop(tx);
        let (item, _) = &found["question:p1"];
        let hennery_view::Body::Question(q) = &item.body else {
            panic!("{item:?}")
        };
        assert_eq!(q.state, hennery_proto::rest::PendingState::Open);
        assert_eq!(item.version, asked);
        assert!(
            peak <= hennery_view::cap::WINDOW_MAX_ITEMS + 2,
            "the read held {peak} items of a turn of {made}"
        );
        // The re-fold as a whole, under the store's lock: the same answer,
        // and then t2 folded again over it.
        db.write(
            "s",
            "user_steering",
            &json!({"request_id": "r1", "turn_id": "t2", "content": [{"type": "text", "text": "steer"}],
                    "origin": {"kind": "operator"}, "display_at": attempt}),
        );
        let started = Instant::now();
        let progress = db.store.catch_up("s").unwrap();
        let refold = started.elapsed();
        assert!(progress.done);
        assert_eq!(progress.generation, 2);
        // (The fold of whole turns elides a turn this long: no `whole` to
        // compare with.) Every entry is back, t1's question answered in
        // t2 again, and t2's message where its attempt was.
        let after = db.entries("s");
        assert_eq!(after.len(), before.len() + 1);
        let question = after.iter().find(|e| e.item.id == "question:p1").unwrap();
        assert_eq!(question.item.version, done);
        assert!(after.iter().any(|e| e.item.turn_id.as_deref() == Some("t2")
            && matches!(&e.item.body, hennery_view::Body::UserTurn { .. })
            && e.item.first_event_id == attempt));
        eprintln!("refold of a {made}-entry turn: the read back {read:?}, the whole re-fold {refold:?}");
        assert!(refold < Duration::from_secs(20), "the re-fold took {refold:?}");
    }

    #[test]
    fn a_stale_fold_version_rebuilds_the_same_entries_under_a_new_generation() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "s");
        db.store.catch_up("s").unwrap();
        let before = db.entries("s");
        db.conn()
            .execute(
                "UPDATE view_index_state SET fold_version = 0 WHERE session_id = 's'",
                [],
            )
            .unwrap();
        // The scan finds it stale.
        let Scan::Indexed(session, _) = scan_step(&db.store, &[], BATCH).unwrap() else {
            panic!()
        };
        assert_eq!(session, "s");
        db.store.catch_up("s").unwrap();
        let after = db.entries("s");
        assert_eq!(after, before);
        assert_eq!(db.state("s").generation, 2);
        assert_eq!(db.state("s").fold_version, i64::from(FOLD_VERSION));
    }

    /// What a fold version's change costs a stored session: the index of a
    /// synthetic session of 200 turns, each a prompt, a plan, twelve tool
    /// calls with their updates and forty message chunks (about 11 000
    /// events), built again under the new version. Printed for the
    /// record (27 December 2026, on 16 cores: 13 401 events into 3 200
    /// entries, the rebuild 0.83 s, the same as the first build); bounded
    /// loosely, this is a measurement, not a gate, and writing the events
    /// one by one takes most of a minute, so it runs on request:
    /// `cargo test -p hennery-sessions --lib a_rebuild_of_a_long -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, about a minute: run with --ignored --nocapture"]
    fn a_rebuild_of_a_long_synthetic_session_is_measured() {
        let db = Db::open();
        db.session("s");
        db.write(
            "s",
            "session_started",
            &json!({"kind": "session_started", "request_id": "r", "agent_session_id": "a"}),
        );
        let acp = |session: &str, update: Value| json!({"kind": "acp_update", "indexed": {}, "payload": {"sessionId": session, "update": update}});
        let mut events = 1;
        for t in 0..200 {
            db.write("s", "user_turn", &turn(&format!("t{t}")));
            db.write(
                "s",
                "acp_update",
                &acp("a", json!({"sessionUpdate": "plan", "entries": [{"content": "step", "priority": "high", "status": "pending"}]})),
            );
            events += 2;
            for c in 0..12 {
                let session = if c % 4 == 3 { "sub" } else { "a" };
                db.write("s", "acp_update", &acp(session, json!({"sessionUpdate": "tool_call", "toolCallId": format!("c{c}"), "title": "Read a file", "status": "pending", "rawInput": {"path": "/src/lib.rs"}})));
                db.write("s", "acp_update", &acp(session, json!({"sessionUpdate": "tool_call_update", "toolCallId": format!("c{c}"), "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "fn main() {}\n".repeat(20)}}]})));
                events += 2;
            }
            for m in 0..40 {
                let session = if m % 5 == 4 { "sub" } else { "a" };
                db.write("s", "acp_update", &acp(session, json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "The parser keeps the path separator as the platform has it. "}})));
                events += 1;
            }
            db.write(
                "s",
                "turn_ended",
                &json!({"kind": "turn_ended", "turn_id": format!("t{t}"), "outcome": "completed"}),
            );
            events += 1;
        }
        let started = Instant::now();
        assert!(db.store.catch_up("s").unwrap().done);
        let first = started.elapsed();
        let entries = db.store.entry_count("s").unwrap();
        db.conn()
            .execute(
                "UPDATE view_index_state SET fold_version = 0 WHERE session_id = 's'",
                [],
            )
            .unwrap();
        let started = Instant::now();
        assert!(db.store.catch_up("s").unwrap().done);
        let rebuild = started.elapsed();
        assert_eq!(db.state("s").generation, 2);
        eprintln!("rebuild of {events} events into {entries} entries: first build {first:?}, rebuild {rebuild:?}");
        assert!(rebuild < Duration::from_secs(60), "the rebuild took {rebuild:?}");
    }

    #[test]
    fn deleting_a_session_removes_its_index() {
        let db = Db::open();
        db.recorded(RECORDINGS[1], "s");
        db.store.catch_up("s").unwrap();
        assert!(db.store.entry_count("s").unwrap() > 0);
        db.conn()
            .execute("UPDATE sessions SET lifecycle = 'closed' WHERE id = 's'", [])
            .unwrap();
        assert!(matches!(
            db.store.delete_session("s", None).unwrap(),
            crate::store::Deletion::Done { .. }
        ));
        assert_eq!(db.store.entry_count("s").unwrap(), 0);
        assert!(db.store.index_state("s").unwrap().is_none());
        let rows: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM view_entry_events WHERE session_id = 's'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
        // A tombstone is done at once.
        assert!(db.store.catch_up("s").unwrap().done);
        assert!(matches!(scan_step(&db.store, &[], BATCH).unwrap(), Scan::Done));
    }

    #[test]
    fn an_index_that_cannot_be_written_leaves_the_events_and_their_pages_alone() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "s");
        db.conn().execute_batch("DROP TABLE view_entries").unwrap();
        assert!(db.store.catch_up("s").unwrap_err().to_string().contains("view_entries"));
        // Events are still written and read, and a page still folds.
        let before = db.store.revision("s").unwrap();
        db.write("s", "user_turn", &turn("tn"));
        assert_eq!(db.store.revision("s").unwrap(), before + 1);
        let page = crate::view::read_page(&db.store, "s", None, 1, 1 << 20)
            .unwrap()
            .unwrap();
        assert!(page.contains("\"tn:0\""));
        // The scan's step owns the error to the session; the scan goes on.
        assert!(matches!(scan_step(&db.store, &[], BATCH).unwrap(), Scan::Failed(session, _) if session == "s"));
        assert!(matches!(
            scan_step(&db.store, &["s".to_string()], BATCH).unwrap(),
            Scan::Done
        ));
    }

    /// A session whose index is corrupt again right after its rebuild is
    /// the session's failure, not another rebuild: the scan does not
    /// reset and build the same index for ever, the generation stays,
    /// and the sessions behind it get their turn. Once the rebuilt index
    /// served (`index_fine`), a failure gets a rebuild of its own again.
    #[test]
    fn a_session_corrupt_again_after_its_rebuild_fails_instead_of_rebuilding_for_ever() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "older");
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        db.write("s", "acp_update", &chunk("hi"));
        let Scan::Indexed(session, progress) = scan_step(&db.store, &[], BATCH).unwrap() else {
            panic!()
        };
        assert_eq!((session.as_str(), progress.done), ("s", true));
        // From now on every state written for it is spoiled: a rebuild
        // cannot help.
        db.conn()
            .execute_batch(
                "CREATE TRIGGER spoil_insert AFTER INSERT ON view_index_state BEGIN
                     UPDATE view_index_state SET fold_state = 'garbage' WHERE session_id = NEW.session_id; END;
                 CREATE TRIGGER spoil_update AFTER UPDATE ON view_index_state BEGIN
                     UPDATE view_index_state SET fold_state = 'garbage' WHERE session_id = NEW.session_id; END;
                 UPDATE view_index_state SET fold_state = 'garbage' WHERE session_id = 's';",
            )
            .unwrap();
        db.write("s", "acp_update", &chunk("more"));
        let generation = || -> i64 {
            db.conn()
                .query_row(
                    "SELECT generation FROM view_index_state WHERE session_id = 's'",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert!(matches!(scan_step(&db.store, &[], BATCH).unwrap(), Scan::Reset(session) if session == "s"));
        assert_eq!(generation(), 2);
        assert!(
            matches!(scan_step(&db.store, &[], BATCH).unwrap(), Scan::Failed(session, err) if session == "s" && is_corrupt(&err))
        );
        assert_eq!(generation(), 2, "no second rebuild");
        let Scan::Indexed(session, progress) = scan_step(&db.store, &["s".to_string()], BATCH).unwrap() else {
            panic!()
        };
        assert_eq!((session.as_str(), progress.done), ("older", true));
        db.store.index_fine("s");
        assert!(matches!(scan_step(&db.store, &[], BATCH).unwrap(), Scan::Reset(session) if session == "s"));
        assert_eq!(generation(), 3);
    }

    /// An entry of `UNPACK_MAX_BYTES` or more is refused when stored and
    /// `Corrupt` when read back, never cut and given back as if whole;
    /// one byte under comes back whole.
    #[test]
    fn an_entry_past_the_stored_size_is_corrupt_and_never_cut() {
        use std::io::Write;
        let big = "a".repeat(UNPACK_MAX_BYTES as usize);
        assert!(is_corrupt(&pack(&big, "x").unwrap_err()));
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(big.as_bytes()).unwrap();
        let blob = rusqlite::types::Value::Blob(encoder.finish().unwrap());
        assert!(is_corrupt(&unpack(blob, "x").unwrap_err()));
        let fine = "a".repeat(UNPACK_MAX_BYTES as usize - 1);
        assert_eq!(unpack(pack(&fine, "x").unwrap(), "x").unwrap(), fine);
    }

    /// The newest session's index cannot be read back: the scan does not
    /// stop there. Its step owns the failure to that session (it is
    /// reset, or skipped for a while), and the next step indexes the
    /// older sessions behind it.
    #[test]
    fn a_broken_newest_session_does_not_stop_the_scan_of_the_older_ones() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "older");
        db.session("newest");
        db.write("newest", "user_turn", &turn("t1"));
        db.write("newest", "acp_update", &chunk("hi"));
        // A state the index cannot take up: `fold_state` is not JSON.
        db.conn()
            .execute(
                "INSERT INTO view_index_state(owner_id, session_id, fold_version, generation, indexed_to, next_entry, fold_state)
                 VALUES (?1, 'newest', ?2, 1, 0, 1, 'garbage')",
                params![db.store.owner_id(), i64::from(FOLD_VERSION)],
            )
            .unwrap();
        assert_eq!(db.store.next_to_index(&[]).unwrap().as_deref(), Some("newest"));
        assert!(matches!(scan_step(&db.store, &[], BATCH).unwrap(), Scan::Reset(session) if session == "newest"));
        // Reset, it indexes under the next generation.
        let Scan::Indexed(session, progress) = scan_step(&db.store, &[], BATCH).unwrap() else {
            panic!()
        };
        assert_eq!(
            (session.as_str(), progress.done, progress.generation),
            ("newest", true, 2)
        );
        // The older one is indexed behind it.
        let Scan::Indexed(session, progress) = scan_step(&db.store, &[], BATCH).unwrap() else {
            panic!()
        };
        assert_eq!((session.as_str(), progress.done), ("older", true));
        same("older", &db.entries("older"), &db.whole("older"));
        assert!(matches!(scan_step(&db.store, &[], BATCH).unwrap(), Scan::Done));
    }

    /// An entry the window let go that cannot be read back when an event
    /// changes it: the batch fails and leaves the index as it was, the
    /// unreadable row included, rather than fold the item from nothing
    /// and write that over it.
    #[test]
    fn an_entry_that_cannot_be_read_back_fails_the_batch_and_changes_nothing() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        db.write("s", "acp_update", &tool("call-0", "pending"));
        for n in 1..=(hennery_view::cap::WINDOW_MAX_ITEMS + 100) {
            db.write("s", "acp_update", &tool(&format!("call-{n}"), "completed"));
        }
        assert!(db.store.catch_up("s").unwrap().done);
        let before = db.state("s");
        let conn = db.conn();
        conn.execute(
            "UPDATE view_entries SET item = 'not json' WHERE session_id = 's' AND item_id = 't1:tool:call-0'",
            [],
        )
        .unwrap();
        // The call completes: the fold needs the item back from the index.
        db.write("s", "acp_update", &tool("call-0", "completed"));
        let err = db.store.catch_up("s").unwrap_err();
        assert!(is_corrupt(&err), "{err:#}");
        assert!(
            err.to_string().contains("call-0") || format!("{err:#}").contains("call-0"),
            "{err:#}"
        );
        assert_eq!(db.state("s"), before, "the batch was rolled back");
        let kept: String = conn
            .query_row(
                "SELECT item FROM view_entries WHERE session_id = 's' AND item_id = 't1:tool:call-0'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, "not json");
        // Reset, the index is built again from the events and holds the
        // completion.
        db.store.reset_index("s").unwrap();
        assert!(db.store.catch_up("s").unwrap().done);
        assert_eq!(db.state("s").generation, before.generation + 1);
        same("rebuilt", &db.entries("s"), &db.whole("s"));
    }

    /// A binary from before the component deleted a session (its events
    /// and row went, or its row became a tombstone) and left the entries:
    /// the next start forgets them, and keeps every other session's.
    #[test]
    fn a_start_forgets_the_index_of_sessions_an_older_binary_deleted() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "tombstone");
        db.recorded(RECORDINGS[1], "gone");
        db.recorded(RECORDINGS[0], "kept");
        for session in ["tombstone", "gone", "kept"] {
            assert!(db.store.catch_up(session).unwrap().done);
        }
        let kept = db.entries("kept");
        let conn = db.conn();
        conn.execute_batch(
            "DELETE FROM events WHERE session_id IN ('tombstone', 'gone');
             UPDATE sessions SET lifecycle = 'deleted' WHERE id = 'tombstone';
             DELETE FROM sessions WHERE id = 'gone';",
        )
        .unwrap();
        let rows = |table: &str, session: &str| -> i64 {
            conn.query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE session_id = ?1"),
                [session],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!(rows("view_entries", "tombstone") > 0 && rows("view_entries", "gone") > 0);
        drop(db.store);
        let store = Store::open(&db.path).unwrap();
        for session in ["tombstone", "gone"] {
            for table in ["view_index_state", "view_entries", "view_entry_events"] {
                assert_eq!(rows(table, session), 0, "{table} of {session}");
            }
        }
        assert_eq!(store.index_state("kept").unwrap().unwrap().generation, 1);
        let mut after = store.entries_before("kept", None, u32::MAX).unwrap();
        after.reverse();
        assert_eq!(after, kept);
    }

    /// A page's turn strip (the prompt, when the turn started and ended)
    /// is read from the index alone, so it costs the same whatever the
    /// session's length: with the events gone, it still answers.
    #[test]
    fn the_turn_strip_is_read_from_the_index_alone() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        db.write("s", "acp_update", &tool("call-1", "completed"));
        let ended = db.write(
            "s",
            "turn_ended",
            &json!({"turn_id": "t1", "outcome": "completed", "stop_reason": "end_turn"}),
        );
        db.write("s", "user_turn", &turn("t2"));
        db.write("s", "acp_update", &chunk("still going"));
        assert!(db.store.catch_up("s").unwrap().done);
        let ended_at: String = db
            .conn()
            .query_row("SELECT ts FROM events WHERE event_id = ?1", [ended], |r| r.get(0))
            .unwrap();
        db.conn()
            .execute("DELETE FROM events WHERE session_id = 's'", [])
            .unwrap();
        let first = db.store.page_turn("s", "t1", 2).unwrap().unwrap();
        assert_eq!(
            (
                first.entry,
                first.text.as_str(),
                first.ended_at.as_deref(),
                first.entries_before
            ),
            (Some(1), "go", Some(ended_at.as_str()), 1)
        );
        let t2 = db.entries("s").iter().find(|e| e.group_id == "t2").unwrap().entry;
        let second = db.store.page_turn("s", "t2", t2 + 1).unwrap().unwrap();
        assert_eq!(
            (
                second.entry,
                second.text.as_str(),
                second.ended_at,
                second.entries_before
            ),
            (Some(t2), "go", None, 1)
        );
        assert!(!second.started_at.is_empty());
    }

    /// A page's read takes entries newest first until its limit or its
    /// byte budget, whichever comes first, keeps the newest whatever it
    /// weighs, and says whether an older one was left.
    #[test]
    fn a_page_read_stops_at_its_limit_or_its_budget() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        for n in 0..20 {
            db.write(
                "s",
                "acp_update",
                &acp(
                    json!({"sessionUpdate": "tool_call_update", "toolCallId": format!("call-{n}"),
                            "title": "x".repeat(1000), "status": "completed"}),
                ),
            );
        }
        assert!(db.store.catch_up("s").unwrap().done);
        let conn = db.conn();
        // The budget is of the items' JSON as a page gets it, whatever
        // the row holds (`pack`).
        let sizes: Vec<usize> = db
            .store
            .entries_before("s", None, 3)
            .unwrap()
            .iter()
            .map(|e| serde_json::to_string(&e.item).unwrap().len())
            .collect();
        assert!(sizes.iter().all(|size| *size > 1000));
        let read = |limit: u32, budget: usize| {
            let (entries, older) = db.store.entries_before_in(&conn, "s", None, limit, budget).unwrap();
            (entries.iter().map(|e| e.entry).collect::<Vec<_>>(), older)
        };
        // Within the budget: the two newest, the third left.
        assert_eq!(read(1000, sizes[0] + sizes[1]), (vec![21, 20], true));
        // Under a budget too small for one: the newest alone.
        assert_eq!(read(1000, 1), (vec![21], true));
        // The limit first.
        assert_eq!(read(3, usize::MAX), (vec![21, 20, 19], true));
        // Everything, nothing left.
        assert_eq!(read(1000, usize::MAX).0.len(), 21);
        assert!(!read(1000, usize::MAX).1);
        assert_eq!(read(21, usize::MAX), (read(1000, usize::MAX).0, false));
    }

    /// A page's reads (the state, the entries, the turn, the questions)
    /// are of one snapshot: an index reset and partly rebuilt meanwhile
    /// does not give a page from two generations.
    #[test]
    fn a_page_is_read_from_one_snapshot() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "s");
        assert!(db.store.catch_up("s").unwrap().done);
        let whole = db.entries("s");
        let reader = db.conn();
        reader.execute_batch("BEGIN").unwrap();
        let generation: i64 = reader
            .query_row(
                "SELECT generation FROM view_index_state WHERE session_id = 's'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(generation, 1);
        // Meanwhile: the index starts over and gets one small batch in.
        db.store.reset_index("s").unwrap();
        assert!(!db.store.index_session("s", 3).unwrap().done);
        let page = |conn: &Connection| -> Value {
            match crate::view::read_entry_page_in(&db.store, conn, "s", crate::view::EntryAt::Last, 10, 1 << 20)
                .unwrap()
            {
                crate::view::EntryRead::Page(text) => serde_json::from_str(&text).unwrap(),
                other => panic!("{other:?}"),
            }
        };
        let old = page(&reader);
        assert_eq!(old["generation"], 1);
        assert_eq!(old["items"].as_array().unwrap().len(), 10);
        assert_eq!(old["entries"], whole.len() as i64);
        assert_eq!(old["items"][9]["entry"], whole.len() as i64);
        reader.execute_batch("COMMIT").unwrap();
        // After it: the new generation, as far as it got.
        let new = page(&db.conn());
        assert_eq!(new["generation"], 2);
        assert!(new["items"].as_array().unwrap().len() < 10);
        assert!(new["entries"].as_i64().unwrap() < whole.len() as i64);
    }

    /// A page gives the index about a second to catch up; a session with
    /// more behind than that answers that the index is being built, with
    /// how far it is, and gives the page once it is in.
    #[test]
    fn a_page_gives_up_catching_up_after_its_time_and_says_the_index_is_building() {
        let db = Db::open();
        db.session("s");
        db.write("s", "user_turn", &turn("t1"));
        db.conn()
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                 INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
                 SELECT 's', NULL, 'operator_resumed', '{}', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?2 FROM n",
                params![i64::from(BATCH) + 100, db.store.owner_id()],
            )
            .unwrap();
        let read = |time: Duration| {
            crate::view::read_entry_page(&db.store, "s", crate::view::EntryAt::Last, 10, 1 << 20, time)
        };
        let crate::view::EntryRead::Building { indexed_to, revision } = read(Duration::ZERO) else {
            panic!("a page before the index is in")
        };
        assert!(indexed_to > 0 && indexed_to < revision, "{indexed_to} of {revision}");
        assert_eq!(revision, db.store.revision("s").unwrap());
        // Given the time, the page, with everything in.
        let crate::view::EntryRead::Page(page) = read(Duration::from_secs(60)) else {
            panic!("no page")
        };
        let page: Value = serde_json::from_str(&page).unwrap();
        assert_eq!(page["revision"], revision);
        assert_eq!(page["entries"], i64::from(BATCH) + 100 + 1);
    }

    /// Two readers find a session with no index: the one that comes second
    /// to the write lock leaves the first's row, and what was built on it
    /// since, as they are, and both are told the same generation.
    #[test]
    fn a_state_row_made_meanwhile_is_kept() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "s");
        let other = Store::open(&db.path).unwrap();
        let generation = db
            .store
            .index_generation_between("s", || {
                assert_eq!(other.index_generation("s").unwrap(), 1);
                assert!(other.catch_up("s").unwrap().done);
            })
            .unwrap();
        assert_eq!(generation, 1);
        assert_eq!(db.state("s").indexed_to, db.store.revision("s").unwrap());
        same("built meanwhile", &db.entries("s"), &db.whole("s"));
    }

    /// A reader that found no row, overtaken by another reader's row and
    /// by a root learnt late on it: it is told the reset's generation and
    /// does not take it back, so the other reader's anchor stays stale.
    #[test]
    fn a_reset_meanwhile_is_not_undone_by_a_reader() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "s");
        let other = Store::open(&db.path).unwrap();
        let generation = db
            .store
            .index_generation_between("s", || {
                assert_eq!(other.index_generation("s").unwrap(), 1);
                other.reset_index("s").unwrap();
            })
            .unwrap();
        assert_eq!(generation, 2);
        assert_eq!(db.state("s").generation, 2);
        let progress = db.store.catch_up("s").unwrap();
        assert!(progress.done);
        assert_eq!(progress.generation, 2, "the build is no change of generation");
    }

    /// A generation read before the first build is the build's, and a
    /// reset before that build is a change: the next read tells it.
    #[test]
    fn a_generation_read_before_the_first_build_changes_by_a_reset_alone() {
        let db = Db::open();
        db.recorded(RECORDINGS[0], "built");
        db.recorded(RECORDINGS[0], "reset");
        for session in ["built", "reset"] {
            assert_eq!(db.store.index_generation(session).unwrap(), 1);
        }
        assert_eq!(db.store.catch_up("built").unwrap().generation, 1);
        assert_eq!(db.store.index_generation("built").unwrap(), 1);
        db.store.reset_index("reset").unwrap();
        assert_eq!(db.store.index_generation("reset").unwrap(), 2);
        assert_eq!(db.store.catch_up("reset").unwrap().generation, 2);
        assert_eq!(db.store.index_generation("reset").unwrap(), 2);
    }

    #[test]
    fn the_component_leaves_the_stores_own_version_alone() {
        let db = Db::open();
        let conn = db.conn();
        let version: i64 = conn
            .query_row(
                "SELECT version FROM schema_versions WHERE component = ?1",
                [COMPONENT],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(version as usize, MIGRATIONS.len());
        let user_version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(user_version as usize, crate::store::MIGRATIONS.len());
        // A binary from before the component opens the database as ever.
        let mut again = db.conn();
        hennery_kernel::db::migrate(&mut again, crate::store::MIGRATIONS).unwrap();
    }
}
