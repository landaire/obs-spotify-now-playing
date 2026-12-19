"""Regenerates crates/obs-sys/src/bindings/<triple>.rs in the source tree.

Usage: update_bindings.py OBS_SOURCE TARGET_TRIPLE GENERATOR...

`buck2 run //crates/obs-sys-generate:update` passes the fetched OBS Studio
source and the generator. The output path is resolved from the location of
this script, so the command works from any working directory.
"""

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    if len(sys.argv) < 4:
        raise SystemExit(__doc__.strip())
    obs_source, triple, *generator = sys.argv[1:]
    output = ROOT / "crates" / "obs-sys" / "src" / "bindings" / (triple.replace("-", "_") + ".rs")
    command = [
        *generator,
        "--obs-source",
        str(Path(obs_source).resolve()),
        "--target",
        triple,
        "--output",
        str(output),
    ]
    return subprocess.run(command, check=False).returncode


if __name__ == "__main__":
    sys.exit(main())
