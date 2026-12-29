"""Regenerate the collector's Big5 table with uv run scripts/generate_big5.py."""

import argparse
import sys
from pathlib import Path

TABLE = Path(__file__).resolve().parents[1] / "crates/karva_collector/src/big5.bin"


def generate() -> bytes:
    """Pack CPython's Big5 rows as little-endian offsets and BMP code points."""
    if sys.implementation.name != "cpython":
        raise RuntimeError("Use CPython to generate the Big5 table")

    offsets = bytearray()
    values = bytearray()
    trails = [*range(0x40, 0x7F), *range(0xA1, 0xFF)]
    for lead in range(0x80, 0x100):
        offsets.extend((len(values) // 2).to_bytes(2, "little"))
        row = []
        for trail in range(0x100):
            try:
                text = bytes((lead, trail)).decode("big5")
            except UnicodeDecodeError:
                continue
            row.append(trail)
            values.extend(ord(text).to_bytes(2, "little"))
        if row != trails[: len(row)]:
            raise ValueError(f"Non-contiguous Big5 row {lead:#x}")
    offsets.extend((len(values) // 2).to_bytes(2, "little"))
    return bytes(offsets + values)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Compare with CPython")
    table = generate()
    if parser.parse_args().check:
        if TABLE.read_bytes() != table:
            sys.exit(f"{TABLE} differs from CPython's Big5 codec")
    else:
        TABLE.write_bytes(table)
