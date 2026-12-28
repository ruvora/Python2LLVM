from gcd.gcd import gcd

def calculate(a: int, b: int) -> tuple[int, int, int]:
    return (a, b, gcd(a, b))
