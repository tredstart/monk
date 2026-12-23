# Monk

A simple language with semi-automatic memory management model.
> **Disclaimer**: this is an experiment for the deeper work I've been 
doing for memory management. The compiler code is llm generated but I made 
sure it follows (at least most) of the ideas I have been working on. This is 
not a finished product.

If you would like to learn more why I am doing this, please, read [this](reasoning.md).

The goal of this particular excercise was to make a langauge that as easy to write as
Lua sprinkled with occasional type and memory safety.

# Hello there

```monk
general-kenobi = true

main =
  if general-kenobi
    (puts "Hello there!")
  else
    (puts "General Kenobi!")
  end
end
```

All of the (available) language features are located in the [tour](/examples/tour.mk).

# Future works
- [ ] Compaction mechanism and compiler setting
- [X] FFI and arena pinning
- [ ] Concurrency
- [ ] More types
- [ ] Standard lib
- [ ] Macros

* Only first two should come in this particular order since they're related
