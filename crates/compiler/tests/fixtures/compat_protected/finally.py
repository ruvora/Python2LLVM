def return_value():
    try:
        return [1, 2]
    finally:
        print('return-clean')

def replace_error():
    try:
        raise ValueError('discarded')
    finally:
        return 7

def replace_return():
    try:
        return 1
    finally:
        return 2

print(return_value(), replace_error(), replace_return())
index = 0
while index < 2:
    index = index + 1
    try:
        break
    finally:
        print('continue-over-break', index)
        continue
else:
    print('natural', index)

while True:
    try:
        print('before-break')
        break
    finally:
        print('break-clean')
else:
    print('unexpected')
print('done')
