class Request:
    def __init__(self, method):
        self.method = method


def is_get(request):
    return request.method == "GET"


def strip_name(value: str) -> str:
    return value.strip()


print(is_get(Request("GET")), is_get(Request("POST")))
print(strip_name("\x1c\u2003한글\u00a0"))
print("\x1f한글 ".lstrip() + "|" + " 한글\x1f".rstrip())
print("한글".startswith("한"), "한글".endswith("글"), "한글".endswith("한"))
print(" 한글 ".strip(" "), "첫째둘째".startswith(("셋째", "첫째")))


class ComparisonResult:
    def __bool__(self):
        print("truth tested")
        return True


comparison_result = ComparisonResult()


class Overridden(str):
    def strip(self):
        return "overridden strip"

    def startswith(self, prefix):
        return "overridden prefix " + prefix

    def endswith(self, suffix):
        return "overridden suffix " + suffix

    def __eq__(self, other):
        print("equality", other)
        return comparison_result

    def __ne__(self, other):
        print("inequality", other)
        return comparison_result


def receiver(value):
    print("receiver evaluated")
    return value


value = Overridden("GET")
print(strip_name(receiver(value)), receiver(value).startswith("GE"), value.endswith("ET"))
print(is_get(Request(value)) is comparison_result)
print((value != "GET") is comparison_result)
if receiver(value) == "GET":
    print("truthy branch")


class Missing:
    def __getattr__(self, name):
        print("attribute lookup", name)
        raise ValueError("lookup failed")


try:
    receiver(Missing()).strip()
except ValueError as error:
    print(error)
