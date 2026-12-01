"""The owner's organisation roster; no board or participant format changes."""

from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import stat
import tempfile

import board_data as board
from recipe_board import board_entries, board_settings, board_id


def folder(config):
    return Path(board_settings(Path(config))["state"]) / "org"


def private_open(path, flags):
    fd = os.open(path, flags | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    metadata = os.fstat(fd)
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.geteuid() or metadata.st_mode & 0o077:
        os.close(fd)
        raise board.RecipeError(f"organisation state must be an owner-only file: {path}")
    return os.fdopen(fd, "r+" if flags & os.O_RDWR else "r")


def load(config):
    try:
        with private_open(folder(config) / "roster.json", os.O_RDONLY) as source:
            roster = json.load(source)
    except FileNotFoundError:
        return None
    pin_boards(config, roster)
    return roster


def identity(entry):
    value = entry.get("board_id")
    if value is None:
        value = board_id(Path(entry["config"]))
    if len(value) != 64 or any(character not in "0123456789abcdef" for character in value):
        raise board.RecipeError("roster board_id must be the 64-hex public-key pin")
    return value


def pin_boards(config, roster):
    """Backfill legacy rows once; a recorded ID never follows a changed path."""
    current = board_id(Path(config))
    if roster.get("top_board_id") is None:
        roster["top_board_id"] = current
    if roster["top_board_id"] != current:
        raise board.RecipeError(f"roster board ID does not match this board; registered config: {roster['top']}")
    for entry in roster["leads"].values():
        entry["board_id"] = identity(entry)
    for seats in roster.get("seats", {}).values():
        for seat in seats:
            if seat.get("board_id") is None:
                entry = ({"board_id": current} if seat["top"]
                         else roster["leads"].get(seat["board"], seat))
                seat["board_id"] = identity(entry)


def same_board(left, right):
    return board_id(Path(left)) == board_id(Path(right))


def is_top(config, roster):
    return board_id(Path(config)) == roster["top_board_id"]


def member(roster, identifier):
    if identifier == roster["top_board_id"]:
        return {"config": roster["top"], "board_id": identifier, "active": True}
    matches = [entry for entry in roster["leads"].values() if identity(entry) == identifier]
    return next((entry for entry in matches if entry["active"]), matches[0] if matches else None)


def config_for(entry):
    identifier = identity(entry)
    preferred = Path(entry["config"])
    for config in dict.fromkeys([preferred, *(path for _, path in board_entries())]):
        try:
            if board_id(config) == identifier:
                return config
        except (OSError, ValueError):
            continue
    raise board.RecipeError(f"cannot open roster board {identifier}; registered config: {preferred}")


def save(config, roster, filename="roster.json"):
    if filename == "roster.json":
        pin_boards(config, roster)
    root = folder(config)
    with tempfile.NamedTemporaryFile(mode="w", dir=root, delete=False) as target:
        path = Path(target.name)
        try:
            json.dump(roster, target, indent=2)
            target.write("\n")
            target.flush()
            os.fsync(target.fileno())
            os.replace(path, root / filename)
            directory = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            path.unlink(missing_ok=True)


def ensure_folder(config):
    root = folder(config)
    root.mkdir(mode=0o700, exist_ok=True)
    metadata = root.lstat()
    if not stat.S_ISDIR(metadata.st_mode) or metadata.st_uid != os.geteuid() or metadata.st_mode & 0o077:
        raise board.RecipeError(f"organisation state must be an owner-only directory: {root}")
    return root


@contextmanager
def locked(config):
    root = ensure_folder(config)
    with private_open(root / "roster.lock", os.O_RDWR | os.O_CREAT) as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield load(config)


def find(config):
    """Return (top config, roster) for this board, or None. Removed boards remain known."""
    config = Path(config).absolute()
    identifier = board_id(config)
    candidates = [config, *(path.absolute() for _, path in board_entries() if path.absolute() != config)]
    for candidate in candidates:
        roster = load(candidate)
        if roster and member(roster, identifier) is not None:
            return candidate, roster
    return None


def readers(roster):
    result = {f"lead:{name}": {**lead, "name": name} for name, lead in roster["leads"].items() if lead["active"]}
    chief = roster.get("top_lead", roster.get("chief_of_staff"))
    if chief:
        role = "top" if "top_lead" in roster else "chief_of_staff"
        result[f"{role}:{chief['name']}"] = {**chief, "config": roster["top"], "board_id": roster.get("top_board_id")}
    candidate = roster.get("candidate")
    if candidate:
        result[f"candidate:{candidate['name']}"] = {**candidate, "config": roster["top"], "board_id": roster.get("top_board_id")}
    return result


def check_peer_label(roster, name, role):
    if name == "all":
        raise board.RecipeError("peer label 'all' is reserved for @all")
    chief = roster.get("top_lead", roster.get("chief_of_staff"))
    if role == "lead" and chief and chief["name"] == name:
        raise board.RecipeError(f"peer label {name!r} collides: lead {name!r} and chief of staff {chief['name']!r}")
    if role == "top" and roster.get("leads", {}).get(name, {}).get("active"):
        raise board.RecipeError(f"peer label {name!r} collides: chief of staff {name!r} and lead {name!r}")


def limits(roster):
    values = {"top_lead": 1, "lead": 10, "sub": 20, "sub_scope": "lead_board"}
    values.update(roster.get("active_limits", {}))
    if any(type(values[key]) is not int or values[key] < 0 for key in ("top_lead", "lead", "sub")):
        raise board.RecipeError("active_limits must be nonnegative integers")
    if values["sub_scope"] not in ("lead_board", "organisation"):
        raise board.RecipeError("active_limits.sub_scope must be lead_board or organisation")
    return values


def lead_active(config):
    status = board.board_status(config, check=False)
    if status is None:
        return True  # An unreadable roster member conservatively keeps its slot.
    person = next(person for person in status["participants"] if person["id"] == "lead")
    claim = person.get("claim") or {}
    if person["revoked"] or claim.get("state") in ("ended", "released"):
        return False
    if claim.get("state") == "bound":
        session = claim["session"]
        current = board.malak("recipe", "__session-process", str(session["pid"])).stdout
        actual = json.loads(current) if current else {}
        return all(actual.get(key) == session.get(key) for key in ("pid", "start_time"))
    return True


def active_leads(roster):
    count = 0
    for entry in roster["leads"].values():
        if entry["active"]:
            try:
                count += lead_active(config_for(entry))
            except (OSError, ValueError, board.RecipeError):
                count += 1  # An unavailable board conservatively keeps its slot.
    return count


@contextmanager
def activation(config):
    path = Path(board_settings(Path(config))["state"]) / "active-limits.lock"
    with private_open(path,os.O_RDWR|os.O_CREAT) as file:
        fcntl.flock(file,fcntl.LOCK_EX)
        yield


class Publication:
    def __init__(self, config, floor):
        self.config = config
        try:
            with private_open(folder(config) / "rail-published.json", os.O_RDONLY) as source:
                self.links = json.load(source)
            if not isinstance(self.links, list) or not all(valid_publication(link) for link in self.links):
                raise ValueError("invalid published links")
        except FileNotFoundError:
            if floor > 1:
                raise board.RecipeError("Rail publication paused: history is missing after a rail trim; restore this board's publication history")
            self.links = []
            self.save()
        except (OSError, ValueError, board.RecipeError) as error:
            raise board.RecipeError("Rail publication paused: history is unreadable; restore this board's publication history") from error

    def contains(self, event, link):
        return [event, *link] in self.links

    def remember(self, event, link):
        key = [event, *link] if isinstance(link, list) else None
        if valid_publication(key) and key not in self.links:
            self.links.append(key)

    def save(self):
        save(self.config, self.links, "rail-published.json")


def valid_publication(link):
    return (isinstance(link, list) and len(link) == 5 and link[0] in ("started", "finished")
            and all(isinstance(value, str) for value in link[1:4])
            and type(link[4]) is int and 0 < link[4] < 2**64)


@contextmanager
def publication(config, floor):
    root = ensure_folder(config)
    with private_open(root / "rail-published.lock", os.O_RDWR | os.O_CREAT) as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield Publication(config, floor)
