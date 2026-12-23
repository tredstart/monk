# Why yet another language?
Well, first of all, it was my dream to create one. I was working
on the memory model for quite some time, this is simply my attempt
to experiment with syntax and figure out what I like, what I don't like
and essentially whether the model is sustainable.

# What memory model?

If you look around at languages, most common ones give you two options:
1. Manual memory management
2. Full-auto memory management

Nothing really in between, at least nothing I could find and deem usable. 
And no, RAII is not really semi automatic by my standards. It's full auto
with a silly amount of dancing around the compiler. 

## BAMM
My idea is really simple. You force one primitive, something like arena.
Then you let the programmer choose in which arena you want to allocate. 
Arenas close and bulk remove all the memory you have allocated. Sprinkle 
that with forcing stack logic for arenas and a bunch of rules for the compiler
what to allow and what not. Simple and visually trackable lifetimes. 
Of course there is much more to that and yes it does create a multitude 
of other limitations like RAII has been doing all this time. And yet, 
for me, it seems semi automatic. More like BOLT ACTION even. You allocate
manually, you release everything in one go and you choose when and how to 
do so.
