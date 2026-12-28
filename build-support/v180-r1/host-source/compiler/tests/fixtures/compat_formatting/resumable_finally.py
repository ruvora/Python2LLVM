def drain(label, generator):
    while True:
        try:
            print(label, next(generator))
        except StopIteration as stopped:
            print(label, 'return', stopped.value)
            break

def normal():
    try:
        yield 'body'
    finally:
        yield 'cleanup'
    yield 'after'

def pending_return():
    try:
        yield 'body'
        return 'kept'
    finally:
        yield 'cleanup'

def nested_cleanup():
    try:
        return 'outer return'
    finally:
        try:
            yield 'inner body'
        finally:
            yield 'inner cleanup'
        yield 'outer cleanup'

def inner_break_preserves_outer_return():
    try:
        return 'outer kept'
    finally:
        for item in [1]:
            try:
                raise ValueError('discard inner error')
            finally:
                break
        yield 'after inner break'

def inner_continue_preserves_outer_return():
    try:
        return 'outer kept'
    finally:
        for item in [1, 2]:
            try:
                raise ValueError(item)
            finally:
                continue
        yield 'after inner continue'

def replace_return():
    try:
        yield 'body'
        return 'old'
    finally:
        yield 'cleanup'
        return 'new'

def break_after_cleanup():
    for item in [1, 2]:
        try:
            yield item
            break
        finally:
            yield -item
    else:
        yield 'must not run'
    yield 'after break'

def continue_after_cleanup():
    for item in [1, 2]:
        try:
            yield item
            continue
        finally:
            yield -item
    else:
        yield 'loop else'

for label, factory in (
    ('normal', normal), ('return', pending_return), ('nested', nested_cleanup),
    ('inner break', inner_break_preserves_outer_return),
    ('inner continue', inner_continue_preserves_outer_return),
    ('replace', replace_return), ('break', break_after_cleanup),
    ('continue', continue_after_cleanup),
):
    drain(label, factory())

def suspended_inner_break():
    try:
        return 'outer return survives'
    finally:
        for item in [1]:
            try:
                raise ValueError('inner error')
            finally:
                yield 'inner cleanup suspended'
                break
        yield 'outer cleanup finishes'

drain('suspended inner break', suspended_inner_break())
