"""Owner-door seat operations, always bound to the reader's lead session."""

import json
import hashlib
from pathlib import Path

import board_data as board
import caller
import org_state
from recipe_board import board_name, board_id, board_settings, recorded_lead_session

READ_CHANNELS = ("rail", "briefs", "calls", "questions", "lead", "relay/*", "to/*")


def session_of(reader):
    if "session" in reader:
        session = reader["session"]
    else:
        status = board.board_status(org_state.config_for(reader))
        session = recorded_lead_session(status)
    if not session:
        raise board.RecipeError(f"reader has no recorded lead session: {reader['config']}")
    current = board.malak("recipe", "__session-process", str(session["pid"])).stdout
    actual = json.loads(current) if current else {}
    if any(actual.get(key) != session.get(key) for key in ("pid", "start_time")):
        raise board.RecipeError("reader's recorded lead session has ended; run lead-up again")
    return session


def revoke_seat(seat):
    config = org_state.config_for(seat)
    status = board.board_status(config)
    person = next((p for p in status["participants"] if p["id"] == seat["id"]), None)
    if person and not person["revoked"]:
        board.malak("--config", config, "revoke", seat["id"])


def available_name(config, reader):
    occupied = set(board.active_participants(board.board_status(config)))
    for attempt in range(256):
        source = reader if attempt == 0 else f"{reader}:{attempt}"
        candidate = "org-" + hashlib.sha256(source.encode()).hexdigest()[:20]
        if candidate not in occupied:
            return candidate
    raise board.RecipeError("could not find a free reader-seat name on the receiving board")


def issue(top, roster, name, home_config=None):
    reader = org_state.readers(roster).get(name)
    if reader is None:
        raise board.RecipeError(f"{name!r} is not an active reader on the org roster")
    if home_config is not None:
        reader["config"] = str(home_config)
    reader_id = org_state.identity(reader)
    session = session_of(reader)
    old = roster["seats"].setdefault(name, [])
    # Always revoke before replacing so stale sessions cannot retain a seat.
    for seat in old:
        revoke_seat(seat)
    prior=list(old)
    targets = [(lead_name, org_state.config_for(lead), False) for lead_name, lead in roster["leads"].items()
               if lead["active"] and org_state.identity(lead) != reader_id]
    if reader_id != roster["top_board_id"]:
        targets.append((board_name(Path(roster["top"])), top, True))
    for target_name, config, is_top in targets:
        former=next((seat for seat in prior if org_state.identity(seat)==board_id(Path(config))),None)
        issue_target(top, roster, name, reader, session, old, target_name, config, is_top,former)
    return old


def issue_board(top, roster, name, target):
    reader = org_state.readers(roster).get(name)
    entry = roster["leads"].get(target)
    if reader is None or not entry or not entry["active"]:
        raise board.RecipeError("switch reader or target is no longer active on the roster")
    if org_state.identity(reader) == roster["top_board_id"]:
        reader["config"] = str(top)
    session = session_of(reader)
    old = roster["seats"].setdefault(name, [])
    for seat in old[:]:
        if org_state.identity(seat) == org_state.identity(entry):
            revoke_seat(seat)
            old.remove(seat)
    org_state.save(top, roster)
    issue_target(top, roster, name, reader, session, old, target, org_state.config_for(entry), False)


def enrol_reader(config, name, path, session):
    result = board.malak("--config", config, "enrol", name, "--out", path,
                         "--session", str(session["pid"]), "--reader-seat", "--json")
    issued = json.loads(result.stdout)
    issued["inbox"] = f"to/{issued['id']}"
    return issued


def issue_target(top, roster, name, reader, session, old, target_name, config, is_top,prior=None):
    receiving_id = board_id(Path(config))
    key = hashlib.sha256(f"{name}:{receiving_id}".encode()).hexdigest()
    path = org_state.folder(top) / f"{key}.seat"
    # Each roster reader starts with an empty grant, completed only by its
    # single-use role permit after its identity has been saved in the roster.
    path.unlink(missing_ok=True)
    if prior:
        person=next(person for person in board.board_status(config)["participants"] if person["id"]==prior["id"])
        reader_name=person["name"]
    else:
        reader_name = available_name(config, name)
    caller.use_reader(config,name,prior,reader_name,session,top)
    issued = enrol_reader(config, reader_name, path, session)
    seat = {"board": target_name, "board_id": receiving_id, "config": str(config), "id": issued["id"],
            "seat": str(path), "top": is_top}
    # Persist each issued identity before granting, so interrupted runs can revoke it.
    old.append(seat)
    if prior in old:
        old.remove(prior)
    org_state.save(top, roster)
    if is_top:
        grants = ["lead:send", "questions:send", "top/leads:send,read,get,ack", "peers:send,read,get",
                  "cos/ramp:read,get,ack", "top/ramp:read,get,ack", f"{issued['inbox']}:read,get,ack",
                  "rail:read,get", "briefs:read,get", "calls:read,get", "orders:read,get"]
    else:
        grants = [f"{channel}:read,get" for channel in READ_CHANNELS]
        if name.startswith(("top:", "chief_of_staff:")):
            grants.append("orders:read,get")
    try:
        board.malak("--config", config, "grant", issued["id"], *grants)
    except (board.RecipeError, OSError, ValueError):
        revoke_seat(seat)
        path.unlink(missing_ok=True)
        raise


def reseat_for_board(config):
    found = org_state.find(config)
    if found is None:
        return
    top, _ = found
    with org_state.locked(top) as roster:
        chief = roster.get("top_lead", roster.get("chief_of_staff"))
        identifier = board_id(Path(config))
        if org_state.is_top(config, roster) and chief:
            session = recorded_lead_session(board.board_status(config))
            if session:
                chief["session"] = session
                org_state.save(top, roster)
        names = [name for name, reader in org_state.readers(roster).items()
                 if org_state.identity(reader) == identifier and not name.startswith("candidate:")]
        for name in names:
            issue(top, roster, name, home_config=config)
