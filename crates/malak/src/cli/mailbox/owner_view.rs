//! The owner's row: calls and pulse, with briefs, rail and qualified links on demand.

use super::{REFRESH, terminal::RestoreTerminal};
use crate::cli::{
    board_group::Entry,
    board_names, briefs,
    caller_policy::owner_reader::Authority,
    config,
    org::{calls, pulse, rail, typed},
    output,
};
use malak::Error;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

mod data;
mod identity;
mod query;
mod screen;
use data::{Snapshot, Watch};
pub(super) use query::{questions, trace};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Calls,
    Pulse,
    Briefs,
    Rail,
    Orders,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Calls,
        Self::Pulse,
        Self::Briefs,
        Self::Rail,
        Self::Orders,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Calls => "Calls",
            Self::Pulse => "Pulse",
            Self::Briefs => "Briefs",
            Self::Rail => "Rail",
            Self::Orders => "Orders",
        }
    }
}

struct Row {
    path: Option<PathBuf>,
    label: String,
    board: bool,
    archive: bool,
}
struct Item {
    text: String,
    link: Option<Value>,
    colour: String,
}

struct View {
    tab: Tab,
    boards_focus: bool,
    board_row: usize,
    item: usize,
    digest: bool,
    opened: BTreeSet<PathBuf>,
    archives: BTreeSet<PathBuf>,
    raw: Option<String>,
    raw_scroll: u16,
    input: Option<String>,
    pending: Option<Receiver<Result<Option<Value>, Error>>>,
    help: bool,
    trace: Option<String>,
    opened_link: Option<Value>,
    opened_label: String,
    return_row: Option<usize>,
    one_board: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            tab: Tab::Calls,
            boards_focus: false,
            board_row: 0,
            item: 0,
            digest: false,
            opened: BTreeSet::new(),
            archives: BTreeSet::new(),
            raw: None,
            raw_scroll: 0,
            input: None,
            pending: None,
            help: false,
            trace: None,
            opened_link: None,
            opened_label: String::new(),
            return_row: None,
            one_board: false,
        }
    }
}

struct Model {
    calls: calls::Projection,
    pulse: BTreeMap<String, Value>,
    orders: Vec<Value>,
    rails: BTreeMap<String, Vec<Value>>,
}

fn project(
    snapshots: &[(PathBuf, Snapshot)],
    identities: &identity::Index,
    now: u64,
) -> Result<Model, Error> {
    let facts: BTreeMap<_, _> = snapshots
        .iter()
        .map(|(_, board)| {
            (
                board.id.clone(),
                board
                    .facts
                    .iter()
                    .map(|record| identities.normalize(record))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let options = snapshots
        .iter()
        .map(|(_, board)| (board.id.clone(), board.settings.clone()))
        .collect();
    let roster = snapshots
        .iter()
        .find_map(|(_, board)| board.roster.as_ref());
    let top = roster
        .filter(|r| r.top_lead.is_some())
        .and_then(|r| r.top_board_id.clone());
    let ready_board = roster.and_then(|r| r.top_board_id.clone());
    let candidate = roster
        .and_then(|r| r.candidate.as_ref())
        .and_then(|c| c["id"].as_str());
    let calls = calls::project_with_settings(
        &facts,
        top.as_deref(),
        candidate,
        ready_board.as_deref(),
        &options,
    );
    let answers: BTreeSet<_> = calls
        .answers
        .iter()
        .map(|(question, answer)| data::address(&question.0, answer).to_string())
        .collect();
    let resolve = |link: &Value| {
        let record = facts.get(link[0].as_str()?)?.iter().find(|record| {
            record["channel"] == link[1]
                && record["creation"] == link[2]
                && record["position"] == link[3]
        })?;
        if record["sender"] == "lead"
            && record["kind"] == "note"
            && record["headers"]["reply_to"][0] == "questions"
            && !answers.contains(&link.to_string())
        {
            return None;
        }
        Some(record.clone())
    };
    let messages: BTreeMap<_, Vec<_>> = facts
        .iter()
        .map(|(id, records)| {
            (
                id.clone(),
                records
                    .iter()
                    .filter(|record| record["channel"] == "rail")
                    .cloned()
                    .collect(),
            )
        })
        .collect();
    let peers = snapshots
        .iter()
        .map(|(_, board)| {
            (
                board.id.clone(),
                board
                    .issue
                    .is_none()
                    .then(|| rail::project(&board.id, &messages[&board.id], resolve)),
            )
        })
        .collect();
    let mut rows = BTreeMap::new();
    let mut rails = BTreeMap::new();
    for (_, board) in snapshots {
        let events = rail::project_with_peers(&board.id, &messages[&board.id], resolve, &peers);
        let timing = pulse::timing(board.roster.as_ref(), now)?;
        rows.insert(
            board.id.clone(),
            pulse::row(
                &board.id,
                &facts[&board.id],
                &events,
                &calls.open(Some(&board.id)),
                now,
                board.issue.is_none(),
                false,
                &timing,
            ),
        );
        if let Some(issue) = &board.issue {
            rows.get_mut(&board.id).unwrap()["reason"] = json!(issue);
        }
        rails.insert(board.id.clone(), events);
    }
    Ok(Model {
        calls,
        pulse: rows,
        rails,
        orders: {
            let mut index = crate::cli::org::orders::Index {
                roster: roster.cloned(),
                facts: facts.clone(),
                ..Default::default()
            };
            index.project(8);
            index.owner_items(now)
        },
    })
}

fn rows(snapshots: &[(PathBuf, Snapshot)], view: &View) -> Vec<Row> {
    let mut rows = Vec::new();
    if snapshots.len() > 1 {
        rows.push(Row {
            path: None,
            label: "All boards".into(),
            board: false,
            archive: false,
        });
    }
    for (path, board) in snapshots {
        let suffix = if board.stopped {
            "○ stopped".into()
        } else if let Some(issue) = &board.issue {
            format!("✕ {}", output::display(issue))
        } else if board.older {
            "● ⚠ older build, restart".into()
        } else {
            "●".into()
        };
        rows.push(Row {
            path: Some(path.clone()),
            label: format!("{} {suffix}", output::display(&board.label)),
            board: true,
            archive: false,
        });
        if !view.opened.contains(path) {
            continue;
        }
        let people: Vec<_> = board.status["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        for person in people.iter().filter(|person| person["revoked"] == false) {
            rows.push(Row {
                path: Some(path.clone()),
                label: format!(
                    "  @{}",
                    output::display(person["name"].as_str().unwrap_or(""))
                ),
                board: false,
                archive: false,
            });
        }
        let archived: Vec<_> = people
            .into_iter()
            .filter(|person| person["revoked"] == true)
            .collect();
        rows.push(Row {
            path: Some(path.clone()),
            label: format!("  Archived ({})", archived.len()),
            board: false,
            archive: true,
        });
        if view.archives.contains(path) {
            for person in archived {
                rows.push(Row {
                    path: Some(path.clone()),
                    label: format!(
                        "    @{}",
                        output::display(person["name"].as_str().unwrap_or(""))
                    ),
                    board: false,
                    archive: false,
                });
            }
        }
    }
    rows
}

fn items(
    snapshots: &[(PathBuf, Snapshot)],
    model: &Model,
    scope: Option<&PathBuf>,
    view: &View,
    identities: &identity::Index,
) -> Vec<Item> {
    let selected = snapshots
        .iter()
        .filter(|(path, _)| scope.is_none_or(|scope| scope == path));
    let mut items = Vec::new();
    if let Some(trace) = &view.trace {
        for (_, board) in selected {
            for record in board.facts.iter().rev().filter(|record| {
                super::reader::CHANNELS.contains(&record["channel"].as_str().unwrap_or(""))
                    && record["headers"]["trace"] == *trace
            }) {
                items.push(Item {
                    text: format!(
                        "{} · {} #{}\n{}",
                        board.label,
                        record["channel"].as_str().unwrap_or(""),
                        record["position"],
                        typed::text(record)
                    ),
                    link: Some(data::address(&board.id, record)),
                    colour: String::new(),
                });
            }
        }
        annotate(&mut items, snapshots, identities);
        return items;
    }
    match view.tab {
        Tab::Orders => {
            for order in &model.orders {
                if scope.is_some_and(|scope| {
                    !snapshots
                        .iter()
                        .any(|(path, board)| path == scope && order["board"] == board.id)
                }) {
                    continue;
                }
                items.push(Item {
                    text: format!(
                        "From {} · audience {} · {} at {} · {} tasks\n{}",
                        order["sender"].as_str().unwrap_or(""),
                        order["audience"].as_str().unwrap_or(""),
                        order["state"].as_str().unwrap_or(""),
                        order["end"],
                        order["tasks"],
                        order["text"].as_str().unwrap_or("")
                    ),
                    link: Some(json!([
                        order["board"],
                        "orders",
                        order["creation"],
                        order["position"]
                    ])),
                    colour: String::new(),
                });
            }
        }
        Tab::Calls => {
            let name = scope
                .and_then(|path| snapshots.iter().find(|(p, _)| p == path))
                .map(|(_, board)| board.id.as_str());
            let mut calls = model.calls.open(name);
            calls.sort_by_key(|call| {
                (
                    std::cmp::Reverse(call["severity"].as_u64()),
                    std::cmp::Reverse(call["at_ms"].as_u64()),
                )
            });
            for call in calls
                .into_iter()
                .filter(|call| (call["delivery"] == "digest") == view.digest)
            {
                items.push(Item {
                    text: format!(
                        "{} · {}\n{}{}",
                        call["level"].as_str().unwrap_or(""),
                        call["subject"].as_str().unwrap_or(""),
                        if scope.is_none() && snapshots.len() > 1 {
                            format!(
                                "[BOARD: {}] · ",
                                snapshots
                                    .iter()
                                    .find(|(_, board)| call["board"] == board.id)
                                    .map(|(_, board)| board.label.to_uppercase())
                                    .unwrap_or_default()
                            )
                        } else {
                            String::new()
                        },
                        call["link"]
                    ),
                    link: Some(call["link"].clone()),
                    colour: match call["delivery"].as_str() {
                        Some("tick") => "red",
                        Some("listed") => "orange",
                        _ => "blue",
                    }
                    .into(),
                });
            }
            for note in &model.calls.notes {
                if name.is_none_or(|name| note["board"] == name)
                    && let Some(issue) = identities.ambiguity(note["text"].as_str().unwrap_or(""))
                {
                    items.push(Item {
                        text: issue,
                        link: Some(note["link"].clone()),
                        colour: String::new(),
                    });
                }
            }
            if !view.digest {
                items.extend(peer_replies(snapshots, scope));
            }
        }
        Tab::Pulse => {
            for (_, board) in selected {
                let row = &model.pulse[&board.id];
                items.push(Item {
                    text: format!(
                        "{} · {} · {}\n{} · {} open / {} calls / {} finished today",
                        board.label,
                        row["colour"].as_str().unwrap_or(""),
                        row["on"].as_str().unwrap_or("idle"),
                        row["reason"].as_str().unwrap_or(""),
                        row["counts"]["started"],
                        row["counts"]["calls"],
                        row["counts"]["finished"]
                    ),
                    link: row["blocker"]["link"]
                        .is_array()
                        .then(|| row["blocker"]["link"].clone()),
                    colour: row["colour"].as_str().unwrap_or("").into(),
                });
            }
        }
        Tab::Briefs => {
            for (_, board) in selected {
                if let Ok(briefs) = briefs::project(&board.id, &board.facts) {
                    for brief in briefs
                        .into_iter()
                        .rev()
                        .filter(|brief| brief.status.is_none_or(|status| status == "current"))
                    {
                        items.push(Item {
                            text: format!(
                                "{} · {}\n{}",
                                board.label,
                                brief.title.as_deref().unwrap_or("Information"),
                                brief.kind.as_deref().unwrap_or("information")
                            ),
                            link: Some(json!([
                                brief.link.board,
                                brief.link.channel,
                                brief.link.creation,
                                brief.link.position
                            ])),
                            colour: String::new(),
                        });
                    }
                }
            }
        }
        Tab::Rail => {
            for (_, board) in selected {
                for event in model.rails[&board.id].iter().rev() {
                    let own = json!([
                        board.id,
                        event["channel"],
                        event["creation"],
                        event["position"]
                    ]);
                    items.push(Item {
                        text: format!(
                            "{} · {} · {}\n{}",
                            board.label,
                            event["event"].as_str().unwrap_or("information"),
                            event["subject"].as_str().unwrap_or(""),
                            event["text"].as_str().unwrap_or("")
                        ),
                        link: Some(if event["link"].is_array() {
                            event["link"].clone()
                        } else {
                            own
                        }),
                        colour: String::new(),
                    });
                }
            }
        }
    }
    annotate(&mut items, snapshots, identities);
    items
}

fn peer_replies(snapshots: &[(PathBuf, Snapshot)], scope: Option<&PathBuf>) -> Vec<Item> {
    snapshots
        .iter()
        .filter(|(path, _)| scope.is_none_or(|scope| scope == path))
        .flat_map(|(_, board)| {
            board.peer_replies.iter().rev().map(|pointer| {
                let link = &pointer["link"];
                let first = board
                    .facts
                    .iter()
                    .find(|record| data::address(&board.id, record) == *link)
                    .map(typed::text)
                    .and_then(|text| text.lines().next().map(str::to_owned))
                    .unwrap_or_else(|| "Open reply".into());
                Item {
                    text: format!(
                        "Peer reply from {} · {} peers #{}\n{first}",
                        pointer["sender"].as_str().unwrap_or("lead"),
                        board.label,
                        link[3],
                    ),
                    link: Some(link.clone()),
                    colour: String::new(),
                }
            })
        })
        .collect()
}

fn annotate(items: &mut [Item], snapshots: &[(PathBuf, Snapshot)], identities: &identity::Index) {
    for item in items {
        let Some(link) = &item.link else { continue };
        let issue = if let Err(error) = identities.resolve(link[0].as_str().unwrap_or("")) {
            error
                .to_string()
                .starts_with("ambiguous board")
                .then(|| error.to_string())
        } else {
            snapshots
                .iter()
                .find(|(_, board)| link[0] == board.id)
                .and_then(|(_, board)| {
                    board.facts.iter().find(|record| {
                        record["channel"] == link[1]
                            && record["creation"] == link[2]
                            && record["position"] == link[3]
                    })
                })
                .and_then(|record| identities.ambiguity(&typed::text(record)))
        };
        if let Some(issue) = issue
            && !item.text.contains(&issue)
        {
            item.text.push('\n');
            item.text.push_str(&issue);
        }
    }
}

fn discover(
    explicit: &Option<PathBuf>,
    watches: &mut BTreeMap<PathBuf, Watch>,
    authority: &Arc<Authority>,
) -> Result<identity::Index, Error> {
    let identities = identity::Index::read(explicit.as_ref())?;
    let entries = match explicit {
        Some(path) => vec![Entry::read(path.clone())],
        None => board_names::list_quiet()?,
    };
    let paths: BTreeSet<_> = entries.iter().map(|entry| entry.path.clone()).collect();
    watches.retain(|path, _| paths.contains(path));
    for entry in entries {
        let name = board_names::name(&entry);
        if let Some(watch) = watches.get(&entry.path) {
            watch.snapshot.lock().unwrap().name = name;
        } else {
            watches.insert(
                entry.path.clone(),
                Watch::start(entry.path, name, authority.clone())?,
            );
        }
    }
    for watch in watches.values() {
        let mut current = watch.snapshot.lock().unwrap();
        current.name_unique = identities.unique(&current.name);
    }
    Ok(identities)
}

fn snapshots(
    watches: &BTreeMap<PathBuf, Watch>,
    identities: &identity::Index,
) -> Vec<(PathBuf, Snapshot)> {
    let mut snapshots: Vec<_> = watches
        .iter()
        .map(|(path, watch)| (path.clone(), watch.snapshot.lock().unwrap().clone()))
        .collect();
    for (_, board) in &mut snapshots {
        board.label = identities.label(&board.id, &board.name);
    }
    snapshots.sort_by_key(|(path, board)| (board.name.clone(), path.clone()));
    snapshots
}

fn open(
    watches: &BTreeMap<PathBuf, Watch>,
    identities: &identity::Index,
    mut link: Value,
    view: &mut View,
) {
    let id = match identities.resolve(link[0].as_str().unwrap_or("")) {
        Ok(id) => id,
        Err(error) => {
            view.raw = Some(error.to_string());
            return;
        }
    };
    link[0] = json!(id);
    view.opened_link = Some(link.clone());
    let matches: Vec<_> = watches
        .values()
        .filter(|watch| watch.snapshot.lock().unwrap().id == id)
        .collect();
    if matches.len() != 1 {
        view.raw =
            Some("The linked board is outside this view. Use malak mailbox for all boards.".into());
        return;
    }
    view.opened_label = identities.label(&id, &matches[0].snapshot.lock().unwrap().name);
    match matches[0].link(link) {
        Ok(reply) => {
            view.pending = Some(reply);
            view.raw = Some("Opening linked message…".into());
        }
        Err(error) => view.raw = Some(error.to_string()),
    }
    view.raw_scroll = 0;
}

fn poll_link(view: &mut View) {
    let Some(reply) = &view.pending else { return };
    let value = match reply.try_recv() {
        Ok(value) => value,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err(Error::unavailable("owner reader stopped")),
    };
    view.pending = None;
    view.raw = Some(match value {
        Ok(Some(record)) => format!(
            "@{} → @{} · {} #{} · [BOARD: {}]\nLink {}\nGrade {} · Trace {}\n\n{}",
            record["sender_name"].as_str().unwrap_or_else(
                || crate::cli::output::sender_name_or_id(record["sender"].as_str().unwrap_or(""))
            ),
            record["channel"].as_str().unwrap_or(""),
            record["kind"].as_str().unwrap_or(""),
            record["position"],
            view.opened_label.to_uppercase(),
            view.opened_link.as_ref().unwrap_or(&Value::Null),
            record["grade"].as_str().unwrap_or(""),
            record["headers"]["trace"].as_str().unwrap_or("—"),
            typed::text(&record)
        ),
        Ok(None) => "The linked message is no longer retained in that creation.".into(),
        Err(error) => error.to_string(),
    });
}

pub(super) fn check(config: Option<PathBuf>) -> Result<(), Error> {
    let settings = config::Config::read(config)?.board;
    crate::cli::owner_for_board(&settings).map(drop)
}

pub(super) fn run(
    config: Option<PathBuf>,
    plain: bool,
    trace: Option<String>,
) -> Result<(), Error> {
    let authority = Authority::capture(config.clone())?;
    if plain || config.is_some() {
        check(config.clone())?;
    }
    let config = if plain && config.is_none() {
        Some(config::default_path()?)
    } else {
        config
    };
    let mut watches = BTreeMap::new();
    let mut identities = discover(&config, &mut watches, &authority)?;
    if plain {
        return plain_feed(config, watches, trace, authority);
    }
    let mut terminal = ratatui::try_init().map_err(config::io_error)?;
    let _restore = RestoreTerminal { live_view: false };
    let mut view = View {
        one_board: config.is_some(),
        trace,
        ..View::default()
    };
    let mut next = Instant::now();
    let mut revisions = Vec::new();
    let mut cached = None;
    loop {
        if Instant::now() >= next {
            identities = discover(&config, &mut watches, &authority)?;
            next = Instant::now() + REFRESH;
        }
        poll_link(&mut view);
        let snapshots = snapshots(&watches, &identities);
        let current: Vec<_> = snapshots
            .iter()
            .map(|(path, board)| {
                (
                    path.clone(),
                    board.revision,
                    board.id.clone(),
                    board.label.clone(),
                )
            })
            .collect();
        if cached.is_none() || current != revisions {
            cached = Some(project(&snapshots, &identities, output::now_ms())?);
            revisions = current;
        }
        let model = cached.as_ref().unwrap();
        let rows = rows(&snapshots, &view);
        view.board_row = view.board_row.min(rows.len().saturating_sub(1));
        let scope = rows.get(view.board_row).and_then(|row| row.path.as_ref());
        let items = items(&snapshots, model, scope, &view, &identities);
        view.item = view.item.min(items.len().saturating_sub(1));
        terminal
            .draw(|frame| screen::draw(frame, &snapshots, model, &rows, &items, &view))
            .map_err(config::io_error)?;
        if !event::poll(
            next.saturating_duration_since(Instant::now())
                .min(Duration::from_millis(100)),
        )
        .map_err(config::io_error)?
        {
            continue;
        }
        let Event::Key(key) = event::read().map_err(config::io_error)? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            break;
        }
        if let Some(input) = &mut view.input {
            match key.code {
                KeyCode::Esc => view.input = None,
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(ch) => input.push(ch),
                KeyCode::Enter => {
                    let link = serde_json::from_str::<calls::Link>(input);
                    view.input = None;
                    match link {
                        Ok(link)
                            if link.1.parse::<malak::ChannelName>().is_ok()
                                && link.2.parse::<malak::CreationId>().is_ok()
                                && link.3 > 0 =>
                        {
                            open(&watches, &identities, json!(link), &mut view)
                        }
                        _ => view.raw = Some(
                            "Use a qualified link: [\"board\",\"channel\",\"creation\",position]."
                                .into(),
                        ),
                    }
                }
                _ => (),
            }
            continue;
        }
        if view.raw.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    view.raw = None;
                    view.pending = None;
                }
                KeyCode::Up => view.raw_scroll = view.raw_scroll.saturating_sub(1),
                KeyCode::Down => view.raw_scroll = view.raw_scroll.saturating_add(1),
                KeyCode::Char('q') => break,
                _ => (),
            }
            continue;
        }
        match key.code {
            KeyCode::Char('q') => break,
            KeyCode::Char('?') => view.help = !view.help,
            KeyCode::Tab | KeyCode::BackTab => view.boards_focus = !view.boards_focus,
            KeyCode::Char('1'..='5') => {
                let KeyCode::Char(ch) = key.code else {
                    unreachable!()
                };
                view.tab = Tab::ALL[ch as usize - '1' as usize];
                view.trace = None;
                view.item = 0;
                view.boards_focus = false;
            }
            KeyCode::Char('d') => {
                view.digest = !view.digest;
                view.tab = Tab::Calls;
                view.trace = None;
                view.item = 0;
                view.boards_focus = false;
            }
            KeyCode::Char('o') => view.input = Some(String::new()),
            KeyCode::Char('t') if !view.boards_focus => {
                if let Some(link) = items.get(view.item).and_then(|item| item.link.as_ref())
                    && let Some((path, board)) = snapshots
                        .iter()
                        .find(|(_, board)| board.id == link[0].as_str().unwrap_or(""))
                    && let Some(trace) = board
                        .facts
                        .iter()
                        .find(|record| {
                            record["channel"] == link[1]
                                && record["creation"] == link[2]
                                && record["position"] == link[3]
                        })
                        .and_then(|record| record["headers"]["trace"].as_str())
                {
                    view.return_row = Some(view.board_row);
                    view.board_row = rows
                        .iter()
                        .position(|row| row.board && row.path.as_ref() == Some(path))
                        .unwrap_or(view.board_row);
                    view.trace = Some(trace.into());
                    view.item = 0;
                }
            }
            KeyCode::Esc => {
                view.board_row = view.return_row.take().unwrap_or(0);
                view.trace = None;
                view.item = 0;
                view.help = false;
            }
            KeyCode::Up if view.boards_focus => view.board_row = view.board_row.saturating_sub(1),
            KeyCode::Down if view.boards_focus => {
                view.board_row = (view.board_row + 1).min(rows.len().saturating_sub(1))
            }
            KeyCode::Up => view.item = view.item.saturating_sub(1),
            KeyCode::Down => view.item = (view.item + 1).min(items.len().saturating_sub(1)),
            KeyCode::Left if view.boards_focus => {
                if let Some(path) = scope {
                    view.opened.remove(path);
                }
            }
            KeyCode::Right | KeyCode::Enter if view.boards_focus => {
                if let Some(row) = rows.get(view.board_row)
                    && let Some(path) = &row.path
                {
                    if row.archive {
                        if !view.archives.remove(path) {
                            view.archives.insert(path.clone());
                        }
                    } else if row.board && !view.opened.remove(path) {
                        view.opened.insert(path.clone());
                    }
                }
            }
            KeyCode::Char('a') => {
                if let Some(path) = scope
                    && !view.archives.remove(path)
                {
                    view.archives.insert(path.clone());
                }
            }
            KeyCode::Enter => {
                if let Some(link) = items.get(view.item).and_then(|item| item.link.clone()) {
                    open(&watches, &identities, link, &mut view);
                }
            }
            _ => (),
        }
    }
    Ok(())
}

fn plain_feed(
    config: Option<PathBuf>,
    mut watches: BTreeMap<PathBuf, Watch>,
    trace: Option<String>,
    authority: Arc<Authority>,
) -> Result<(), Error> {
    let mut previous = String::new();
    let mut shown = BTreeSet::new();
    loop {
        let identities = discover(&config, &mut watches, &authority)?;
        let snapshots = snapshots(&watches, &identities);
        let model = project(&snapshots, &identities, output::now_ms())?;
        if let Some(trace) = &trace {
            let mut records: Vec<_> = snapshots
                .iter()
                .flat_map(|(_, board)| {
                    board
                        .facts
                        .iter()
                        .filter(|record| {
                            super::reader::CHANNELS
                                .contains(&record["channel"].as_str().unwrap_or(""))
                                && record["headers"]["trace"] == *trace
                        })
                        .map(|record| (&board.id, record))
                })
                .collect();
            records.sort_by_key(|(_, record)| {
                (
                    typed::at_ms(record),
                    record["channel"].to_string(),
                    record["position"].as_u64(),
                )
            });
            for (board, record) in records {
                if shown.insert(data::address(board, record).to_string()) {
                    let body = typed::bytes(record)?;
                    output::write(&crate::cli::participant::message_block(
                        record.as_object().unwrap(),
                        &body,
                    )?)?;
                }
            }
            std::thread::sleep(REFRESH);
            continue;
        }
        let mut text = String::from(
            "Owner mailbox · calls and pulse\nOne-board view: calls on other boards are not shown. Use malak mailbox for all boards.\n",
        );
        for (_, board) in &snapshots {
            if let Some(issue) = &board.issue {
                text.push_str(&format!("{} · {issue}\n", board.label));
            }
        }
        for row in model.pulse.values() {
            text.push_str(&format!(
                "{} · {} · {} · {}\n",
                snapshots
                    .iter()
                    .find(|(_, board)| row["lead"] == board.id)
                    .map(|(_, board)| board.label.as_str())
                    .unwrap_or(""),
                row["colour"].as_str().unwrap_or(""),
                row["on"].as_str().unwrap_or("idle"),
                row["reason"].as_str().unwrap_or("")
            ));
        }
        for call in model
            .calls
            .open(None)
            .iter()
            .filter(|call| call["delivery"] != "digest")
        {
            text.push_str(&calls::render(call));
        }
        for reply in peer_replies(&snapshots, None) {
            text.push_str(&format!("{}\nLink {}\n", reply.text, reply.link.unwrap()));
        }
        if text != previous {
            for line in text.lines() {
                output::line(format_args!("{}", output::display(line)))?;
            }
            previous = text;
        }
        std::thread::sleep(REFRESH);
    }
}
