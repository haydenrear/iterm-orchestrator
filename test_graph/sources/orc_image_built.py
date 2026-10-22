# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Testbed: build the orc container image from this checkout (Linux, fake iTerm backend)."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import orc_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = NodeSpec("orc.image.built").kind("testbed").tags("orc", "docker").timeout("900s").side_effects("fs:tmp")


@node(SPEC)
def main(ctx):
    out = t.sh("docker", "build", "-q", "-t", t.IMAGE, str(t.REPO_ROOT), timeout=900)
    digest = out.stdout.strip().splitlines()[-1]
    return t.finish(NodeResult, SPEC.id, {"image_built": digest.startswith("sha256:")}, image=t.IMAGE, digest=digest)


if __name__ == "__main__":
    main()
