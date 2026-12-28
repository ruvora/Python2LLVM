import importlib

print('entry')
first = importlib.import_module('articles.migrations.0001_initial')
second = importlib.import_module('.0002_seed_article', 'articles.migrations')
top = importlib.import_module('123')
print(first.value, second.value, top.value)
print(first.__name__, first.__package__)
print(second.__name__, second.__package__)
print(first.label.__module__, first.label())
print(first is importlib.import_module('articles.migrations.0001_initial'))
print(first is getattr(importlib.import_module('articles.migrations'), '0001_initial'))
print('numeric-modules-ok')
