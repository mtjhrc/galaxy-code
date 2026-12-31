#!/usr/bin/env python3
"""Stand in for SSH transport while running the real deployment and binary locally."""
import subprocess
import os
import sys

assert sys.argv[-3:-1] == ["--", "alice@lab"]
assert "-a" in sys.argv and "ClearAllForwardings=yes" in sys.argv
assert subprocess.check_output([os.environ["SSH_ASKPASS"], "SSH test password: "], text=True).strip() == "only-at-terminal"
os.chdir(os.environ["HOME"])
os.execl("/bin/sh", "sh", "-c", sys.argv[-1])
