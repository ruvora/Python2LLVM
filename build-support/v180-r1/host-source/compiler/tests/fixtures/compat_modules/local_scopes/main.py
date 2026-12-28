import dependency
def lookup():
    import dependency as local
    from dependency import value as named
    return local.value + named
class Uses:
    import dependency as member
    from dependency import value as constant
    def calculate(self):
        import dependency
        return dependency.value
print(lookup(), Uses.member is dependency, Uses.constant, Uses().calculate(), dependency.__doc__)
