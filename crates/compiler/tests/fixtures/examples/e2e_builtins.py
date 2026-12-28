values: list[int] = list(range(1, 5))
print(values, len(values), sum(values), min(values), max(values))
print(min(3, 1, 2), max(3, 1, 2))
print(len((4, 2, 8)), min((4, 2, 8)), max((4, 2, 8)), sum((4, 2, 8)))

text: str = "  Hello 한  "
print(text.strip(), text.upper(), text.lower(), sep="|")
print(text.startswith("  He"), text.endswith("  "))
print(text.split())

unique: set[int] = set([2, 1, 2])
print(len(unique))
unique.add(3)
unique.discard(1)
print(len(unique), sum(unique))

mapping: dict[str, int] = dict()
mapping["ready"] = 7
print(mapping.get("missing"), mapping.get("missing", 9), mapping.get("ready"))

empty: list[int] = []
print(int(), float(), str(), bool())
print(int("12"), int(-3.8), float("2.5"), float(True), str(None), bool(empty), abs(True))

mixed: list[int | str] = list((1, "a"))
print(mixed)
