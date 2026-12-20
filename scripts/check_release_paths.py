import re
import sys
from pathlib import Path

PROFILE = re.compile(rb"(?i)(?:[a-z]:[/\\]+(?:users|documents and settings)[/\\]+|(?<![a-z0-9_./])/(?:home|Users)/)[^/\\\x00-\x1f]{1,128}[/\\]")


def contains_profile(data):
    return bool(
        PROFILE.search(data)
        or PROFILE.search(data[::2])
        or PROFILE.search(data[1::2])
    )


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Expected a Windows installer path")
    if contains_profile(Path(sys.argv[1]).read_bytes()):
        raise SystemExit("Installer contains a user profile path. Build with CARGO_HOME outside the profile.")
