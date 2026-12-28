"""User-chosen cached module used only to observe the intrinsic import hook."""
class ExplicitUserBase:
    pass
def _GenericAlias(origin, args):
    return ExplicitUserBase
