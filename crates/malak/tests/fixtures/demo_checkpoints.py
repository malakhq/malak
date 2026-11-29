"""Use the test watchdog for demo checkpoints around real processes."""

import os
import json
from pathlib import Path
import signal
import subprocess
import sys
import time


if Path(sys.argv[0]).name == "demo.py":
    watchdog = int(os.environ["MALAK_TEST_WATCHDOG"])
    if clock_trigger := os.environ.get("MALAK_TEST_DEMO_CLOCK_TRIGGER"):
        monotonic = time.monotonic
        trigger = Path(clock_trigger)

        def demo_time():
            return monotonic() + (120 if trigger.exists() else 0)

        time.monotonic = demo_time
    real_run = subprocess.run
    refused_revoke = False

    def run(command, *args, **kwargs):
        global refused_revoke
        owner_command = command[3] if command[1:2] == ["--config"] else None
        if owner_command in {"get", "read", "send"}:
            handover = (kwargs.get("env") or os.environ).get("MALAK_HANDOVER", "")
            assert not handover.endswith("/lead.handover"), "demo supervisor borrowed the lead seat"
        # Allow the test board queries to finish under concurrent checks.
        if owner_command and kwargs.get("timeout") is not None:
            kwargs["timeout"] = watchdog
        cleanup = (json.loads(command[5]) if owner_command == "recipe"
                   and command[4:5] == ["__demo-authority"] else {})
        if cleanup.get("action") == "close":
            assert Path(command[2]).is_file(), "demo deleted board files before closing its permits"
        if (cleanup.get("action") == "cleanup" and cleanup.get("ids") and not refused_revoke
                and os.environ.get("MALAK_TEST_DEMO_REFUSE_REVOKE")):
            refused_revoke = True
            return subprocess.CompletedProcess(command, 3, "", "Fixture revocation failure")
        result = real_run(command, *args, **kwargs)
        if (owner_command == "enrol" and result.returncode == 0
                and "--reader-seat" not in command
                and os.environ.get("MALAK_TEST_DEMO_INTERRUPT_ENROLMENT")):
            os.kill(os.getpid(), signal.SIGINT)
        return result

    subprocess.run = run

if Path(sys.argv[0]).name == "demo.py" and (
        os.environ.get("MALAK_TEST_DEMO_SUPERVISOR_BRIEF") or os.environ.get("MALAK_TEST_DEMO_EXE")):
    class DemoLauncher(subprocess.Popen):
        def __init__(self, command, *args, **kwargs):
            if command[1:2] == ["--config"] and command[3:5] == ["recipe", "worker-start"]:
                command = list(command)
                if os.environ.get("MALAK_TEST_DEMO_SUPERVISOR_BRIEF"):
                    separator = command.index("--")
                    command[separator:separator] = ["--brief", str(Path(kwargs["cwd"]) / "task-1.md")]
                if executable := os.environ.get("MALAK_TEST_DEMO_EXE"):
                    command[0] = executable
            super().__init__(command, *args, **kwargs)

    subprocess.Popen = DemoLauncher

if Path(sys.argv[0]).name == "demo.py" and os.environ.get("MALAK_TEST_DEMO_WAIT_FOR_LEAD_EXIT"):
    class WaitForLeadExit(subprocess.Popen):
        def __init__(self, command, *args, **kwargs):
            super().__init__(command, *args, **kwargs)
            if kwargs.get("start_new_session") and command[0] == "claude":
                try:
                    self.wait(timeout=watchdog)
                except subprocess.TimeoutExpired:
                    self.kill()
                    self.wait()
                    raise

    subprocess.Popen = WaitForLeadExit
