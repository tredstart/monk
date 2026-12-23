// simple cat: copy files to standard output, or standard input when no file
// is given.
//
//   ./build/cat file...
//   ./build/cat < some-file

args = import "core/args"
fs = import "core/fs"

main =
  argv := args.argv
  if (= (len argv) 1)
    match (fs.read-stdin)
    .ok bytes
      (fs.write-stdout bytes)
      0
    .err _
      (fs.write-stderr "cat: cannot read input\n")
      0
    end
  else
    mut i := 1
    while (< i (len argv))
      match (fs.read-file argv[i])
      .ok bytes
        (fs.write-stdout bytes)
        0
      .err _
        (fs.write-stderr "cat: cannot open file\n")
        0
      end
      i = (+ i 1)
    end
    0
  end
end
