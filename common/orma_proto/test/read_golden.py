#!/usr/bin/env python3
"""Reads orma_proto's golden files the way a Python client would and prints what it read.

    read_golden.py ORMA_PROTO_DIR

Each JSON golden must pass schema/v1.json; it is printed as sorted compact JSON after its path.
golden/frames/hello.bin is a JSON frame; golden/frames/events.bin an event batch, printed one
positioned record per line. tests/golden.rs compares this output with what Rust reads.
"""

import json
import os
import struct
import sys

import jsonschema

DIRS = [
    ("client", "ClientRequest"),
    ("server", "ServerMessage"),
    ("ormad_request", "OrmadRequest"),
    ("ormad", "OrmadMessage"),
    ("window_line", "WindowLine"),
    ("meta", "RecordMeta"),
]
MAX_LENGTH = 16 << 20
# Draft 2020-12 keywords that draft 7 would pass over without a word.
NEWER = {
    "prefixItems",
    "unevaluatedProperties",
    "unevaluatedItems",
    "dependentRequired",
    "dependentSchemas",
    "$dynamicRef",
    "$dynamicAnchor",
    "$anchor",
    "minContains",
    "maxContains",
}


def draft7(schema):
    """`schema` for jsonschema 3.2 (Ubuntu 22.04), which has no 2020-12 validator. Draft 7 ignores
    the keywords next to a `$ref`, so they move into an allOf with it."""
    if isinstance(schema, list):
        return [draft7(v) for v in schema]
    if not isinstance(schema, dict):
        return schema
    if NEWER & schema.keys():
        raise ValueError(f"draft 7 cannot check {sorted(NEWER & schema.keys())}")
    out = {k: draft7(v) for k, v in schema.items()}
    if "$ref" in out and len(out) > 1:
        out = {"allOf": [{"$ref": out.pop("$ref")}, out]}
    return out


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def frame(data):
    length, kind = struct.unpack_from("<IB", data)
    if not 1 <= length <= MAX_LENGTH or kind not in (1, 2) or len(data) != 4 + length:
        raise ValueError(f"bad frame: length {length} kind {kind} size {len(data)}")
    return kind, data[5:]


def records(batch):
    at = 0
    while at < len(batch):
        pid, tid, event, size, flags, t = struct.unpack_from("<IIHHIQ", batch, at)
        if size < 16 or size % 8 or at + 8 + size > len(batch):
            raise ValueError(f"bad record at {at}")
        body = batch[at + 24 : at + 8 + size].hex()
        yield f"{pid} {tid} {event} {size} {flags} {t} {body}"
        at += 8 + size


def main(root):
    with open(os.path.join(root, "schema", "v1.json")) as f:
        schema = json.load(f)
    if hasattr(jsonschema, "Draft202012Validator"):
        validator_type = jsonschema.Draft202012Validator
    else:
        schema, validator_type = draft7(schema), jsonschema.Draft7Validator
    for sub, name in DIRS:
        validator = validator_type(dict(schema, **{"$ref": f"#/$defs/{name}"}))
        for file in sorted(os.listdir(os.path.join(root, "golden", sub))):
            with open(os.path.join(root, "golden", sub, file)) as f:
                value = json.load(f)
            validator.validate(value)
            print(f"{sub}/{file}\t{canonical(value)}")
    with open(os.path.join(root, "golden", "frames", "hello.bin"), "rb") as f:
        kind, payload = frame(f.read())
    assert kind == 1
    print(f"frames/hello.bin\t{canonical(json.loads(payload))}")
    with open(os.path.join(root, "golden", "frames", "events.bin"), "rb") as f:
        kind, payload = frame(f.read())
    assert kind == 2
    for line in records(payload):
        print(line)


if __name__ == "__main__":
    main(sys.argv[1])
