//! Read-only recipe diagnostics, scoped to the caller's authenticated Seat.
use super::*;

pub(in crate::cli) fn status(config: Option<PathBuf>) -> Result<Value, Error> {
    let config = std::path::absolute(config.map_or_else(super::super::config::default_path, Ok)?)
        .map_err(io_error)?;
    let caller = capture(&config, None, std::env::args().collect())?;
    let request = Request {
        effect: Effect::ReadOnly,
        config: config.clone(),
        operation: "recipe board status".into(),
        participant: "metadata".into(),
        scope: Scope::OwnBoardAndSubs,
        confirmation: board_names::name(&super::super::board_group::Entry::read(config.clone())),
        prompt: None,
        audit_root: if Config::read(Some(config.clone())).is_err() {
            Some(super::super::board_list::directory()?.join("launches"))
        } else {
            None
        },
    };
    let result: Result<(Value, Value), Error> = (|| {
        let settings = Config::read(Some(config.clone()))?.board;
        let (mut client, _, _) = super::super::owner_for_board_quiet(&settings)?;
        let mut status = owner_commands::status(&mut client, &[])?;
        if matches!(&caller.actor, Actor::Lead {home,bound:true} if same_board(home,&config)) {
            decision(&caller, &request)?;
            return Ok((status, caller.snapshot.clone()));
        }
        let registration = permits::metadata(&caller, &config)?;
        let actions = actions::metadata(&caller, &config)?;
        let allowed = match (registration, actions) {
            (Some((caller, mut names, mut channels)), Some((_, other_names, other_channels))) => {
                names.extend(other_names);
                channels.extend(other_channels);
                Some((caller, names, channels))
            }
            (first, second) => first.or(second),
        };
        if let Some((snapshot, names, channels)) = allowed {
            let mut expanded = channels.clone();
            for person in status["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|person| {
                    names
                        .iter()
                        .any(|name| person["name"] == *name || person["id"] == *name)
                })
            {
                if let Some(id) = person["id"].as_str() {
                    expanded.extend(channels.iter().map(|pattern| pattern.replace("@id", id)));
                }
            }
            let channels = expanded;
            filter(
                &mut status,
                |person| {
                    names
                        .iter()
                        .any(|name| person["id"] == *name || person["name"] == *name)
                },
                |name| {
                    channels.iter().any(|pattern| {
                        pattern
                            .parse::<malak::ChannelPattern>()
                            .is_ok_and(|pattern| {
                                name.parse::<malak::ChannelName>()
                                    .is_ok_and(|name| pattern.matches(&name))
                            })
                    })
                },
            );
            return Ok((status, snapshot));
        }
        let roster = permits::roster_metadata(&caller, &config)?;
        if crate::cli::caller_policy::selected_seat().is_some()
            && let Some(seat) =
                match super::super::org::seats::foreign_metadata(&Some(config.clone())) {
                    Ok(seat) => seat,
                    Err(_) if roster.is_some() => None,
                    Err(error) => return Err(error),
                }
        {
            let person = status["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|person| person["id"] == seat.id.as_str() && person["revoked"] == false)
                .ok_or_else(|| Error::refused("your receiving metadata Seat is not active"))?
                .clone();
            filter(
                &mut status,
                |candidate| candidate["id"] == person["id"],
                |name| reaches(&person["grant"], name),
            );
            let mut snapshot = caller.snapshot.clone();
            snapshot["receiving_participant"] = json!(seat.id.as_str());
            return Ok((status, snapshot));
        }
        if let Some((snapshot, names, _)) = roster {
            filter(
                &mut status,
                |person| names.iter().any(|id| person["id"] == *id),
                |_| false,
            );
            return Ok((status, snapshot));
        }
        if crate::cli::caller_policy::selected_seat().is_some() {
            // The selected receiving Seat must authenticate on this board.
            // A home lead's key is never substituted for a foreign reader.
            let key = super::super::participant::preview_seat(Some(config.clone()))?;
            if matches!(caller.actor, Actor::InvalidSeat | Actor::MissingSeat(_)) {
                return Err(Error::refused("the metadata Seat could not be proven"));
            }
            let person = status["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|person| person["id"] == key.id().as_str() && person["revoked"] == false)
                .ok_or_else(|| Error::refused("the metadata Seat is not active"))?
                .clone();
            if !person["claim"].is_null() && !bound(&person, caller.session) {
                return Err(Error::refused(
                    "the metadata Seat belongs to another native session",
                ));
            }
            let mut snapshot = caller.snapshot.clone();
            snapshot["participant"] = json!(key.id().as_str());
            snapshot["home_board_id"] = json!(super::super::board_id::read(&config)?);
            filter(
                &mut status,
                |candidate| candidate["id"] == person["id"],
                |name| reaches(&person["grant"], name),
            );
            return Ok((status, snapshot));
        }
        // A native bound sub can inspect its own public claim/grant without
        // borrowing a seat; its native binding was captured above.
        if matches!(caller.actor, Actor::Sub)
            && caller.snapshot["home_board_id"] == json!(super::super::board_id::read(&config)?)
        {
            let person = status["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|person| {
                    person["id"] == caller.snapshot["participant"] && bound(person, caller.session)
                })
                .ok_or_else(|| Error::refused("the native metadata claim is not bound"))?
                .clone();
            filter(
                &mut status,
                |candidate| candidate["id"] == person["id"],
                |name| reaches(&person["grant"], name),
            );
            return Ok((status, caller.snapshot.clone()));
        }
        check(&caller, &request)?;
        Ok((status, caller.snapshot.clone()))
    })();
    match result {
        Ok((status, snapshot)) => {
            audit(&request, &snapshot, true, "scoped recipe metadata")?;
            Ok(status)
        }
        Err(error) => {
            audit(&request, &caller.snapshot, false, &error.to_string())?;
            Err(error)
        }
    }
}

fn filter(
    status: &mut Value,
    participant: impl Fn(&Value) -> bool,
    channel: impl Fn(&str) -> bool,
) {
    if let Some(people) = status["participants"].as_array_mut() {
        people.retain(participant);
    }
    if !status["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|person| person["id"] == "lead")
    {
        status["lead_session"] = Value::Null;
    }
    status["repair"] = Value::Null;
    if let Some(channels) = status["channels"].as_array_mut() {
        channels.retain(|value| value["name"].as_str().is_some_and(&channel));
        // A reader's metadata never exposes unrelated reader identities.
        let ids = status["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|person| person["id"].as_str())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if let Some(channels) = status["channels"].as_array_mut() {
            for channel in channels {
                if let Some(readers) = channel["readers"].as_object_mut() {
                    readers.retain(|id, _| ids.contains(id));
                }
            }
        }
    }
}

fn reaches(grant: &Value, channel: &str) -> bool {
    let Ok(name) = channel.parse::<malak::ChannelName>() else {
        return false;
    };
    // STATUS represents expiry as (before_epoch, seconds, nanos).
    if let Some(end) = grant[0].as_array() {
        let before = end.first().and_then(Value::as_bool).unwrap_or(true);
        let at = end
            .get(1)
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_mul(1000)
            .saturating_add(end.get(2).and_then(Value::as_u64).unwrap_or(0) / 1_000_000);
        if before || at <= super::super::output::now_ms() {
            return false;
        }
    }
    grant[1].as_array().into_iter().flatten().any(|rule| {
        rule[1].as_u64().is_some_and(|flags| flags != 0)
            && rule[0].as_str().is_some_and(|pattern| {
                pattern
                    .parse::<malak::ChannelPattern>()
                    .is_ok_and(|pattern| pattern.matches(&name))
            })
    })
}
