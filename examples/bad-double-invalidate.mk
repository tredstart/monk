main =
  x := (new []u8 "Alpha")
  (invalidate x)
  (invalidate x)
  (puts (new []u8 "survived"))
end
