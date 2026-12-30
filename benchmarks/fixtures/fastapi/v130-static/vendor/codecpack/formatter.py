import base64 as standard
from base64 import b64encode as encode
from weightcore import adjust

def score(value: int) -> int:
    return adjust(value) + len(encode(b"ABC"))

def encoded(data: bytes) -> bytes:
    return encode(data)

def matches_encoding(case: int) -> bool:
    if case == 0:
        return encode(b"") == b""
    if case == 1:
        return encode(b"x") == b"eA=="
    if case == 2:
        return standard.b64encode(b"\x00\xff") == b"AP8="
    if case == 3:
        return standard.b64encode(b"\xfb\xf0\x10") == b"+/AQ"
    if case == 4:
        return standard.b64encode(encoded(b"ABC")) == b"UVVKRA=="
    return encode(b"ABCDEFghi") == b"QUJDREVGZ2hp"
