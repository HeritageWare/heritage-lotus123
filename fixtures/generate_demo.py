"""Generate the independently authored Lotus WK1 demonstration worksheet."""

from pathlib import Path
from struct import pack


def record(tag, data):
    return pack("<HH", tag, len(data)) + data


records = [
    record(0x0000, pack("<H", 0x0406)),
    record(0x0006, pack("<HHHH", 0, 0, 2, 1)),
    record(0x000D, pack("<BHHh", 0x00, 0, 0, -42)),
    record(0x000F, pack("<BHH", 0x75, 1, 1) + b"'CAFE\x82\0"),
    record(0x000E, pack("<BHHd", 0x02, 2, 0, -12.375)),
    record(0x0001, b""),
]

Path(__file__).with_name("demo.wk1").write_bytes(b"".join(records))
