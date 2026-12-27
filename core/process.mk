// process helpers.

--@ i32 void
extern c-exit code = "exit"

--@ i32 void
exit code =
  (c-exit code)
end
