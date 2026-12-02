//! Rebuild order views from originals read through the invoking Seat.

use super::{Level, Link, Order, owner, withdrawals};
use crate::cli::{
    board_id, caller_policy,
    config::{Config, io_error},
    org::{
        records,
        seats::{self, Reader, Roster},
        typed,
    },
    output,
    participant::{self, Session},
};
use malak::Error;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Duration,
};

pub(in crate::cli) struct View {
    pub config: PathBuf,
    pub board: String,
    pub id: String,
    pub level: Level,
    pub receiver_board: String,
    pub session: Session,
    pub index: Index,
    _owner_readers: Vec<crate::cli::mailbox::reader::Reader>,
}

#[derive(Default)]
pub(in crate::cli) struct Index {
    pub roster: Option<Roster>,
    pub orders: BTreeMap<Link, Order>,
    pub facts: BTreeMap<String, Vec<Value>>,
    pub local_sub: Option<(String, String)>,
}

impl std::ops::Deref for View {
    type Target = Index;
    fn deref(&self) -> &Index {
        &self.index
    }
}

impl std::ops::DerefMut for View {
    fn deref_mut(&mut self) -> &mut Index {
        &mut self.index
    }
}

impl View {
    pub fn for_reader(config: Option<PathBuf>) -> Result<Self, Error> {
        let home = seats::primary_home(config.clone())
            .map(|(home, _)| home)
            .ok();
        Self::open(home.or(config), false)
    }

    pub fn orders_for_reader(config: Option<PathBuf>) -> Result<Self, Error> {
        let home = seats::primary_home(config.clone())
            .map(|(home, _)| home)
            .ok();
        Self::open_with(home.or(config), false, true, None)
    }

    pub fn open_orders(config: Option<PathBuf>, wait: Option<Duration>) -> Result<Self, Error> {
        Self::open_with(config, false, true, wait)
    }

    pub fn open(config: Option<PathBuf>, writing: bool) -> Result<Self, Error> {
        Self::open_with(config, writing, false, None)
    }

    fn selected(config: Option<PathBuf>) -> Result<PathBuf, Error> {
        config
            .or_else(|| {
                participant::preview_seat(None)
                    .ok()
                    .and_then(|seat| crate::cli::caller::source(&seat))
            })
            .map_or_else(crate::cli::config::default_path, Ok)
    }

    pub fn lead(config: Option<PathBuf>) -> Result<Self, Error> {
        let selected = Self::selected(config)?;
        if caller_policy::selected_seat().is_none() && !caller_policy::bound_lead(&selected)? {
            return Err(Error::refused(
                "only a lead may create or answer work under an order",
            ));
        }
        let view = Self::open(Some(selected), true)?;
        if view.id != "lead" || !matches!(view.level, Level::Lead | Level::TopLead) {
            return Err(Error::refused(
                "only a lead may create or answer work under an order",
            ));
        }
        Ok(view)
    }

    fn open_with(
        config: Option<PathBuf>,
        writing: bool,
        orders_only: bool,
        wait: Option<Duration>,
    ) -> Result<Self, Error> {
        let selected = Self::selected(config)?;
        let mut owner_readers = Vec::new();
        let mut owner_authority = None;
        let (session, id, level) =
            if caller_policy::selected_seat().is_none() && !caller_policy::bound_lead(&selected)? {
                let (session, id) = if writing {
                    owner::open(&selected)?
                } else {
                    let (session, id, reader, authority) = owner::read(&selected)?;
                    owner_readers.push(reader);
                    owner_authority = Some(authority);
                    (session, id)
                };
                (session, id, Level::Owner)
            } else {
                let session = Session::open_with_wait(Some(selected.clone()), wait)?;
                let id = participant::preview_seat(Some(selected.clone()))?
                    .id()
                    .to_string();
                let level = if id == "lead" {
                    Level::Lead
                } else {
                    Level::Sub
                };
                (session, id, level)
            };
        let selected = std::path::absolute(selected).map_err(io_error)?;
        let board = board_id::read(&selected)?;
        let roster = seats::find(&selected)?;
        let level = if level == Level::Lead
            && roster
                .as_ref()
                .is_some_and(|roster| roster.is_top(&board) && roster.top_lead.is_some())
        {
            Level::TopLead
        } else {
            level
        };
        let mut view = Self {
            config: selected,
            board: board.clone(),
            id,
            level,
            receiver_board: board.clone(),
            session,
            index: Index {
                roster,
                ..Default::default()
            },
            _owner_readers: owner_readers,
        };
        if view.level == Level::Sub
            && let Some((level, logical, _)) =
                view.recipient(&view.board, &format!("to/{}", view.id))
        {
            view.level = level;
            view.receiver_board = logical;
        }
        if view.level == Level::Sub {
            view.local_sub = Some((view.board.clone(), view.id.clone()));
        }
        let own_inbox = if view.id == "lead" {
            "lead".to_owned()
        } else {
            format!("to/{}", view.id)
        };
        let channels: Vec<&str> = if orders_only {
            vec!["orders"]
        } else if level == Level::Sub {
            vec!["orders", &own_inbox]
        } else if level == Level::Owner {
            if writing {
                vec!["orders"]
            } else {
                vec!["orders", "rail"]
            }
        } else {
            vec!["orders", "lead", "to/*", "questions"]
        };
        let mut home_facts = records::retained(&view.config, &mut view.session, &channels)?;
        if level == Level::Owner && !writing && !orders_only {
            records::follow_published(&view.config, &mut view.session, &mut home_facts)?;
        }
        let home_board = view.board.clone();
        view.facts.insert(home_board, home_facts);
        if matches!(level, Level::Lead | Level::TopLead) {
            let reader = Reader::open_metadata_with_wait(Some(view.config.clone()), wait)?;
            let top = reader
                .roster
                .as_ref()
                .and_then(|roster| roster.top_board_id.as_deref())
                .and_then(|id| reader.name_for_id(id));
            for name in reader.boards().into_iter().filter(|name| {
                name != &reader.home_board && (!orders_only || top.as_ref() == Some(name))
            }) {
                let fetched = (|| {
                    let mut seat = reader.open_board(Some(&name))?;
                    let id = board_id::read(&seat.config)?;
                    let channels: &[&str] = if view
                        .roster
                        .as_ref()
                        .is_some_and(|roster| roster.is_top(&id))
                    {
                        &["orders"]
                    } else if view.level == Level::TopLead {
                        &["orders", "lead", "to/*"]
                    } else {
                        &["lead", "to/*"]
                    };
                    Ok::<_, Error>((
                        id,
                        records::retained(&seat.config, &mut seat.session, channels)?,
                    ))
                })();
                if let Ok((id, records)) = fetched {
                    view.facts.insert(id, records);
                }
            }
        }
        if let Some(authority) = owner_authority {
            let mut boards = BTreeMap::new();
            if let Some(roster) = &view.roster {
                if let Some(id) = &roster.top_board_id {
                    boards.insert(id.clone(), roster.top_config().to_owned());
                }
                for lead in roster.leads.values().filter(|lead| lead.active) {
                    if let Some(id) = &lead.board_id {
                        boards.insert(id.clone(), seats::config_for(id, &lead.config)?);
                    }
                }
            }
            for (board, config) in boards {
                if board == view.board {
                    continue;
                }
                let reader = crate::cli::mailbox::reader::Reader::acquire(&config, &authority)?;
                let mut session = reader.open()?;
                let channels: &[&str] = if orders_only {
                    &["orders"]
                } else {
                    &["orders", "rail"]
                };
                let mut facts = records::retained(&config, &mut session, channels)?;
                if !orders_only {
                    records::follow_published(&config, &mut session, &mut facts)?;
                }
                view.facts.insert(board, facts);
                view._owner_readers.push(reader);
            }
        }
        let hours = Config::read(Some(view.config.clone()))?
            .board
            .orders
            .default_hours;
        view.index.project(hours);
        Ok(view)
    }
}

impl Index {
    fn receives(&self, order: &Order, level: Level, board: &str, participant: &str) -> bool {
        if matches!(order.level, Level::Owner | Level::TopLead)
            && level == Level::Lead
            && !self
                .roster
                .as_ref()
                .is_some_and(|roster| roster.lead(board).is_some())
        {
            return false;
        }
        order.receives(level, board, participant)
    }

    pub fn owner_items(&self, now: u64) -> Vec<Value> {
        let Some(roster) = &self.roster else {
            return Vec::new();
        };
        let Some(owner) = &roster.owner else {
            return Vec::new();
        };
        let published: BTreeSet<_> = self
            .facts
            .iter()
            .flat_map(|(board, facts)| {
                super::super::rail::published_links(facts.iter(), board, None)
                    .into_iter()
                    .map(move |(channel, creation, position)| {
                        (board.clone(), channel, creation, position)
                    })
            })
            .collect();
        self.orders.values().filter(|order| roster.is_top(&order.link.board) && order.sender == owner.id).map(|order| {
            let tasks = self.tasks(&self.descendants(&order.link)).into_iter().filter(|task| {
                published.contains(&(task["board"].as_str().unwrap_or("").to_owned(),task["channel"].as_str().unwrap_or("").to_owned(),task["creation"].as_str().unwrap_or("").to_owned(),task["position"].as_u64().unwrap_or(0)))
            }).count();
            json!({"board":order.link.board,"channel":"orders","creation":order.link.creation,"position":order.link.position,"sender":order.sender,"audience":order.audience_text,"until":order.until,"state":order.state(now),"end":order.end(),"tasks":tasks,"text":order.text})
        }).collect()
    }

    pub fn project(&mut self, hours: u64) {
        self.orders.clear();
        for (board, facts) in &self.facts {
            for record in facts {
                let Some(level) = self.writer_level(board, record["sender"].as_str().unwrap_or(""))
                else {
                    continue;
                };
                if let Some(order) = Order::parse(board, level, record) {
                    self.orders.insert(order.link.clone(), order);
                } else if level == Level::Lead
                    && record["sender"] == "lead"
                    && let Some(order) = Order::legacy(board, record, hours)
                {
                    self.orders.insert(order.link.clone(), order);
                }
            }
        }
        for (board, facts) in &self.facts {
            withdrawals(&mut self.orders, board, facts);
        }
    }

    pub fn writer_level(&self, board: &str, sender: &str) -> Option<Level> {
        if self
            .roster
            .as_ref()
            .is_some_and(|roster| roster.is_top(board))
        {
            let roster = self.roster.as_ref()?;
            if roster
                .owner
                .as_ref()
                .is_some_and(|owner| owner.id == sender)
            {
                return Some(Level::Owner);
            }
            (sender == "lead" && roster.top_lead.is_some()).then_some(Level::TopLead)
        } else if sender == "lead" {
            Some(Level::Lead)
        } else {
            Some(Level::Sub)
        }
    }
}

impl View {
    pub fn addressed(&self, order: &Order) -> bool {
        if self.level == Level::Owner {
            return order.sender == self.id
                && self
                    .roster
                    .as_ref()
                    .is_some_and(|roster| roster.is_top(&order.link.board));
        }
        match self.level {
            Level::Sub => {
                order.link.board == self.board && order.receives(Level::Sub, &self.board, &self.id)
            }
            Level::Lead => {
                self.roster
                    .as_ref()
                    .is_some_and(|roster| roster.is_top(&order.link.board))
                    && order.receives(Level::Lead, &self.receiver_board, &self.id)
            }
            Level::TopLead => {
                order.link.board == self.board
                    && order.receives(Level::TopLead, &self.board, &self.id)
            }
            Level::Owner => false,
        }
    }

    pub fn resolve(&self, raw: &str) -> Result<Link, Error> {
        if let Some(link) = Link::parse(raw) {
            return Ok(link);
        }
        let position = raw
            .parse::<u64>()
            .ok()
            .filter(|position| *position > 0)
            .ok_or_else(|| {
                Error::refused("ORDER must be a local position or BOARD:CREATION:POSITION")
            })?;
        self.orders
            .keys()
            .find(|link| link.board == self.board && link.position == position)
            .cloned()
            .ok_or_else(|| Error::refused("no order at that position on the selected board"))
    }

    pub fn under(&self, raw: &str) -> Result<&Order, Error> {
        self.active_order(raw, false)
    }

    pub fn answer_order(&self, raw: &str) -> Result<&Order, Error> {
        self.active_order(raw, true)
    }

    fn active_order(&self, raw: &str, allow_author: bool) -> Result<&Order, Error> {
        let link = self.resolve(raw)?;
        let order = self
            .orders
            .get(&link)
            .ok_or_else(|| Error::refused("order is unavailable or unverified"))?;
        if !self.addressed(order)
            && !(order.legacy && self.id == "lead" && order.link.board == self.board)
            && !(allow_author && order.sender == self.id && order.link.board == self.board)
        {
            return Err(Error::refused("you are outside this order's audience"));
        }
        if order.end() <= output::now_ms() {
            return Err(Error::refused(format!(
                "order {} has {} at {}",
                link.encoded(),
                order.state(output::now_ms()),
                order.end()
            )));
        }
        if !self.chain_valid(order, &mut BTreeSet::new()) {
            return Err(Error::refused("the order's parent authority is unverified"));
        }
        Ok(order)
    }

    pub fn restatement(&self, raw: &str) -> Result<&Order, Error> {
        let order = self.under(raw)?;
        if !self.receives(order, self.level, &self.receiver_board, &self.id) {
            return Err(Error::refused(
                "only an order from above addressed to you may be restated",
            ));
        }
        Ok(order)
    }

    pub fn under_task(&self, raw: &str, channel: &str) -> Result<&Order, Error> {
        let link = self.resolve(raw)?;
        let now = output::now_ms();
        let record = json!({"sender":self.id,"channel":channel,"kind":"task","grade":"proven","sent_at":[now/1000,(now%1000)*1_000_000],"headers":{"x-order":link.encoded()}});
        self.verified_link(&self.board, &record, "x-order")
            .ok_or_else(|| {
                let state = self
                    .orders
                    .get(&link)
                    .map(|order| order.state(output::now_ms()))
                    .unwrap_or("unverified");
                Error::refused(format!(
                    "order is {state}, or does not authorise this task's sender and recipient"
                ))
            })
    }
}

impl Index {
    pub(super) fn recipient(&self, board: &str, channel: &str) -> Option<(Level, String, String)> {
        if channel == "lead" {
            return Some((
                self.writer_level(board, "lead")?,
                board.into(),
                "lead".into(),
            ));
        }
        let id = channel.strip_prefix("to/")?;
        if let Some(roster) = &self.roster {
            if roster.is_top(board) && roster.owner.as_ref().is_some_and(|owner| owner.id == id) {
                return Some((Level::Owner, board.into(), id.into()));
            }
            for (role, seats) in &roster.seats {
                if !seats
                    .iter()
                    .any(|seat| seat.board_id.as_deref() == Some(board) && seat.id == id)
                {
                    continue;
                }
                if role.starts_with("top:") || role.starts_with("chief_of_staff:") {
                    return Some((Level::TopLead, roster.top_board_id.clone()?, "lead".into()));
                }
                if let Some(name) = role.strip_prefix("lead:")
                    && let Some(lead) = roster.leads.get(name)
                {
                    return Some((Level::Lead, lead.board_id.clone()?, "lead".into()));
                }
            }
        }
        Some((Level::Sub, board.into(), id.into()))
    }

    pub fn chain_valid(&self, order: &Order, seen: &mut BTreeSet<Link>) -> bool {
        if !seen.insert(order.link.clone()) {
            return false;
        }
        let Some(parent) = &order.parent else {
            return true;
        };
        let Some(record) = self
            .facts
            .get(&order.link.board)
            .into_iter()
            .flatten()
            .find(|record| {
                record["channel"] == "orders"
                    && record["creation"] == order.link.creation
                    && record["position"] == order.link.position
            })
        else {
            return false;
        };
        let Some(parent_order) = self.orders.get(parent) else {
            return false;
        };
        let sender = record["sender"].as_str().unwrap_or("");
        self.writer_level(&order.link.board, sender)
            .is_some_and(|level| self.receives(parent_order, level, &order.link.board, sender))
            && typed::at_ms(record) >= parent_order.at
            && typed::at_ms(record) < parent_order.end()
            && self.chain_valid(parent_order, seen)
    }

    pub fn verified_link(&self, board: &str, record: &Value, header: &str) -> Option<&Order> {
        if record["grade"] != "proven" || !matches!(record["kind"].as_str(), Some("task" | "note"))
        {
            return None;
        }
        let link = record["headers"][header].as_str().and_then(Link::parse)?;
        let order = self.orders.get(&link)?;
        let sender = record["sender"].as_str()?;
        let level = self.writer_level(board, sender)?;
        let receiver = self.receives(order, level, board, sender);
        let author = header == "x-order"
            && record["kind"] == "task"
            && order.sender == sender
            && order.link.board == board
            && self
                .recipient(board, record["channel"].as_str()?)
                .is_some_and(|(level, board, id)| self.receives(order, level, &board, &id));
        let legacy_answer = header == "x-order"
            && record["kind"] == "note"
            && order.legacy
            && sender == "lead"
            && order.link.board == board;
        // A sub can verify its own proven lead's local authority without
        // reading above its grant. Upper readers verify the complete chain.
        let local_authority = self.local_sub.as_ref().is_some_and(|(home, sub)| {
            header == "x-order"
                && record["kind"] == "task"
                && sender == "lead"
                && board == home
                && order.link.board == *home
                && order.sender == "lead"
                && record["channel"] == format!("to/{sub}")
                && self.receives(order, Level::Sub, home, sub)
        });
        ((receiver || author || legacy_answer)
            && typed::at_ms(record) >= order.at
            && typed::at_ms(record) < order.end()
            && (local_authority || self.chain_valid(order, &mut BTreeSet::new())))
        .then_some(order)
    }

    pub fn descendants(&self, root: &Link) -> BTreeSet<Link> {
        let mut found = BTreeSet::from([root.clone()]);
        loop {
            let before = found.len();
            for (board, facts) in &self.facts {
                for record in facts.iter().filter(|record| record["channel"] == "orders") {
                    if let Some(parent) = self.verified_link(board, record, "x-order-parent")
                        && found.contains(&parent.link)
                        && let Some(link) = Link::of(board, record)
                        && self.orders.contains_key(&link)
                    {
                        found.insert(link);
                    }
                }
            }
            if before == found.len() {
                return found;
            }
        }
    }

    pub fn tasks(&self, links: &BTreeSet<Link>) -> Vec<Value> {
        let mut tasks = Vec::new();
        for (board, facts) in &self.facts {
            for record in facts.iter().filter(|record| record["kind"] == "task") {
                if let Some(order) = self.verified_link(board, record, "x-order")
                    && links.contains(&order.link)
                {
                    tasks.push(json!({"board":board,"channel":record["channel"],"creation":record["creation"],"position":record["position"],"order":order.link.encoded(),"text":typed::text(record)}));
                }
            }
        }
        tasks
    }
}

pub(in crate::cli) fn list(config: Option<PathBuf>, all: bool) -> Result<(), Error> {
    let view = View::open(config, false)?;
    list_view(&view, all, false)
}

pub(in crate::cli) fn list_view(view: &View, all: bool, sent: bool) -> Result<(), Error> {
    let now = output::now_ms();
    let mut text = String::new();
    for order in view.orders.values().filter(|order| {
        (view.addressed(order) || sent && order.sender == view.id && order.link.board == view.board)
            && (all || order.end() > now)
    }) {
        let tasks = view.tasks(&view.descendants(&order.link)).len();
        text.push_str(&format!(
            "Order {} · from {} · audience {} · {} at {} · {tasks} tasks\n{}\n",
            order.link.encoded(),
            order.sender,
            order.audience_text,
            order.state(now),
            output::timestamp(Some(order.end()), now),
            safe(&order.text)
        ));
    }
    output::write(if text.is_empty() {
        "No orders in force.\n"
    } else {
        &text
    })
}

fn safe(text: &str) -> String {
    text.lines()
        .map(output::display)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(in crate::cli) fn trace(config: Option<PathBuf>, raw: &str, json: bool) -> Result<(), Error> {
    let view = View::open(config, false)?;
    let root = Link::parse(raw)
        .ok_or_else(|| Error::refused("--order requires BOARD:CREATION:POSITION"))?;
    if !view.orders.contains_key(&root) {
        return Err(Error::refused("order is unavailable or unverified"));
    }
    let links = view.descendants(&root);
    let mut text = String::new();
    for link in &links {
        let order = &view.orders[link];
        if json {
            output::line(format_args!(
                "{}",
                serde_json::json!({"order":link.encoded(),"sender":order.sender,"audience":order.audience_text,"state":order.state(output::now_ms()),"end":order.end(),"parent":order.parent.as_ref().map(Link::encoded),"text":order.text})
            ))?;
            continue;
        }
        text.push_str(&format!(
            "Order {} · from {} · audience {} · {} at {}\n{}\n",
            link.encoded(),
            order.sender,
            order.audience_text,
            order.state(output::now_ms()),
            order.end(),
            safe(&order.text)
        ));
        if let Some(parent) = &order.parent {
            text.push_str(&format!("Under order: {}\n", parent.encoded()));
        }
    }
    for task in view.tasks(&links) {
        if json {
            output::line(format_args!("{task}"))?;
            continue;
        }
        text.push_str(&format!(
            "Task {}:{}:{}:{} · under order {}\n{}\n",
            task["board"].as_str().unwrap_or(""),
            task["channel"].as_str().unwrap_or(""),
            task["creation"].as_str().unwrap_or(""),
            task["position"],
            task["order"].as_str().unwrap_or(""),
            safe(task["text"].as_str().unwrap_or(""))
        ));
    }
    output::write(&text)
}

pub(in crate::cli) fn trace_ancestry(
    config: Option<PathBuf>,
    trace: &str,
    json: bool,
) -> Result<(), Error> {
    let view = View::open(config, false)?;
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    for (board, facts) in &view.facts {
        for task in facts
            .iter()
            .filter(|record| record["kind"] == "task" && record["headers"]["trace"] == trace)
        {
            let raw = task["headers"]["x-order"].as_str();
            let mut order = view.verified_link(board, task, "x-order");
            if let Some(raw) = raw.filter(|_| order.is_none()) {
                entries.push(serde_json::json!({"unverified_link":raw}));
                if let Some(local) = Link::parse(raw).and_then(|link| view.orders.get(&link))
                    && let Some(parent) = &local.parent
                {
                    entries
                        .push(serde_json::json!({"order_above":parent.encoded(),"verified":false}));
                }
            }
            while let Some(current) = order {
                if !seen.insert(current.link.clone()) {
                    break;
                }
                entries.push(serde_json::json!({"order":current.link.encoded(),"state":current.state(output::now_ms()),"end":current.end(),"text":current.text}));
                if let Some(parent) = &current.parent
                    && !view.orders.contains_key(parent)
                {
                    entries.push(serde_json::json!({"order_above":parent.encoded(),"text":"not visible from this seat"}));
                }
                order = current
                    .parent
                    .as_ref()
                    .and_then(|parent| view.orders.get(parent));
            }
        }
    }
    for entry in entries {
        if json {
            output::line(format_args!("{entry}"))?;
            continue;
        }
        if let Some(link) = entry["unverified_link"].as_str() {
            output::line(format_args!("Unverified link: {}", output::display(link)))?;
        } else if let Some(link) = entry["order_above"].as_str() {
            output::line(format_args!(
                "Order above: {} (not visible from this seat)",
                output::display(link)
            ))?;
        } else {
            output::write(&format!(
                "Under order {} · {} at {}\n{}\n",
                entry["order"].as_str().unwrap_or(""),
                entry["state"].as_str().unwrap_or(""),
                entry["end"],
                safe(entry["text"].as_str().unwrap_or(""))
            ))?;
        }
    }
    Ok(())
}
