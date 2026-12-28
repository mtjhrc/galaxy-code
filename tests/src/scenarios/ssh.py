#!/usr/bin/env python3
"""Stand in for SSH transport while running the real deployment and binary locally."""
import getpass
import os
import sys

assert sys.argv[-3:-1] == ["--", "alice@lab"]
assert "-a" in sys.argv and "ClearAllForwardings=yes" in sys.argv
assert getpass.getpass("SSH test password: ") == "only-at-terminal"
os.chdir(os.environ["HOME"])
os.execl("/bin/sh", "sh", "-c", sys.argv[-1])
