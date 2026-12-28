import original_datetime as d
print(d.MINYEAR, d.MAXYEAR, d.UTC)
print(d.date(2024, 2, 29).isoformat())
print(d.date.min.isoformat(), d.date.max.isoformat())
value = d.timedelta(days=1, seconds=2, microseconds=3)
print(value.days, value.seconds, value.microseconds)
print(d.timedelta(microseconds=1.5).microseconds)
print(d.timedelta(microseconds=2.5).microseconds)
print(d.timedelta(seconds=-1).days, d.timedelta(seconds=-1).seconds)
