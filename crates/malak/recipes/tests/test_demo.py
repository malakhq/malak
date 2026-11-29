"""Demo supervision after the native starter detaches its worker."""

from contextlib import contextmanager
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import demo


LAUNCHER = """
import os
from pathlib import Path
import subprocess
import sys
import time
from worker_queue import LaunchRecord

state = Path(sys.argv[1])
with LaunchRecord(state, 'worker').claim():
    record = LaunchRecord(state, 'worker')
    evidence = {'launcher_pid': os.getpid(), 'phase': 'reporting', 'last_exit_status': 0}
    record.save(evidence)
    if sys.argv[3] == 'agent':
        subprocess.Popen([sys.executable, '-c',
            "import signal, pathlib, sys; signal.signal(signal.SIGTERM, signal.SIG_IGN); "
            "pathlib.Path(sys.argv[1]).touch(); signal.pause()", str(state / 'agent-ready')])
        while not (state / 'agent-ready').exists():
            time.sleep(0.01)
    (state / 'ready').touch()
    while not (state / 'finish').exists():
        time.sleep(0.01)
    record.save({**evidence, 'phase': sys.argv[2]})
"""


class DetachedDemoTests(unittest.TestCase):
    @contextmanager
    def worker(self, *, phase="complete", agent=False):
        with tempfile.TemporaryDirectory() as folder:
            state = Path(folder)
            environment = {**os.environ, "PYTHONPATH": str(Path(demo.__file__).parent)}
            worker = subprocess.Popen(
                [sys.executable, "-B", "-c", LAUNCHER, folder, phase, "agent" if agent else ""],
                env=environment, start_new_session=True,
            )
            starter = subprocess.Popen([sys.executable, "-c", "pass"])
            try:
                starter.wait(timeout=5)
                deadline = time.monotonic() + 5
                while not (state / "ready").exists():
                    self.assertIsNone(worker.poll(), "fixture launcher exited before readiness")
                    self.assertLess(time.monotonic(), deadline, "fixture launcher did not become ready")
                    time.sleep(0.01)
                yield demo.DemoWorker(starter, state, "worker"), worker, state
            finally:
                demo.signal_group(worker, signal.SIGKILL)
                worker.wait(timeout=5)
                starter.wait(timeout=5)

    def test_exited_starter_does_not_complete_a_live_detached_worker(self):
        with self.worker() as (handle, worker, state):
            self.assertIsNone(handle.poll())
            self.assertEqual(handle.pid, worker.pid)
            (state / "finish").touch()
            worker.wait(timeout=5)
            self.assertEqual(handle.poll(), 0)
            self.assertEqual(handle.wait(), 0)

    def test_failed_detached_reporting_is_not_success(self):
        with self.worker(phase="failed") as (handle, worker, state):
            (state / "finish").touch()
            worker.wait(timeout=5)
            self.assertEqual(handle.poll(), 3)

    def test_stopping_retains_the_group_after_the_launcher_exits(self):
        with self.worker(agent=True) as (handle, worker, _):
            group = worker.pid
            demo.stop_processes([handle])
            self.assertEqual(handle.pid, group)
            self.assertEqual(worker.wait(timeout=5), -signal.SIGTERM)
            self.assertEqual(handle.returncode, 3)
            deadline = time.monotonic() + 5
            while demo.signal_group(worker, 0):
                self.assertLess(time.monotonic(), deadline, "detached agent survived cleanup")
                time.sleep(0.01)


if __name__ == "__main__":
    unittest.main()
