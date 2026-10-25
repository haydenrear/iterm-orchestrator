"""The accepted baseline carries a model, its cfg and the manifest.

This test fails while the minimum is absent. The optional layer (External view,
adapters, providers, bindings) is added by `scaffold project --full` and is not
checked here. A single module was once treated as invalid; it is not, so the project would
have no validation of its public surface.
"""

from pathlib import Path

import pytest


SPEC_ROOT = Path(__file__).resolve().parents[1]

REQUIRED_BASELINE_FILES = [
    "Core.tla",
    "Internal.tla",
    "Internal.cfg",
    "spec_manifest.yaml",
]


@pytest.mark.parametrize("name", REQUIRED_BASELINE_FILES)
def test_baseline_file_exists(name: str) -> None:
    assert (SPEC_ROOT / name).exists(), (
        f"{name} is missing from the accepted program model. "
        "See references/testgraph_adapters.md and "
        "examples/distributed_history/specs/program_model/."
    )


OPTIONAL_LAYER = (SPEC_ROOT / "External.tla").exists()


@pytest.mark.skipif(not OPTIONAL_LAYER, reason="optional layer (scaffold project --full) not added")
def test_external_view_is_modeled() -> None:
    external = (SPEC_ROOT / "External.tla").read_text(encoding="utf-8")
    assert "EXTENDS Internal" in external, (
        "External.tla must project the internal semantics, not redefine them."
    )


@pytest.mark.skipif(not OPTIONAL_LAYER, reason="optional layer (scaffold project --full) not added")
def test_testgraph_bindings_cover_external_actions() -> None:
    bindings = (SPEC_ROOT / "testgraph_bindings.yml").read_text(encoding="utf-8")
    for hook in ("adapter:", "projector:", "expected_projection:", "assertion:"):
        assert hook in bindings, f"testgraph_bindings.yml is missing {hook}"
