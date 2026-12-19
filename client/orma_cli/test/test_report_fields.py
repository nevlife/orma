"""Every field of a window is in the report's summary, a label, or on the list of what the report
leaves out with a reason; fields.json is the protocol's schema. ORMA_BLESS=1 rewrites it."""

import json
import os
from pathlib import Path

from orma_cli import report_detail

ORMA = Path(__file__).resolve().parents[3]
SCHEMA = ORMA / "common" / "orma_proto" / "schema" / "v1.json"
FIELDS = Path(report_detail.__file__).with_name("fields.json")


def test_fields_json_is_the_schema():
    fields = report_detail.schema_fields(json.loads(SCHEMA.read_text()))
    text = json.dumps(fields, indent=1, sort_keys=True) + "\n"
    if os.environ.get("ORMA_BLESS"):
        FIELDS.write_text(text)
    assert FIELDS.read_text() == text, "run with ORMA_BLESS=1 after a protocol change"


def example(schema, name="Window"):
    """A value of `name` with every field set, lists with one item and maps with one key."""
    defs = schema["$defs"]

    def value(v):
        alts = [a for a in v.get("anyOf", [v]) if a.get("type") != "null"]
        v = alts[0]
        if "$ref" in v:
            d = defs[v["$ref"].split("/")[-1]]
            if "properties" in d:
                return {k: value(p) for k, p in d["properties"].items()}
            return value(d)
        if "enum" in v:
            return v["enum"][0]
        if "oneOf" in v:
            return value(v["oneOf"][0])
        types = v.get("type")
        types = [t for t in (types if isinstance(types, list) else [types]) if t != "null"]
        t = types[0] if types else None
        if t == "array":
            return [value(v["items"])]
        if t == "object":
            return {"key": value(v["additionalProperties"])}
        return {"integer": 3, "number": 1.5, "boolean": True, "string": "s"}.get(t, "s")

    return {k: value(p) for k, p in defs[name]["properties"].items()}


def test_every_window_field_is_read_or_left_out_with_a_reason():
    schema = json.loads(SCHEMA.read_text())
    w = example(schema)
    details = report_detail.Details()
    details.add(w)
    fields = set(report_detail.FIELDS)
    unread = fields - details.seen - report_detail.LABELS - set(report_detail.NOT_IN_REPORT)
    assert not unread, f"fields neither in the report nor left out with a reason: {sorted(unread)}"
    stale = (report_detail.LABELS | set(report_detail.NOT_IN_REPORT)) - fields
    assert not stale, f"listed fields the window does not have: {sorted(stale)}"
    page = details.page({"options": {}, "proto": [1, 20]})
    assert all(not s["missing"] for s in page), [s["missing"] for s in page if s["missing"]]


def test_a_field_without_a_value_says_why():
    d = report_detail.Details()
    meta = {"options": {"bandwidth": False, "loss": True}, "proto": [1, 19]}
    assert d.why_missing("topics.bw_bps", meta) == "option --bandwidth was off"
    assert d.why_missing("callbacks.cuda.calls", meta) == "option --gpu was off"
    assert "1.20" in d.why_missing("other_processes.rest_count", meta)
    assert "does not say" in d.why_missing("subscriptions.seq_lost", {**meta, "proto": [1, 20]})
    d.missing[("dds_serialized_size", "not uprobes")] = {7}
    assert d.why_missing("topics.bw_bps", {"options": {"bandwidth": True}}).startswith("point")


def test_a_loss_the_dds_or_the_method_cannot_count_says_which_point():
    """Cyclone DDS 11 hides its defragmenter; uprobes cannot read Cyclone's writer numbers."""
    meta = {"options": {"loss": True}, "proto": [1, 21]}
    d = report_detail.Details()
    d.missing[("cyclone_writer_seq", "uprobe cannot")] = {7}
    assert d.why_missing("subscriptions.seq_lost", meta).startswith("point cyclone_writer_seq")
    d = report_detail.Details()
    d.missing[("dds_sample", "the loaded library does not have it")] = {7}
    assert d.why_missing("subscriptions.transport_lost", meta).startswith("point dds_sample")


def test_a_long_recording_keeps_a_bounded_sample_and_exact_mean_and_max():
    a = report_detail.Acc()
    for i in range(10_000):
        a.add(i)
    windows, mean, p50, p99, top = a.summary()
    assert (windows, mean, top) == (10_000, 4999.5, 9999)
    assert len(a.sample) <= report_detail.SAMPLE
    assert abs(p50 - 5000) < 50 and abs(p99 - 9900) < 100
