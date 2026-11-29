"""Start the demo lead in a private workspace and give it one goal."""

import argparse
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import re
import secrets
import select
import shlex
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time

import adapters
from agent_launch import MALAK_EXE, hook_definitions
import board_data
import caller
import demo_board
from recipe_board import handover_identity
import recipe_output as out
from worker_queue import LaunchRecord


SHUTDOWN_GRACE = 1
POLL_INTERVAL = 0.05
BOARD_WAIT = 5
BOARD_START_WAIT = 30
DEMO_TIMEOUT = 300


class DemoWorker:
    """Follow this run's detached launcher through its ordinary launch record."""

    def __init__(self, process, state, participant):
        self.process = process
        self.record = LaunchRecord(state, participant)
        self.returncode = None
        self._pid = process.pid

    @property
    def pid(self):
        evidence, live = self.record.observe()
        if live and evidence:
            self._pid = evidence["launcher_pid"]
        return self._pid

    def poll(self):
        if self.returncode is not None:
            return self.returncode
        initial = self.process.poll()
        if initial is None:
            return None
        evidence, live = self.record.observe()
        if live:
            return None
        self.returncode = initial or (
            evidence.get("last_exit_status", 0) or 0
            if evidence and evidence.get("phase") == "complete" else 3)
        return self.returncode

    def send_signal(self, signum):
        os.kill(self.pid, signum)

    def wait(self):
        while self.poll() is None:
            time.sleep(POLL_INTERVAL)
        self.process.wait()
        return self.returncode


@contextmanager
def running_board(board, marker, stopping, proof, *, keep):
    log = board.state / "board.log"
    env = {**os.environ}
    env.pop("MALAK_HANDOVER", None)
    env["MALAK_CALLER_PERMIT"] = proof["permits"]["cleanup"]
    ready = False
    with log.open("xb") as output:
        process = subprocess.Popen(
            [MALAK_EXE, "--config", board.config, "board", "start"],
            env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=output,
            start_new_session=True, pass_fds=(marker.fileno(),),
        )
        try:
            deadline = time.monotonic() + BOARD_START_WAIT
            while not stopping():
                if time.monotonic() >= deadline:
                    raise OSError("the demo board timed out during startup")
                if select.select([process.stdout], [], [], POLL_INTERVAL)[0]:
                    ready = process.stdout.readline() == b"ready\n"
                    if not ready:
                        raise OSError(log.read_text(errors="replace").strip()
                                      or "the demo board exited before it was ready")
                    break
            yield ready
        finally:
            process.stdout.close()
            if not keep or not ready:
                try:
                    if ready and process.poll() is None:
                        caller.cleanup(board.config, proof["permits"]["cleanup"], stop=True)
                        process.wait(timeout=SHUTDOWN_GRACE)
                except (board_data.RecipeError, OSError, subprocess.TimeoutExpired) as error:
                    out.error("stop the demo board", error, "The demo host will stop its board process.")
                finally:
                    stop_processes([process])


def agent_command(tool, sockets, sandbox, *, lead=False, trust=()):
    return adapters.get(tool).demo_command(sockets, sandbox, lead, trust)


WORKER_PROMPT = """Handle the proven lead task delivered by the Malak hook. The demo host starts
you before the lead posts your task. If the hook has not delivered a task yet,
wait with `malak read --wait 30 "$MALAK_HOOK_INBOX"` until you receive a proven
task from lead, and acknowledge it. When you need to ask the
lead a question, use `malak recipe ask --blocks TEXT --option A --option B
--recommend A` with the question on stdin. Wait for the lead's answer with
`malak read --wait 30 "$MALAK_HOOK_INBOX"`. Check your hook context for the
answer too. Return only the short task result. The launcher posts it."""


def lead_prompt(goal, names):
    return f"""You are the lead agent on a local Malak board. Run this demonstration using
only the board and files in your current workspace. Stay in this session
until you have a report or a known launch or reporting failure for each worker.

The goal is the following JSON string: {json.dumps(goal, ensure_ascii=False)}

1. Divide the goal into exactly five small tasks. Write one standalone brief
   per task, named task-1.md through task-5.md. Make each task take one short
   response. Include any goal context the worker needs in its brief. If a task
   calls for a clarification, say explicitly to send it on the Malak questions
   channel and wait for a reply before giving the result.
2. Verify all five briefs are nonempty, then write `start` to a file named
   `launch` in this directory. The demo host enrols and starts the workers named
   {', '.join(names)} without posting tasks. Wait for `workers.json`, which
   contains each worker's number, name, enrolled id and whether it started.
   First post every started worker's brief yourself, with your own lead seat:
   `malak send --json --kind task to/ID - < task-N.md > task-N.receipt.json`.
   Substitute its enrolled ID and task number from workers.json. Do this once
   per started worker, before waiting for reports. The host never posts tasks
   or uses your seat. Keep each JSON receipt so the host can verify the exact
   task on the board. A worker that did not start is a known launch failure;
   consult worker-N.log. Do not enrol or launch workers yourself.
3. Poll with `malak read --json --wait 10 lead questions`. Save each worker report
   you count in `report-receipts.json`, a JSON array of references with channel
   `lead`, creation, position, id and sender from the board's JSON record.
   Keep all references, and save them before acknowledging a report. The host
   verifies these exact links if a launcher stops after its report was accepted.
   Answer a demo worker's
   question using `malak send --kind note --reply-to questions CREATION POSITION
   to/SENDER_ID ANSWER`. Use the creation and position in the question header
   and the sender ID from `malak read --json questions`. Count one result per worker
   from `lead`. If a worker exits with an error, consult the launcher output and
   record that failure. If a worker's report is missing, check worker-N.log
   for a launch or reporting error.
   Leave messages from other participants alone. Do not
   acknowledge through any message unrelated to this demo.
4. Once you have all five results or know why a worker failed, print a short
   summary of the goal and each worker's result to stdout.
"""


def progress(message):
    if sys.stdout.isatty():
        print(message, flush=True)


def start(tool, goal, sandbox, yes, timeout, keep):
    definitions = None
    adapter = adapters.get(tool)
    if adapter.demo_trust:
        definitions = hook_definitions(adapter.delivery_tool or adapter.key)
        if out.interactive(sys.stderr):
            out.details(f"{adapter.display} hooks for this demo", tuple(definitions.items()), stream=sys.stderr)
        else:
            print(f"{adapter.display} hooks for this demo", file=sys.stderr)
            for event, command in definitions.items():
                print(f"  {event}: {out.display(command)}", file=sys.stderr)
        if not yes:
            print("trust these for this session? y/N ", end="", file=sys.stderr, flush=True)
            answer = sys.stdin.readline()
            if not sys.stdin.isatty():
                print(file=sys.stderr)
            if answer.strip().lower() not in {"y", "yes"}:
                print(f"{adapter.display} hook trust was declined.", file=sys.stderr)
                return 2
    if sandbox == "off":
        print("Warning: the demo lead and workers have full access as your user.", file=sys.stderr)

    interrupted = 0

    def request_stop(signum, _frame):
        nonlocal interrupted
        interrupted = interrupted or signum

    signal.signal(signal.SIGTERM, request_stop)
    signal.signal(signal.SIGINT, request_stop)
    root = demo_board.board_root()
    # This is the owner-only audit/control root. No demo board directory is
    # created until the native caller policy accepts the owner confirmation.
    root.mkdir(mode=0o700, exist_ok=True)
    root = root.resolve()
    board = demo_board.DemoBoard(root / f"demo-{secrets.token_hex(6)}")
    prefix = f"demo-{secrets.token_hex(3)}"
    names = [f"{prefix}-{number}" for number in range(1, 6)]
    out.details("Demo plan", (("Board", board.name), ("Workers", ", ".join(names)),
                              ("Reader", "owner-reader (read-only receipts)")), stream=sys.stderr)
    plan = [{"role": name, "boards": [str(board.config)], "name": name, "reader": False}
            for name in names]
    plan.append({"role": "owner", "boards": [str(board.config)],
                 "name": "owner-reader", "reader": True})
    proof = caller.authorise(
        board.config, "demo", "demo", ["malak", "recipe", "demo", *sys.argv[1:]],
        owner=True, confirmation="start demo", prompt="Type start demo to create this demo: ",
        plan=plan, planned_root=root)
    try:
        return run_confirmed_demo(board, names, proof, tool, goal, sandbox, definitions,
                                  lambda: interrupted, timeout=timeout, keep=keep)
    finally:
        if Path(proof["control"]).exists():
            caller.close(board.config, proof["permits"]["cleanup"])


def run_confirmed_demo(board, names, proof, tool, goal, sandbox, definitions, interruption, *,
                       timeout, keep):
    demo_board.reap_stopped(board.folder.parent)
    if interruption():
        return 128 + interruption()
    board.folder.mkdir(mode=0o700)
    with board.mark(keep) as marker:
        print(f"The demo runs on its own board, {board.name}.", flush=True)
        status = 3
        try:
            with running_board(board, marker, interruption, proof, keep=keep) as ready:
                if ready:
                    caller.bind_created(board.config, proof["permits"]["cleanup"])
                    mailbox = shlex.join([
                        "env", "-u", "MALAK_HANDOVER", "malak",
                        "--config", str(board.config), "mailbox",
                    ])
                    print(f"Open {out.display(mailbox)} in another terminal to watch the demo.",
                          flush=True)
                    workspace = Path(tempfile.mkdtemp(prefix="demo.", dir=board.state))
                    status = supervise(board, tool, goal, sandbox, definitions, workspace,
                                       interruption, names=names, proof=proof,
                                       timeout=timeout, keep=keep)
        finally:
            if keep:
                out.details(f"Kept demo board {board.name}.", (
                    ("Stop", shlex.join(["malak", "--config", str(board.config), "board", "stop"])),
                    ("Remove", f"malak recipe demo --remove {board.name}"),
                ))
            caller.close(board.config, proof["permits"]["cleanup"])
    if not keep:
        print(f"Removed demo board {board.name}.", flush=True)
    return 128 + interruption() if interruption() else status


def supervise(board, tool, goal, sandbox, definitions, workspace, interruption, *, names, proof,
              timeout, keep):
    config, state, sockets = board.config, board.state, board.sockets
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("MALAK_DEMO_", "MALAK_HOOK_", "MALAK_REPORT_", "MALAK_TASK_"))}
    for key in ("MALAK_PARTICIPANT_ID", "MALAK_RECIPE_CONFIG", "MALAK_RECIPE_HOOK_STATE",
                "MALAK_RECIPE_NATIVE_HOOK", "MALAK_RECIPE_NATIVE_ONLY", "MALAK_WORKER_HANDOVER",
                "MALAK_HANDOVER", "MALAK_CALLER_PERMIT", "MALAK_CALLER_PERMITS", "MALAK_CALLER_ACTION",
                "MALAK_CALLER_RUN", "MALAK_RECIPE_CALLER", "MALAK_OWNER_LAUNCH_TOKEN"):
        env.pop(key, None)
    lead_env = {**env, "MALAK_HANDOVER": str(state / "lead.handover")}
    reader_env = dict(env)
    lead = None
    lead_log = None
    workers = []
    enrolled = {}
    readers = {}
    manifest = []
    delivered = None
    receipts = []
    early = False
    lead_stopped = False
    stop_reason = None
    deadline = time.monotonic() + timeout

    def stopping():
        return interruption() or time.monotonic() >= deadline

    with ExitStack() as stack:
        try:
            env["TMPDIR"] = stack.enter_context(
                tempfile.TemporaryDirectory(prefix="tmp.", dir=workspace))
            lead_env["TMPDIR"] = env["TMPDIR"]
            reader = enrol_demo_worker(config, state, "owner-reader", readers,
                                       role="owner", reader=True)
            reader_env["MALAK_HANDOVER"] = str(reader)
            progress(f"Starting {tool} lead.")
            trust = (adapters.get(tool).session_trust(workspace, definitions, env=env, stopping=stopping)
                     if definitions else [])
            if not stopping():
                lead_log = stack.enter_context((workspace / "lead.log").open("x+b"))
                lead = subprocess.Popen(
                    [*agent_command(tool, sockets, sandbox, lead=True), lead_prompt(goal, names)],
                    cwd=workspace, env=lead_env, stdin=subprocess.DEVNULL, stdout=lead_log,
                    stderr=lead_log, start_new_session=True,
                )
                briefs = wait_for_briefs(lead, workspace, len(names), stopping)
                early = not briefs and not stopping()
                if briefs and not stopping() and lead.poll() is None:
                    private = Path(stack.enter_context(
                        tempfile.TemporaryDirectory(prefix="demo-briefs.", dir=state)))
                    command = agent_command(tool, sockets, sandbox, trust=trust)
                    manifest = start_workers(config, workspace, private, names, command,
                                             env, proof["permits"], workers, enrolled,
                                             lambda: stopping() or lead.poll() is not None)
                    if len(workers) == len(names) and wait_for_worker_starts(
                        workers, lambda: stopping() or lead.poll() is not None,
                    ) and not stopping():
                        print(f"Demo lead and five workers started with {tool}.", flush=True)
                    wait_for_processes([worker for worker, _ in workers], stopping, lead=lead)
                    if not stopping() and lead.poll() is None:
                        delivered = accepted_reports(config, reader_env, workspace, workers)
                        if len(delivered) < len(names) and lead.poll() is None:
                            stop_reason = "Demo stopped because worker reports were missing."
                            lead_stopped = True
                            stop_processes([lead])
                wait_for_processes([lead], stopping)
        except (board_data.RecipeError, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
            out.error("run the demo", error, "Check the agent CLI and board state directory.")
            stop_reason = "Demo stopped after a launcher error."
        finally:
            if time.monotonic() >= deadline:
                stop_reason = ("Demo timed out. Rerun with --timeout SECONDS "
                               "if the agent service needs more time.")
            children = [worker for worker, _ in workers]
            cancelled_workers = {worker for worker in children if worker.poll() is None}
            if lead is not None:
                lead_stopped = lead_stopped or lead.poll() is None
                children.append(lead)
            try:
                stop_processes(children)
            except OSError as error:
                out.error("stop the demo processes", error, "Check the lead and worker logs.")
                stop_reason = "Demo stopped after a cleanup error."
            try:
                if delivered is None:
                    delivered = accepted_reports(config, reader_env, workspace, workers)
                try:
                    receipts = record_receipts(config, state, workspace, reader_env, manifest, proof["caller"])
                except OSError as error:
                    out.error("record the demo receipts", error, "Check the demo workspace.")
                    stop_reason = stop_reason or "Demo receipts could not be recorded."
            finally:
                cleanup = retire_workers(config, enrolled, proof["permits"]["cleanup"])
                reader_cleanup = retire_workers(config, readers, proof["permits"]["cleanup"], reader=True)
                cleanup.extend(("Reader", value) for _, value in reader_cleanup)
        if stop_reason is None and len(delivered) == len(names) and len(receipts) != len(names):
            stop_reason = "Demo task or launch receipts were missing."
        if not lead_stopped and stop_reason is None and any(
            worker in cancelled_workers and expected not in delivered for worker, expected in workers
        ):
            stop_reason = "Demo stopped waiting workers after the lead exited."
        succeeded = sum(status == 0 for status in delivered.values())
        lead_status = (
            exit_status(lead.returncode)
            if lead is not None and lead.returncode is not None else None
        )
        return write_outcome(
            workspace, lead_log, lead_status, succeeded, len(delivered), len(names),
            [("Receipts", f"{len(receipts)} of {len(names)} tasks and launches"), *cleanup],
            early=early, interrupted=interruption(), stop_reason=stop_reason,
            lead_stopped=lead_stopped, keep=keep,
        )


def read_brief(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
            raise OSError(f"{path.name} must be a regular file")
        brief = source.read(32769)
        if not brief or len(brief) > 32768:
            raise OSError(f"{path.name} is empty or exceeds 32 KiB")
        return brief


def wait_for_briefs(lead, workspace, total, stopping):
    # The lead can publish briefs. Command arguments, worker identities and
    # executable selection remain under the host's control.
    progress(f"Waiting for {total} briefs.")
    launch = workspace / "launch"
    paths = [workspace / f"task-{number}.md" for number in range(1, total + 1)]
    unseen = paths.copy() if sys.stdout.isatty() else []
    while not stopping():
        ready = launch.exists()
        for path in unseen[:]:
            try:
                info = path.lstat()
            except OSError:
                continue
            if stat.S_ISREG(info.st_mode) and info.st_size:
                progress(f"Found {path.name}.")
                unseen.remove(path)
        if ready:
            try:
                return [read_brief(path) for path in paths]
            except OSError as error:
                out.error("launch the demo workers", error, "Correct the briefs and try again.")
                # Let the lead notice and fix the bad request before retrying.
                launch.unlink(missing_ok=True)
        if lead.poll() is not None:
            break
        time.sleep(POLL_INTERVAL)
    return []


def wait_for_worker_starts(workers, stopping):
    while True:
        pending = [worker for worker, expected in workers
                   if not expected.with_suffix(".started").is_file()]
        if not pending:
            return True
        if stopping() or any(worker.poll() is not None for worker in pending):
            return False
        time.sleep(POLL_INTERVAL)


def start_workers(config, workspace, private, names, command, env, permits, workers, enrolled,
                  stopping):
    host_scratch = private / "tmp"
    host_scratch.mkdir(mode=0o700)
    # The launcher extracts its support files here. Give only the agent
    # process the scratch directory that is writable inside its sandbox.
    worker_env = {**env, "TMPDIR": str(host_scratch), "MALAK_DEMO_AGENT_TMPDIR": env["TMPDIR"]}
    manifest = []
    for number, name in enumerate(names, 1):
        entry = {"number": number, "name": name, "id": None, "started": False}
        manifest.append(entry)
        if stopping():
            break
        expected = private / f"report-{number}.expected"
        log = workspace / f"worker-{number}.log"
        try:
            with log.open("x") as output:
                try:
                    progress(f"Starting worker {name}.")
                    handover = enrol_demo_worker(config, workspace.parent, name, enrolled, role=name)
                    entry["id"] = handover_identity(handover)[1]
                    if stopping():
                        break
                    argv = [MALAK_EXE, "--config", str(config), "recipe", "worker-start", name,
                            "--unbound", "--detach", "--no-watcher", "--", *command, WORKER_PROMPT]
                    launch = caller.authorise_launch(config, name, entry["id"], permits[name], argv)
                    process = subprocess.Popen(
                        argv,
                        cwd=workspace, env={**worker_env, "MALAK_DEMO_REPORT_RECORD": str(expected),
                                            "MALAK_DEMO_HANDOVER": str(handover), **launch["env"]},
                        stdin=subprocess.DEVNULL, stdout=output, stderr=output, start_new_session=True,
                    )
                    worker = DemoWorker(process, workspace.parent, entry["id"])
                    workers.append((worker, expected))
                    entry["started"] = True
                except (board_data.RecipeError, OSError, ValueError, KeyError,
                        subprocess.SubprocessError) as error:
                    out.details("Demo worker could not start.", (("Reason", error),), stream=output)
        except OSError as error:
            out.error(f"write the log for demo worker {number}", error, f"Check access to {log}.")
    pending = workspace / ".workers.json"
    pending.write_text(json.dumps(manifest))
    pending.replace(workspace / "workers.json")
    return manifest


def enrol_demo_worker(config, state, name, enrolled, *, role, reader=False):
    # The supervisor can finish enrolling even if cancellation arrives before
    # the worker launcher starts. Keep its exact ID before handing off the key.
    private = Path(tempfile.mkdtemp(prefix="worker.", dir=state))
    handover = private / "handover"
    try:
        caller.use_reader(config, role)
        if reader:
            grants = ["--grant", "**:get"]
            for channel in ("calls", "questions", "briefs", "rail"):
                grants.extend(("--grant", f"{channel}:read"))
            result = board_data.malak(
                "--config", config, "enrol", "--json", "--out", handover,
                "--reader-seat", "--session", str(os.getpid()), *grants, name,
                timeout=BOARD_WAIT)
            participant = json.loads(result.stdout)["id"]
        else:
            participant = board_data.enrol_lead_sender(
                config, name, handover, "--unbound", timeout=BOARD_WAIT)
    except (board_data.RecipeError, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        # The board can save the identity before a handover write or an
        # enrolment reply fails. Use evidence specific to this owner call.
        saved = re.search(r"^  Reason +participant ([a-z0-9]{8,32}) was enrolled but its handover failed:",
                          str(error), re.MULTILINE)
        if saved:
            enrolled[saved[1]] = handover
        elif handover.is_file():
            _, participant, _ = handover_identity(handover)
            enrolled[participant] = handover
        else:
            private.rmdir()
        raise
    enrolled[participant] = handover
    return handover


def retire_workers(config, enrolled, cleanup_permit, *, reader=False):
    revoked = 0
    problems = []
    for participant, handover in enrolled.items():
        try:
            caller.cleanup(config, cleanup_permit, participant_ids=[participant])
            revoked += 1
        except (board_data.RecipeError, OSError, subprocess.SubprocessError) as error:
            problems.append(("Cleanup", f"Could not revoke worker {participant}. {error}"))
        try:
            handover.unlink(missing_ok=True)
        except OSError as error:
            problems.append(("Cleanup", f"Could not remove worker {participant}'s handover. {error}"))
    return [("Revoked", f"{revoked} of {len(enrolled)} {'readers' if reader else 'workers'}"), *problems]


def board_json(config, env, *command):
    result = subprocess.run(
        [MALAK_EXE, "--config", config, *command, "--json"],
        env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=5,
    )
    if result.returncode:
        raise OSError(result.stderr.strip() or f"malak exited with status {result.returncode}")
    return json.loads(result.stdout)


def accepted_reports(config, env, workspace, workers):
    delivered = {}
    expected = {}
    links = []
    for worker, path in workers:
        try:
            sender, message_id, status = path.read_text().splitlines()
            status = int(status)
        except (OSError, ValueError):
            # A launcher may stop before it prepares a report.
            continue
        if sender != worker.record.id:
            out.error("confirm a demo report", "Unverified report receipt: unexpected worker sender.",
                      "Check the worker launch record.")
            continue
        expected[sender, message_id] = (path, status)
        try:
            launch = worker.record.load() or {}
            if receipt := launch.get("report_receipt"):
                links.append({**receipt, "channel": "lead", "sender": sender})
        except (OSError, ValueError, TypeError) as error:
            out.error("confirm a demo report", f"Unverified launch receipt: {error}",
                      "Check the worker launch record.")
    # The lead retains exact links for the window after SEND was accepted but
    # before a stopped launcher can save its authenticated report receipt.
    try:
        saved = json.loads(read_brief(workspace / "report-receipts.json"))
        if not isinstance(saved, list):
            raise ValueError("report links must be a JSON array")
        links.extend(saved)
    except FileNotFoundError:
        pass
    except (OSError, ValueError) as error:
        out.error("confirm demo reports", f"Unverified saved report links: {error}",
                  "Check the lead's report-receipts.json.")

    confirmed_links = set()
    for reference in links:
        try:
            address = tuple(reference[field] for field in ("channel", "creation", "position", "id", "sender"))
            if address in confirmed_links:
                continue
            key = reference["sender"], reference["id"]
            if key not in expected or reference["channel"] != "lead":
                raise ValueError("link does not match an expected worker and report ID")
            record = board_json(config, env, "get", "lead", str(reference["position"]))
            if (record.get("kind") != "report" or record.get("grade") != "proven"
                    or record.get("channel") != "lead" or record.get("sender") != key[0]
                    or any(record.get(field) != reference[field] for field in ("creation", "position", "id"))):
                raise ValueError("link does not match the proven worker report on the board")
            path, status = expected[key]
            delivered[path] = status
            confirmed_links.add(address)
        except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
            out.error("confirm a demo report", f"Unverified report link: {error}",
                      "Check the worker receipt and the lead's report-receipts.json.")
    return delivered


def record_receipts(config, state, workspace, env, manifest, expected_caller):
    """Keep exact board task evidence beside the ordinary caller launch record."""
    receipts = []
    for worker in manifest:
        if not worker["started"]:
            continue
        number, participant = worker["number"], worker["id"]
        try:
            task = json.loads(read_brief(workspace / f"task-{number}.receipt.json"))
            record = board_json(config, env, "get", f"to/{participant}", str(task["position"]))
            if (record.get("grade") != "proven" or record.get("kind") != "task"
                    or record.get("sender") != "lead"
                    or record.get("channel") != f"to/{participant}"
                    or any(record.get(key) != task[key] for key in ("creation", "position", "id"))):
                raise ValueError("the task receipt does not match a proven lead task")
            launch = json.loads((state / "launches" / f"{participant}.json").read_text())
            if (launch["id"] != participant or launch["name"] != worker["name"]
                    or launch.get("caller") != expected_caller
                    or launch["board"] != handover_identity(env["MALAK_HANDOVER"])[2]):
                raise ValueError("the worker has no matching caller launch receipt")
            receipts.append({"number": number, "name": worker["name"], "id": participant,
                             "task": {key: record[key] for key in
                                      ("channel", "creation", "position", "id", "sender", "grade", "kind")},
                             "launch": launch})
        except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
            out.error(f"confirm receipts for demo worker {number}", error,
                      "Check the lead task receipt and worker launch record.")
    pending = workspace / ".receipts.json"
    pending.write_text(json.dumps(receipts))
    pending.replace(workspace / "receipts.json")
    return receipts


def wait_for_processes(processes, stopping, *, lead=None):
    deadline = None
    while not stopping() and any(process.poll() is None for process in processes):
        if lead is not None and lead.poll() is not None:
            # A lead can see the last report just before its launcher exits.
            # Give those launchers a bounded drain before stopping the rest.
            if deadline is None:
                deadline = time.monotonic() + SHUTDOWN_GRACE
            if time.monotonic() >= deadline:
                return
        time.sleep(POLL_INTERVAL)


def signal_group(process, signum):
    try:
        os.killpg(process.pid, signum)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        # Some Unix hosts return EPERM when a group has just stopped.
        # An active launcher still has a directly signalable child PID.
        if process.poll() is not None:
            return False
        if signum:
            process.send_signal(signum)
        return True


def stop_processes(processes):
    active = [process for process in processes if process.poll() is None]
    if not active:
        return
    for process in active:
        signal_group(process, signal.SIGTERM)
    groups = active
    deadline = time.monotonic() + SHUTDOWN_GRACE
    while groups and time.monotonic() < deadline:
        for process in groups:
            process.poll()
        groups = [process for process in groups if signal_group(process, 0)]
        if groups:
            time.sleep(POLL_INTERVAL)
    for process in groups:
        signal_group(process, signal.SIGKILL)
    for process in active:
        process.wait()


def exit_status(status):
    return status if status >= 0 else 128 - status


def write_outcome(workspace, lead_log, lead_status, succeeded, confirmed, total, cleanup, *,
                  early, interrupted, stop_reason, lead_stopped, keep):
    status = lead_status or (3 if succeeded != total else 0)
    if interrupted:
        status = 128 + interrupted
        title = "Demo interrupted."
    elif stop_reason is not None:
        if lead_stopped or not lead_status:
            status = 3
        title = stop_reason
    elif early:
        title = "Demo lead exited during startup."
    elif lead_status:
        title = "Demo lead failed."
    elif status:
        title = "Demo workers failed."
    else:
        title = "Demo finished."
    log = workspace / "lead.log"
    fields = [("Workers", f"{succeeded} of {total} workers reported"),
              ("Reports", f"{confirmed} of {total} delivered"),
              *cleanup,
              ("Lead exit", lead_status if lead_status is not None else "Unavailable")]
    if keep:
        fields.extend((("Lead log", log), ("Outcome", workspace / "outcome.txt")))
    elif status:
        fields.append(("Next", "Use --keep to retain logs on the next run."))

    def show_outcome(stream):
        out.details(title, [*fields, ("Demo exit", status)], stream=stream)

    stream = sys.stderr if early else sys.stdout
    if keep:
        try:
            with tempfile.NamedTemporaryFile(mode="w", prefix=".outcome.", dir=workspace,
                                             delete=False) as output:
                pending = Path(output.name)
                try:
                    show_outcome(output)
                    output.close()
                    pending.replace(workspace / "outcome.txt")
                finally:
                    pending.unlink(missing_ok=True)
        except OSError as error:
            status = status or 3
            out.error("publish the demo outcome", error, f"Check {workspace / 'outcome.txt'}.")
            stream = sys.stderr
    if lead_log is not None:
        lead_log.seek(0)
        for line in lead_log:
            print(out.display(line.decode(errors="replace").rstrip("\n")), file=stream)
    show_outcome(stream)
    return status


def authorise_removal(board):
    out.details("Remove demo board", (("Board", board.name), ("Folder", board.folder)), stream=sys.stderr)
    caller.authorise(
        board.config, board.name, "demo-remove", ["malak", "recipe", "demo", "--remove", board.name],
        owner=True, confirmation=board.name,
        prompt=f"Type {board.name} to remove {board.folder}: ", plan=[])


def remove(name):
    if not re.fullmatch(r"demo-[0-9a-f]{12}", name):
        print("Give the name of a demo board.", file=sys.stderr)
        return 2
    board = demo_board.DemoBoard(demo_board.board_root() / name)
    try:
        with board.claim(temporary_only=False) as marker:
            if marker is None:
                print(f"No marked demo board named {name}.", file=sys.stderr)
                return 2
            authorise_removal(board)
            if board.remove_stopped(marker):
                print(f"Removed demo board {name}.")
                return 0
    except BlockingIOError:
        authorise_removal(board)
    stop = shlex.join(["malak", "--config", str(board.config), "board", "stop"])
    print(f"Stop demo board {name} first with {out.display(stop)}.", file=sys.stderr)
    return 2


def positive_seconds(value):
    try:
        seconds = int(value)
        if float(seconds) > 0:
            return seconds
    except (ValueError, OverflowError):
        pass
    raise argparse.ArgumentTypeError("expected a positive whole number of seconds")


def main(args):
    flags = args[:args.index("--")] if "--" in args else args
    if any(arg.split("=", 1)[0] in {"--board", "--config"} for arg in flags):
        print("The demo runs on its own board. Omit --board and --config.", file=sys.stderr)
        return 2
    parser = out.ArgumentParser(prog="malak recipe demo", allow_abbrev=False)
    if args and args[0].split("=", 1)[0] == "--remove":
        parser.add_argument("--remove", required=True, metavar="NAME")
        return remove(parser.parse_args(args).remove)
    parser.add_argument("tool", choices=adapters.demo_tools())
    parser.add_argument("goal")
    parser.add_argument("--sandbox", choices=("on", "off"), default="on")
    parser.add_argument("--yes", action="store_true")
    parser.add_argument("--timeout", type=positive_seconds, default=DEMO_TIMEOUT, metavar="SECONDS")
    parser.add_argument("--keep", action="store_true")
    options = parser.parse_args(args)
    if not options.goal:
        parser.error("give a goal")
    if shutil.which(options.tool) is None:
        out.error(f"launch {options.tool}", "The agent CLI was not found on PATH.",
                  "Install it and sign in before running the demo.")
        return 2
    return start(**vars(options))


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (board_data.RecipeError, OSError, ValueError, KeyError) as error:
        out.error("run the demo", error, "Check the agent CLI and demo board directory.")
        sys.exit(getattr(error, "code", 3))
