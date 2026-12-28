class SubInt(int):
    pass


print((0).bit_length(), (-1).bit_length(), (-129).bit_length())
print(True.bit_length(), False.bit_length(), SubInt(-128).bit_length())
print(((1 << 259) + 1).bit_length(), int.bit_length(-(1 << 330)))
print((23).as_integer_ratio(), (-17).real)
