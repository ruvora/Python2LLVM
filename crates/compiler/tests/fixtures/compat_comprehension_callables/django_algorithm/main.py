# Exact original Django migrations.state.rename_field set-comprehension.
# Nonempty native execution also requires tuple recursive hashing, a separate gate.
def renamed(old_name,new_name,options,option):
    options[option] = {
        tuple(new_name if n == old_name else n for n in together)
        for together in options[option]
    }
    return options[option]
print(renamed('old','new',{'unique_together':[('old','keep'),('keep','old')]},'unique_together')=={('new','keep'),('keep','new')})
