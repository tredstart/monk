// Arena lifetime error in a linked-list node chain.
// A node created in `scratch` is stored into a node in `main`; after the
// region ends the list still points at the dead scratch node.

type node =
  value i32
  next (option node)
end

--@ i32
broken-list =
  mut head := (new node)
  head.value = 1
  region scratch
    mut n := (new node)
    n.value = 99
    head.next = n
  end
  match head.next
  .none
    0
  .some n
    n.value
  end
end

main =
  (puts (new []u8 "traverse:"))
  (puts (new []u8 "entered"))
  x := (broken-list)
  (puts (new []u8 "returned"))
end
