"""Run unittest with fixture cleanup when the parent check stops this process."""

import signal
import time
import unittest


class CleanupResult(unittest.TextTestResult):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.timings = []

    def startTest(self, test):
        self.started = time.monotonic()
        super().startTest(test)

    def stopTest(self, test):
        # Unittest skips doCleanups when KeyboardInterrupt leaves a test.
        # On normal completion the cleanup stack is already empty.
        try:
            test.doCleanups()
        finally:
            self.timings.append((time.monotonic() - self.started, test.id()))
            super().stopTest(test)

    def stopTestRun(self):
        super().stopTestRun()
        self.stream.writeln("\nSlowest internal tests:")
        for seconds, name in sorted(self.timings, reverse=True)[:5]:
            self.stream.writeln(f"  {seconds:.3f}s {name}")


class CleanupRunner(unittest.TextTestRunner):
    resultclass = CleanupResult


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    unittest.main(module=None, testRunner=CleanupRunner)
