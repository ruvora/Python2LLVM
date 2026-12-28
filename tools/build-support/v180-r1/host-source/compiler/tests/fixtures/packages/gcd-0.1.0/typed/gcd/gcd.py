# -*- coding: utf-8 -*-

"""Main module."""


def gcd(a: int, b: int) -> int:
    while a != 0:
        a, b = b % a, a
    return b
