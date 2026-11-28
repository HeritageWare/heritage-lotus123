"""Generate the independently authored Lotus WK1 demonstration worksheet."""

from pathlib import Path
from struct import pack


def record(tag, data):
    return pack("<HH", tag, len(data)) + data


def formula(column, cached_bits, tokens):
    tokens = bytes.fromhex(tokens)
    return record(0x0010, pack("<BHHQH", 0x02, column, 0, cached_bits, len(tokens)) + tokens)

records = [
    record(0x0000, pack("<H", 0x0406)),
    record(0x0006, pack("<HHHH", 0, 0, 5, 1)),
    record(0x000D, pack("<BHHh", 0x00, 0, 0, -42)),
    record(0x000F, pack("<BHH", 0x75, 1, 1) + b"'CAFE\x82\0"),
    record(0x000E, pack("<BHHd", 0x02, 2, 0, -12.375)),
    formula(3, 0x3FF8000000000000, "05 06 00 05 04 00 0C 03"),  # 6/4
    formula(4, 0x7FF0000000000000, "05 01 00 05 00 00 0C 03"),  # 1/0
    formula(5, 0xFFF0000000000000, "1F 03"),  # @NA
    record(0x0001, b""),
]

Path(__file__).with_name("demo.wk1").write_bytes(b"".join(records))
