//! Independent board readers; raw facts are fetched only by qualified links.

use super::super::{
    REFRESH,
    reader::{self, Reader},
};
use crate::cli::{
    board_group, board_names,
    config::{Config, io_error},
    org::{calls::settings::Settings, peers, rail, records, seats, typed},
    owner_commands, owner_for_board_quiet,
    participant::Session,
    reader_seats,
};
use malak::Error;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
};

#[derive(Clone)]
pub(super) struct Snapshot {
    pub revision: u64,
    pub id: String,
    pub name: String,
    pub label: String,
    pub name_unique: bool,
    pub issue: Option<String>,
    pub failure: Option<Error>,
    pub stopped: bool,
    pub older: bool,
    pub status: Value,
    pub facts: Arc<Vec<Value>>,
    pub peer_replies: Arc<Vec<Value>>,
    pub roster: Option<seats::Roster>,
    pub settings: Settings,
    pub reader: Option<Arc<Reader>>,
}

impl Snapshot {
    fn new(path: &Path, name: String) -> Self {
        Self {
            revision: 0,
            id: board_names::id(&board_group::Entry::read(path.to_owned()))
                .unwrap_or_else(|| format!("unavailable:{}", path.display())),
            label: name.clone(),
            name,
            name_unique: false,
            issue: Some("connecting…".into()),
            failure: None,
            stopped: false,
            older: false,
            status: Value::Null,
            facts: Arc::new(Vec::new()),
            peer_replies: Arc::new(Vec::new()),
            roster: None,
            settings: Settings::default(),
            reader: None,
        }
    }
}

enum Request {
    Link(Value, Sender<Result<Option<Value>, Error>>),
}

pub(super) struct Watch {
    pub snapshot: Arc<Mutex<Snapshot>>,
    requests: Option<Sender<Request>>,
}

impl Watch {
    pub fn start(
        path: PathBuf,
        name: String,
        authority: Arc<super::Authority>,
    ) -> Result<Self, Error> {
        let snapshot = Arc::new(Mutex::new(Snapshot::new(&path, name)));
        let observed = snapshot.clone();
        let (send, receive) = mpsc::channel();
        thread::Builder::new()
            .name("mailbox-owner-board".into())
            .spawn(move || watch(&path, observed, receive, authority))
            .map_err(io_error)?;
        Ok(Self {
            snapshot,
            requests: Some(send),
        })
    }

    pub fn link(&self, link: Value) -> Result<Receiver<Result<Option<Value>, Error>>, Error> {
        let (send, reply) = mpsc::channel();
        self.requests
            .as_ref()
            .ok_or_else(|| Error::unavailable("owner mailbox closed"))?
            .send(Request::Link(link, send))
            .map_err(|_| Error::unavailable("owner reader stopped"))?;
        Ok(reply)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.requests.take();
        let reader = self.snapshot.lock().unwrap().reader.clone();
        if let Some(reader) = reader {
            reader.release();
        }
    }
}

#[derive(Default)]
struct Cache(BTreeMap<(String, String, u64), Value>);

impl Cache {
    fn fetch(
        &mut self,
        session: &mut Session,
        channel: &str,
        creation: &str,
        position: u64,
    ) -> Result<(), Error> {
        let key = (channel.into(), creation.into(), position);
        if !self.0.contains_key(&key)
            && let Some(mut record) = records::at_creation(session, channel, creation, position)?
        {
            if let Ok(text) = String::from_utf8(typed::bytes(&record)?) {
                record["body"] = json!(text);
            }
            self.0.insert(key, record);
        }
        Ok(())
    }

    fn refresh(
        &mut self,
        id: &str,
        name: &str,
        name_unique: bool,
        status: &Value,
        peer_replies: &[Value],
        session: &mut Session,
    ) -> Result<(), Error> {
        let channels = status["channels"]
            .as_array()
            .ok_or_else(|| Error::unavailable("owner status has no channels"))?;
        self.0.retain(|(name, creation, position), _| {
            channels.iter().any(|channel| {
                channel["name"] == *name
                    && channel["creation"] == *creation
                    && *position >= channel["floor"].as_u64().unwrap_or(1)
                    && *position < channel["head"].as_u64().unwrap_or(1)
            })
        });
        for channel in channels {
            let channel_name = channel["name"].as_str().unwrap_or("");
            if !reader::CHANNELS.contains(&channel_name) {
                continue;
            }
            let creation = channel["creation"]
                .as_str()
                .ok_or_else(|| Error::unavailable("channel has no creation"))?;
            for position in
                channel["floor"].as_u64().unwrap_or(1)..channel["head"].as_u64().unwrap_or(1)
            {
                self.fetch(session, channel_name, creation, position)?;
            }
        }
        // Rail links are evidence for pulse. Resolve only those published
        // links, never enumerate an agent inbox or the raw lead channel.
        for (channel, creation, position) in
            rail::published_links(self.0.values(), id, name_unique.then_some(name))
        {
            if channels.iter().any(|known| {
                known["name"] == channel
                    && known["creation"] == creation
                    && position >= known["floor"].as_u64().unwrap_or(1)
                    && position < known["head"].as_u64().unwrap_or(1)
            }) {
                self.fetch(session, &channel, &creation, position)?;
            }
        }
        for pointer in peer_replies {
            let link = &pointer["link"];
            if link[0] == id
                && let (Some(channel), Some(creation), Some(position)) =
                    (link[1].as_str(), link[2].as_str(), link[3].as_u64())
            {
                self.fetch(session, channel, creation, position)?;
            }
        }
        Ok(())
    }
}

fn watch(
    path: &Path,
    snapshot: Arc<Mutex<Snapshot>>,
    requests: Receiver<Request>,
    authority: Arc<super::Authority>,
) {
    let mut reader: Option<Arc<Reader>> = None;
    let mut session = None;
    let mut blocked: Option<Error> = None;
    let mut cache = Cache::default();
    loop {
        let result = (|| {
            let settings = Config::read(Some(path.to_owned()))?.board;
            if !board_group::is_running(&settings)? {
                return Ok(false);
            }
            let (mut owner, version, _) = owner_for_board_quiet(&settings)?;
            let mut status = owner_commands::status(&mut owner, &[])?;
            if let Some(error) = &blocked {
                return Err(error.clone());
            }
            if reader.is_none() {
                match Reader::acquire(path, &authority) {
                    Ok(found) => {
                        reader = Some(Arc::new(found));
                        snapshot.lock().unwrap().reader = reader.clone();
                    }
                    Err(error) => {
                        blocked = Some(error.clone());
                        return Err(error);
                    }
                }
            }
            if session.is_none() {
                session = Some(reader.as_ref().unwrap().open()?);
            }
            // The newly enrolled reader must not appear as an agent row.
            if let Some(people) = status["participants"].as_array_mut() {
                let registry = reader_seats::Registry::at(&settings.state)?;
                people.retain(|person| !registry.contains(person["id"].as_str().unwrap_or("")));
            }
            let id = board_names::id(&board_group::Entry::read(path.to_owned()))
                .ok_or_else(|| Error::unavailable("cannot read the board's pinned identity"))?;
            let (name, name_unique) = {
                let current = snapshot.lock().unwrap();
                (current.name.clone(), current.name_unique)
            };
            let active = session.as_mut().unwrap();
            let roster = seats::find(path)?;
            let peer_replies = match roster.as_ref().filter(|roster| roster.is_top(&id)) {
                Some(roster) => peers::owner_replies(roster, &status)?,
                None => Vec::new(),
            };
            cache.refresh(&id, &name, name_unique, &status, &peer_replies, active)?;
            let options = Settings::resolve(roster.as_ref().map(|r| &r.calls), &settings.calls)?;
            let facts: Vec<_> = cache.0.values().cloned().collect();
            let mut current = snapshot.lock().unwrap();
            current.id = id;
            if current.facts.as_ref() != &facts {
                current.facts = Arc::new(facts);
            }
            if current.peer_replies.as_ref() != &peer_replies {
                current.peer_replies = Arc::new(peer_replies);
            }
            current.issue = None;
            current.failure = None;
            current.stopped = false;
            current.older = version.mismatch().is_some();
            current.status = status;
            current.roster = roster;
            current.settings = options;
            Ok(true)
        })();
        match result {
            Ok(true) => (),
            Ok(false) => {
                let mut current = snapshot.lock().unwrap();
                current.issue = Some("stopped".into());
                current.failure = Some(Error::unavailable("board is stopped"));
                current.stopped = true;
                session = None;
            }
            Err(error) => {
                let message = error.to_string();
                let prefix = format!("Configuration {}: ", path.display());
                let mut current = snapshot.lock().unwrap();
                current.issue = Some(message.strip_prefix(&prefix).unwrap_or(&message).to_owned());
                current.failure = Some(error);
                session = None;
            }
        }
        {
            let mut current = snapshot.lock().unwrap();
            current.revision = current.revision.wrapping_add(1);
        }
        let next = std::time::Instant::now() + REFRESH;
        loop {
            match requests.recv_timeout(next.saturating_duration_since(std::time::Instant::now())) {
                Ok(Request::Link(link, reply)) => {
                    let result = (|| {
                        if session.is_none() {
                            session = Some(
                                reader
                                    .as_ref()
                                    .ok_or_else(|| Error::unavailable("owner reader is not ready"))?
                                    .open()?,
                            );
                        }
                        if link[0] != snapshot.lock().unwrap().id {
                            return Err(Error::refused("the link names another board"));
                        }
                        let (Some(channel), Some(creation), Some(position)) =
                            (link[1].as_str(), link[2].as_str(), link[3].as_u64())
                        else {
                            return Err(Error::refused("invalid message link"));
                        };
                        records::at_creation(session.as_mut().unwrap(), channel, creation, position)
                    })();
                    let _ = reply.send(result);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

pub(super) fn address(board: &str, record: &Value) -> Value {
    json!([
        board,
        record["channel"],
        record["creation"],
        record["position"]
    ])
}

pub(super) fn wire_record(record: &Value) -> Value {
    let mut value = record.clone();
    if let Some(text) = record["body"].as_str() {
        value["body"] = json!(text.as_bytes());
    }
    value
}
