#!/usr/bin/env python3
"""Local caller checks and an owner-only audit trail."""

import fcntl
import json
import os
from pathlib import Path
import stat
import sys
import time

sys.dont_write_bytecode = True

import board_data as board
import org_state
from recipe_board import board_config, board_name, board_settings, selected_config
import recipe_output as out

_AUTHORISED = {}


def child_action(config, operation, participant="board", parameters=None):
    return {"config": str(Path(config).absolute()), "operation": operation,
            "participant": participant, "parameters": parameters}


def reader_actions(top, roster, roles=None, channels=True):
    """Exact existing seats to retire and stock helper channels to create."""
    actions = []
    targets = [Path(top), *(org_state.config_for(lead) for lead in roster["leads"].values() if lead["active"])]
    if channels:
        for target in dict.fromkeys(targets):
            for channel in (("rail", "briefs", "calls", "top/leads", "cos/ramp", "top/ramp") if target == Path(top) else ("rail", "briefs", "calls")):
                actions.append(child_action(target, "channel create", channel))
    for role, seats in roster.get("seats", {}).items():
        if roles is None or role in roles:
            for seat in seats:
                actions.append(child_action(org_state.config_for(seat), "revoke", seat["id"]))
    return actions


def private_folder(config):
    path = Path(board_settings(Path(config))["state"]) / "launches"
    path.mkdir(mode=0o700, exist_ok=True)
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        raise board.RecipeError("launch audit directory must be owner-only")
    return path


def audit(config, name, recipe, caller, allowed, reason):
    entry = {"name": name, "recipe": recipe, "caller": caller, "allowed": allowed,
             "reason": reason, "at_ms": time.time_ns() // 1_000_000}
    record = (json.dumps(entry) + "\n").encode("utf-8")
    path = private_folder(config) / "attempts.jsonl"
    timeout = audit_timeout(config)
    with org_state.private_open(path, os.O_RDWR | os.O_CREAT | os.O_APPEND) as file:
        audit_lock(file, path, timeout, fcntl.LOCK_EX)
        fd = file.fileno()
        length = os.fstat(fd).st_size
        if length and os.pread(fd, 1, length - 1) != b"\n":
            os.write(fd, b"\n")
        remaining = memoryview(record)
        while remaining:
            written = os.write(fd, remaining)
            if not written:
                raise OSError("could not append audit record")
            remaining = remaining[written:]
        os.fsync(fd)
        fcntl.flock(file, fcntl.LOCK_UN)
    return entry


def audit_timeout(config):
    value = board_settings(Path(config)).get("caller_policy", {}).get("audit_lock_timeout_ms", 3000)
    if type(value) is not int or not 1 <= value <= 60000:
        raise board.RecipeError("caller_policy.audit_lock_timeout_ms must be between 1 and 60000 (default 3000)")
    return value / 1000


def audit_holder(file):
    """Linux exposes flock owners; Darwin's flock API does not."""
    if sys.platform != "linux":
        return None
    try:
        info = os.fstat(file.fileno())
        identity = (os.major(info.st_dev), os.minor(info.st_dev), info.st_ino)
        for line in Path("/proc/locks").read_text().splitlines():
            fields = line.split()
            if len(fields) < 6 or fields[1] != "FLOCK":
                continue
            major, minor, inode = fields[5].split(":")
            if (int(major, 16), int(minor, 16), int(inode)) == identity and int(fields[4]) > 0:
                return int(fields[4])
    except (OSError, ValueError):
        pass
    return None


def audit_lock(file, path, timeout, mode):
    deadline = time.monotonic() + timeout
    while True:
        if time.monotonic() >= deadline:
            pid = audit_holder(file)
            holder = f" (held by PID {pid})" if pid else ""
            raise board.RecipeError(f"audit record busy{holder}: {path}; try again or stop that process")
        try:
            fcntl.flock(file, mode | fcntl.LOCK_NB)
            return
        except (BlockingIOError, InterruptedError):
            time.sleep(max(0, min(0.01, deadline - time.monotonic())))


def attempts(config, name):
    path = private_folder(config) / "attempts.jsonl"
    timeout = audit_timeout(config)
    try:
        with org_state.private_open(path, os.O_RDONLY) as file:
            audit_lock(file, path, timeout, fcntl.LOCK_SH)
            snapshot = file.buffer.read()
            fcntl.flock(file, fcntl.LOCK_UN)
    except FileNotFoundError:
        return []
    entries = []
    damaged = 0
    for line in snapshot.splitlines():
        try:
            entry = json.loads(line)
            if not isinstance(entry, dict):
                raise ValueError("audit record must be an object")
        except (ValueError, UnicodeDecodeError):
            damaged += 1
            continue
        if entry.get("name") == name:
            entries.append(entry)
    if damaged:
        print(f"Warning: skipped {damaged} damaged audit line(s) in {path}", file=sys.stderr)
    return entries


def notices(config, participant, caller, previous=None, seat=None):
    values = dict((previous or {}).get("caller_notices", {}))
    person = next(p for p in board.board_status(config, seat=seat)["participants"] if p["id"] == participant)
    issued = [event["at_ms"] for event in (person.get("claim") or {}).get("history", []) if event["event"] == "issued"]
    if issued:
        values[f"claim-{participant}-{max(issued)}-accepted"] = caller
        values[f"malak:claim-{participant}-{max(issued)}-accepted"] = caller
    return values


def authorise(config, name, recipe, command, org_reader=False, owner=False, confirmation=None, prompt=None, plan=None, top=False, planned_root=None, actions=None, create_board=None, additional_grants=()):
    config = Path(config).absolute()
    key = str(config)
    if key in _AUTHORISED:
        proof = _AUTHORISED[key]
        if proof["name"] != name:
            proof = {**proof, "name": name}
            audit(config,name,recipe,proof["caller"],True,proof["authority"])
        return proof
    if raw := os.environ.pop("MALAK_RECIPE_CALLER", None):
        proof = json.loads(raw)
        if proof.get("config") != key or proof.get("name") != name or proof.get("recipe") != recipe:
            raise board.RecipeError("caller preflight does not match this registration")
        _AUTHORISED[key] = proof
        if proof.get("permits"):
            os.environ["MALAK_CALLER_PERMITS"]=json.dumps(proof["permits"])
        if permit:=proof.get("permits",{}).get("registration"):
            os.environ["MALAK_CALLER_PERMIT"]=permit
        return proof
    request={"operation":recipe,"name":name,"owner":owner,"top":top,"reader":org_reader,
             "confirmation":confirmation or board_name(config),"prompt":prompt or f"Type {board_name(config)} to start {name}: ","command":command,
             "plan":plan if plan is not None else ([] if org_reader else [{"role":"registration","boards":[key],"name":name,"reader":recipe=="guest","additional_grants":list(additional_grants)}]),
             "planned_root":str(Path(planned_root).absolute()) if planned_root else None,"actions":actions or [],"create_board":create_board}
    # This child inherits the terminal; subprocess.run's captured stdin would
    # otherwise turn an owner confirmation into non-interactive input.
    import subprocess
    checked=subprocess.run([board.MALAK_EXE,"--config",key,"recipe","__caller-check",json.dumps(request)],
                           stdout=subprocess.PIPE,stderr=None,text=True)
    if checked.returncode:
        raise board.RecipeError("native caller policy refused this operation",checked.returncode)
    proof=json.loads(checked.stdout)
    if permit:=proof.get("permits",{}).get("registration"):
        os.environ["MALAK_CALLER_PERMIT"]=permit
    if proof.get("permits"):
        os.environ["MALAK_CALLER_PERMITS"]=json.dumps(proof["permits"])
    _AUTHORISED[key] = proof
    return proof


def _demo_authority(config, action, permit, **fields):
    request={"action":action,"permit":str(permit),**fields}
    return json.loads(board.malak("--config",config,"recipe","__demo-authority",json.dumps(request)).stdout)


def bind_created(config, cleanup_permit):
    """Pin the newly created board before any planned enrolment."""
    return _demo_authority(config,"created",cleanup_permit)


def authorise_launch(config, name, participant_id, registration_permit, command):
    """Return token + env for exactly one detached no-brief worker launch."""
    return _demo_authority(config,"launch",registration_permit,name=name,id=participant_id,command=list(map(str,command)))


def cleanup(config, cleanup_permit, participant_ids=(), stop=False):
    """Only this run's enrolled IDs and created board can be cleaned up."""
    return _demo_authority(config,"cleanup",cleanup_permit,ids=list(participant_ids),stop=stop)


def close(config, cleanup_permit):
    """Remove this run's private token files after cleanup (also for --keep)."""
    return _demo_authority(config,"close",cleanup_permit)


def reader_plan(top, roster):
    result=[]
    for role,reader in org_state.readers(roster).items():
        reader_id = org_state.identity(reader)
        boards=[str(org_state.config_for(lead)) for lead in roster["leads"].values()
                if lead["active"] and org_state.identity(lead) != reader_id]
        if reader_id != roster.get("top_board_id"):
            boards.append(str(top))
        if boards:
            result.append({"role":role,"boards":boards,"reader":True})
    return result


def use_reader(config, role, prior=None, name=None, session=None, top=None):
    permits=json.loads(os.environ.get("MALAK_CALLER_PERMITS","{}"))
    if role not in permits:
        if prior is None:
            raise board.RecipeError("reader registration has no confirmed owner plan or prior roster grant")
        request={"role":role,"target":str(config),"id":prior["id"],"name":name,"session":session}
        proof=json.loads(board.malak("--config",top,"recipe","__reader-replacement",json.dumps(request)).stdout)
        permits.update(proof["permits"])
    os.environ["MALAK_CALLER_PERMIT"]=permits[role]


def selection(words):
    name = None
    selected_board = None
    selected_path = None
    org_reader = False
    index = 0
    before = words[:words.index("--")] if "--" in words else words
    while index < len(before):
        word = before[index]
        if word.startswith("--board="):
            selected_board = word.split("=",1)[1]
        if word.startswith("--config="):
            selected_path = Path(word.split("=",1)[1])
        if word in ("--board", "--config") and index + 1 < len(before):
            if word == "--board": selected_board = before[index+1]
            else: selected_path = Path(before[index+1])
            index += 2
            continue
        if word == "--org-reader": org_reader = True
        if not word.startswith("-") and name is None: name = word
        if word.startswith("--") and word not in ("--claim-self","--org-reader","--defer-reader-grant","--json","--detach","--again","--prepared","--unbound","--no-watcher") and "=" not in word:
            index += 1
        index += 1
    return (selected_config(selected_board,selected_path) or board_config()).absolute(), name or "registration", org_reader


def preflight(recipe, words):
    if recipe == "guest" and "--register-home" in words:
        return None
    config, name, org_reader = selection(words)
    proof = authorise(config,name,recipe,["malak","recipe",recipe,*words],org_reader=org_reader)
    if proof["authority"] == "owner terminal" and any(word == "--brief" or word.startswith("--brief=") for word in words):
        reason = "the board lead must post the task; owner-confirmed starts with --brief cannot borrow its lead key"
        audit(config,name,recipe,proof["caller"],False,reason)
        raise board.RecipeError(reason)
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    try:
        # Rust always discards an inherited proof before invoking preflight.
        print(json.dumps(preflight(sys.argv[1],sys.argv[2:])))
    except (board.RecipeError,OSError,KeyError,ValueError) as error:
        out.error("authorise the participant start",error,"Use the selected board's bound lead, or confirm as owner at a terminal.")
        sys.exit(getattr(error,"code",3))
