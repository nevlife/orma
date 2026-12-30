"""`orma guide`, and `orma path --record` without the daemon."""

import json
import pathlib

import pytest
from orma_cli.cli import main

DOCS = pathlib.Path(__file__).resolve().parents[3] / "docs"


def test_the_guide_is_the_document(capsys):
    assert main(["guide"]) == 0
    assert capsys.readouterr().out == (DOCS / "diagnosis.md").read_text()


def test_help_names_the_guide(capsys):
    with pytest.raises(SystemExit):
        main(["--help"])
    assert "orma guide" in capsys.readouterr().out


@pytest.fixture
def recording(tmp_path):
    def topic(name, publisher, *subscribers):
        return {"id": f"topic:ros:{name}", "name": name, "publishers": [publisher],
                "subscribers": list(subscribers)}  # fmt: skip

    flow = {"node": "n:det", "input": "topic:ros:/img", "output": "topic:ros:/obj",
            "kind": "sync", "ambiguous": 0, "count": 7}  # fmt: skip
    snap = {
        "nodes": [{"id": f"n:{n}", "fqn": f"/{n}"} for n in ("cam", "det", "ctl")],
        "topics": [
            topic("/img", "n:cam", "n:det"),
            topic("/obj", "n:det", "n:ctl"),
            topic("/cmd", "n:ctl"),
            topic("/rosout", "n:cam", "n:ctl"),
        ],
        "flows": [flow],
        **{k: [] for k in ("callbacks", "processes", "threads", "executors", "subscriptions")},
    }
    (tmp_path / "meta.json").write_text("{}")
    (tmp_path / "windows.jsonl").write_text((json.dumps({"snap": snap}) + "\n") * 2)
    return str(tmp_path)


def test_a_recording_gives_its_chains_and_where_they_may_go_on(recording, capsys):
    assert main(["path", "--record", recording]) == 0
    out = capsys.readouterr().out
    assert out.startswith("1. /img,/obj\n   /cam -> /det, 14 messages\n")
    assert "/ctl takes /obj and publishes /cmd: no link was measured" in out
    assert main(["path", "--record", recording, "--json"]) == 0
    body = json.loads(capsys.readouterr().out)
    assert (body["complete"], body["chains"][0]["topics"]) == (True, ["/img", "/obj"])


def test_a_recording_gives_the_ways_between_two_nodes(recording, capsys):
    assert main(["path", "--record", recording, "/cam", "/ctl"]) == 0
    assert capsys.readouterr().out == "1. /img,/obj\n   /cam -> /det -> /ctl\n"
    assert main(["path", "--record", recording, "/cam"]) == 1
    assert main(["path"]) == 1
    assert "--record" in capsys.readouterr().err
