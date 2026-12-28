"""Explicit user import-cache override to observe the compiler's intrinsic hook.

This is not a replacement typing implementation. The caller deliberately sets
sys.modules['typing'] to this module in both CPython and the native test.
"""
events = []
parameters = []
class ExplicitUserBase:
    pass
def _GenericAlias(origin, args):
    events.append('generic-base')
    parameters.append(args)
    return ExplicitUserBase
