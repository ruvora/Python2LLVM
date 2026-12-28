from app.calculate import calculate

a: int
b: int
for a in range(-12, 13):
    for b in range(-12, 13):
        print(calculate(a, b))
