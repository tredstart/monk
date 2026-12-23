type (something t) =
  value t
end


--@ (t type) (v t)
new-something t v =
  (new (something t) v)
end
