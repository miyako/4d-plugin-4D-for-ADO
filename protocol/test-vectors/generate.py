#!/usr/bin/env python3
"""Generate the DBGateway protocol v1 test vectors.

This encoder is written independently of the Rust implementation, from
protocol/specification.md only. crates/dbgw-protocol/tests/vectors.rs checks
that the Rust codec decodes every valid vector to the same JSON and blobs,
re-encodes it to the same bytes, and rejects every invalid vector.

Run from the repository root:  python3 protocol/test-vectors/generate.py
"""
import json
import pathlib
import struct

OUT = pathlib.Path(__file__).resolve().parent / "v1"
JSON, BLOB, MORE = 1, 2, 1


def header(kind, flags, aux, rid, length, magic=b"DG", major=1, reserved=0):
    return magic + struct.pack(">BBBBHII", major, kind, flags, reserved, aux, rid, length)


def message(rid, obj, blobs=(), chunk=1 << 20):
    payload = json.dumps(obj, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    out = header(JSON, 0, len(blobs), rid, len(payload)) + payload
    for b in blobs:
        if not b:
            out += header(BLOB, 0, 0, rid, 0)
            continue
        for i in range(0, len(b), chunk):
            part = b[i:i + chunk]
            last = i + chunk >= len(b)
            out += header(BLOB, 0 if last else MORE, 0, rid, len(part)) + part
    return payload, out


def valid(name, description, rid, obj, kind, blobs=(), chunk=1 << 20):
    payload, wire = message(rid, obj, blobs, chunk)
    write(name, {
        "description": description,
        "valid": True,
        "type": kind,  # "request" or "response": which schema the JSON must satisfy
        "request_id": rid,
        "json": obj,
        "json_utf8_hex": payload.hex(),
        "blobs_hex": [b.hex() for b in blobs],
        "chunk_size": chunk,
        "wire_hex": wire.hex(),
    })


def invalid(name, description, wire):
    write(name, {"description": description, "valid": False, "wire_hex": wire.hex()})


def write(name, data):
    (OUT / f"{name}.json").write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.json"):
        old.unlink()

    valid("01-ping", "Smallest request: ping, request id 1.", 1, {"op": "ping"}, "request")
    valid("02-hello", "Client handshake.", 1,
          {"op": "hello", "args": {"client": "dbgw-client/0.1.0", "major": 1, "minor": 0, "inline_max": 1048576}},
          "request")
    valid("03-hello-result", "Gateway handshake reply.", 1,
          {"ok": True, "result": {"server": "dbgateway/0.1.0", "major": 1, "minor": 0,
                                  "session": "6b1f0c2e9d3a4b57", "cancel_key": "f3a9c1d2e4b5a6978877665544332211",
                                  "auth_required": True, "auth_methods": ["token"]}},
          "response")
    valid("04-query-unicode-param", "Query with a Unicode text parameter (BMP, supplementary plane, combining mark).", 7,
          {"op": "query", "args": {"conn": 3, "sql": "SELECT * FROM \"表\" WHERE name = %1",
                                   "params": [{"tag": 1, "kind": "text", "value": {"text": "日本語 😀 é"}}]}},
          "request")
    blob = bytes(range(256)) + b"\x00\x00"
    valid("05-exec-blob-chunked", "Exec with a 258-byte blob parameter written in 100-byte chunks (MORE flag on all but the last).", 8,
          {"op": "exec", "args": {"conn": 3, "sql": "INSERT INTO t (b) VALUES (%1)",
                                  "params": [{"tag": 1, "kind": "blob", "value": {"binary": 0}}]}},
          "request", [blob], chunk=100)
    valid("06-fetch-result-all-kinds", "Fetch reply with every value kind; two attached blobs, the second empty.", 9,
          {"ok": True, "result": {"done": False, "rows": [[
              "null", {"bool": True}, {"int": -9007199254740993}, {"decimal": "12345678901234567890.0100"},
              {"float": 2.5}, {"float": "NaN"}, {"float": "-Infinity"}, {"text": "O'Brien"},
              {"date": [2024, 2, 29]}, {"time": [23, 59, 58, 123456789]},
              {"timestamp": [1999, 12, 31, 23, 59, 59, 0]}, {"binary": 0}, {"binary": 1},
              {"deferred": {"len": 5000000, "binary": False}}]]}},
          "response", [b"\x89PNG\r\n\x1a\n", b""])
    valid("07-error", "Error reply from a backend.", 10,
          {"ok": False, "error": {"code": 1019, "category": "backend", "message": "relation \"nope\" does not exist",
                                  "backend": "odbc", "sqlstate": "42P01", "native_code": 7, "operation": "query",
                                  "retryable": False}},
          "response")
    valid("08-cancel", "Cancel request sent on a separate connection.", 1,
          {"op": "cancel", "args": {"session": "6b1f0c2e9d3a4b57", "key": "f3a9c1d2e4b5a6978877665544332211"}},
          "request")

    ping = message(1, {"op": "ping"})[1]
    invalid("90-bad-magic", "Magic is not 'DG'.", b"XG" + ping[2:])
    invalid("91-major-2", "Unsupported major version.", ping[:2] + b"\x02" + ping[3:])
    invalid("92-unknown-kind", "Frame kind 3.", ping[:3] + b"\x03" + ping[4:])
    invalid("93-reserved-set", "Reserved byte is not zero.", ping[:5] + b"\x01" + ping[6:])
    invalid("94-blob-first", "Message starts with a blob chunk.", header(BLOB, 0, 0, 1, 1) + b"x")
    invalid("95-truncated-payload", "Payload shorter than the header's length.", ping[:-3])
    invalid("96-truncated-header", "Only part of a header.", ping[:9])
    m = message(4, {"op": "ping"}, [b"abc"])[1]
    invalid("97-blob-wrong-request-id", "Blob chunk carries another request id.", m[:16 + 13] + header(BLOB, 0, 0, 5, 3) + b"abc")
    invalid("98-missing-blob", "Header announces one blob; stream ends after the JSON frame.", m[:16 + 13])
    invalid("99-more-on-json", "MORE flag on a JSON frame.", ping[:4] + b"\x01" + ping[5:])


if __name__ == "__main__":
    main()
