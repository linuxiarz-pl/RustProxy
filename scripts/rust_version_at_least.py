#!/usr/bin/env python3
"""Exit 0 when Rust version argv[1] >= argv[2] (MAJOR.MINOR[.PATCH]); 1 when older; 2 when invalid."""
import sys


def parse(value: str) -> tuple[int, int, int]:
    parts = value.strip().split(".")
    if len(parts) not in (2, 3) or not all(part.isdecimal() for part in parts):
        raise ValueError(value)
    numbers = [int(part) for part in parts] + [0] * (3 - len(parts))
    return numbers[0], numbers[1], numbers[2]


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print("usage: rust_version_at_least.py INSTALLED REQUIRED", file=sys.stderr)
        return 2
    try:
        return 0 if parse(argv[1]) >= parse(argv[2]) else 1
    except ValueError as error:
        print(f"invalid Rust version: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
