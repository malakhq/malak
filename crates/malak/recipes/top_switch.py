"""Resumable owner-confirmed switch, built only from existing owner verbs."""

import json
import os
from pathlib import Path
import tempfile
import time
import uuid

import board_data as board
import org_seats
import org_state
import recipe_output as out
from recipe_board import board_id


def save(config, state):
    org_state.save(config, state, "switch.json")


def load(config):
    try:
        with org_state.private_open(org_state.folder(config) / "switch.json", os.O_RDONLY) as source:
            return json.load(source)
    except FileNotFoundError:
        return None


def lead(status):
    return next(person for person in status["participants"] if person["id"] == "lead")


def same_session(left, right):
    return bool(left and right and all(left.get(field) == right.get(field) for field in ("pid", "start_time")))


def fingerprint(path):
    result = board.malak("recipe", "__handover-fingerprint", path, check=False)
    return result.stdout.strip() if result.returncode == 0 else None


def install(source, destination):
    # Only newly issued credentials for this same candidate/session are installed.
    with org_state.private_open(source, os.O_RDONLY) as file:
        data = file.buffer.read()
    destination = Path(destination)
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as target:
        path = Path(target.name)
        try:
            os.fchmod(target.fileno(), 0o600)
            target.write(data)
            target.flush()
            os.fsync(target.fileno())
            os.replace(path, destination)
            directory = os.open(destination.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            path.unlink(missing_ok=True)


def retry(action):
    last = None
    for attempt in range(3):
        try:
            return action()
        except board.RecipeError as error:
            if error.code == 2:
                raise
            last = error
            if attempt < 2:
                time.sleep(0.05 * (attempt + 1))
    raise last


def rekey(config, state):
    candidate = state["candidate"]
    org_seats.session_of({"config": str(config), "session": candidate["session"]})
    current = lead(board.board_status(config))
    current_fp = current["fingerprint"]
    if state["new_fingerprint"]:
        if current_fp != state["new_fingerprint"]:
            raise board.RecipeError("top lead key changed outside this switch; refusing to overwrite it")
        return
    if current_fp != state["expect_lead"]:
        claim = current.get("claim") or {}
        if claim.get("state") != "bound" or not same_session(claim.get("session"), candidate["session"]):
            raise board.RecipeError("stale --expect-lead fingerprint; top lead key changed")
        if fingerprint(state["new_handover"]) == current_fp:
            state["new_fingerprint"] = current_fp
            save(config, state)
            return
        # An interrupted REKEY may have saved its new key before writing its
        # handover. It is still bound to this exact candidate session. Recover
        # by compare-and-replacing that orphan key, never the unrelated lead.
    board.malak("--config", config, "rekey", "lead", "--session", str(candidate["session"]["pid"]),
                "--fingerprint", current_fp, "--out", state["new_handover"])
    current_fp = lead(board.board_status(config))["fingerprint"]
    if fingerprint(state["new_handover"]) != current_fp:
        raise board.RecipeError("new lead handover is not yet installed; run the switch again")
    state["new_fingerprint"] = current_fp
    save(config, state)


def switch(config, name, expected, new_handover=None):
    state = None
    try:
        with org_state.locked(config) as roster:
            if roster is None:
                raise board.RecipeError("run org setup on the top board first")
            state = load(config)
            replacement = (roster.get("candidate") or {}).get("retirement")
            if state and replacement and replacement.get("candidate") == state["candidate"]["name"] and replacement.get("step") == state["step"] and state["candidate"]["name"] != name:
                (org_state.folder(config) / "switch.json").unlink(missing_ok=True)
                state = None
            if state and (state["candidate"]["name"] != name or state["expect_lead"] != expected):
                raise board.RecipeError("another switch is in progress; resume its candidate and original --expect-lead")
            if state and "completed_board_ids" not in state:
                state["completed_board_ids"] = [board_id(Path(path)) for path in state["completed_boards"]]
            if state is None:
                candidate = roster.get("candidate")
                if not candidate or candidate["name"] != name:
                    raise board.RecipeError("no seated candidate with that name")
                if org_state.limits(roster)["top_lead"] < 1:
                    raise board.RecipeError("active top_lead limit reached")
                current = lead(board.board_status(config))
                if current["fingerprint"] != expected:
                    raise board.RecipeError("stale --expect-lead fingerprint; top lead key changed")
                person = next((person for person in board.board_status(config)["participants"] if person["id"] == candidate["id"]), None)
                if not person or person["revoked"]:
                    raise board.RecipeError("candidate worker seat was revoked")
                state = {"candidate": candidate, "expect_lead": expected,
                         "old_session": (current.get("claim") or {}).get("session"),
                         "new_handover": new_handover or str(org_state.folder(config) / f"top-{uuid.uuid4().hex}.handover"),
                         "new_fingerprint": None, "step": "rekey", "completed_boards": [], "completed_board_ids": []}
                save(config, state)
            if state["step"] != "rekey":
                current = lead(board.board_status(config))
                claim = current.get("claim") or {}
                if current["fingerprint"] != state["new_fingerprint"] or not same_session(claim.get("session"), state["candidate"]["session"]):
                    raise board.RecipeError("top lead key or session changed outside this switch; refusing to continue")
            if state["step"] == "rekey":
                retry(lambda: rekey(config, state))
                candidate = state["candidate"]
                roster["top_lead"] = {"name": name, "session": candidate["session"], "handover": candidate["handover"], "fingerprint": state["new_fingerprint"], "ramp_id":candidate["id"], **({"retirement":candidate["retirement"]} if candidate.get("retirement") else {})}
                # An explicit neutral key wins over the legacy key during migration.
                org_state.save(config, roster)
                state["step"] = "revoke candidate"
                state["completed_boards"] = [str(config)]
                state["completed_board_ids"] = [roster["top_board_id"]]
                save(config, state)
            if state["step"] == "revoke candidate":
                retry(lambda: org_seats.revoke_seat({"config": str(config), "id": state["candidate"]["id"]}))
                install(state["new_handover"], state["candidate"]["handover"])
                install(state["new_handover"], org_state.folder(config).parent / "lead.handover")
                state["step"] = "seats"
                save(config, state)
            if state["step"] == "seats":
                key = f"top:{name}"
                for lead_name, entry in roster["leads"].items():
                    if not entry["active"] or org_state.identity(entry) in state["completed_board_ids"]:
                        continue
                    retry(lambda: org_seats.issue_board(config, roster, key, lead_name))
                    # Revoke the outgoing top lead and candidate reader seats
                    # only after the replacement seat on this board is granted.
                    for reader, seats in roster["seats"].items():
                        if reader != key and reader.startswith(("top:", "chief_of_staff:", "candidate:")):
                            for seat in seats:
                                if org_state.identity(seat) == org_state.identity(entry):
                                    retry(lambda seat=seat: org_seats.revoke_seat(seat))
                    state["completed_boards"].append(entry["config"])
                    state["completed_board_ids"].append(org_state.identity(entry))
                    save(config, state)
                roster["candidate"] = None
                org_state.save(config, roster)
                state["step"] = "rail"
                (org_state.folder(config) / "switch.json").unlink(missing_ok=True)
        # The owner may be a different session. Only the newly bound lead can
        # publish the final rail event; its first command/watcher retries it.
        out.details(f"Top lead switched to {name}.", (("Completed boards", ", ".join(state["completed_boards"])),
                    ("Next", "The new top lead reconnects with its existing handover path; its first command publishes the switch on rail.")))
    except (board.RecipeError, OSError, KeyError, ValueError):
        if state:
            out.details("Top switch paused; safe to run again with the same candidate and --expect-lead.",
                        (("Step", state["step"]), ("Completed boards", ", ".join(state["completed_boards"]))), stream=__import__("sys").stderr)
        raise
