// Visual profiler for Monk programs.
//
// CPU mode runs the command under Valgrind Callgrind and renders a flamegraph
// plus self/inclusive instruction tables. Memory mode runs a binary built with
// `monk --profile` and renders BAMM allocation-site live/peak/total/waste data.
// CPU and memory are both instruction/allocation counts, not wall-clock time.

bytes = import "core/bytes"
fs = import "core/fs"
path = import "core/path"
parse = import "core/parse"
env = import "core/env"
args = import "core/args"
process = import "core/process"

--@ ptr i32
extern c-system command = "system"

--@ i32
extern c-getpid = "getpid"

usage-text = "usage: monk-profile {cpu|mem|all} [-o report.html] -- command [args...]\n\n  cpu   run under Valgrind Callgrind (works on any binary)\n  mem   run with BAMM_PROFILE_OUT (binary must be built with `monk --profile`)\n  all   run once under Callgrind with memory profiling enabled\n"

buf-block-size = 4096

// Output is staged in 4 KiB blocks owned by the buffer's storage region.
// That keeps emission O(bytes) without per-byte runtime appends and lets
// scratch regions close while the output remains alive.
type (owning buf) =
  chunks [..][]u8
  block []u8
  used u64
end

--@ buf
buf-new =
  mut b := (new buf)
  using b
    b.chunks = (new [..][]u8 0)
    b.block = (new []u8 buf-block-size)
  end
  b.used = 0
  b
end

--@ buf void
buf-flush b =
  if (> b.used 0)
    using b
      (append b.chunks b.block[0:b.used])
      b.block = (new []u8 buf-block-size)
    end
    b.used = 0
  end
end

--@ buf []u8 void
emit b chunk =
  mut i := 0
  n := (len chunk)
  while (< i n)
    if (>= b.used buf-block-size)
      (buf-flush b)
    end
    take := (min (- buf-block-size b.used) (- n i))
    mut j := 0
    while (< j take)
      b.block[(+ b.used j)] = chunk[(+ i j)]
      j = (+ j 1)
    end
    b.used = (+ b.used take)
    i = (+ i take)
  end
end

--@ buf u8 void
emit-byte b byte =
  if (>= b.used buf-block-size)
    (buf-flush b)
  end
  b.block[b.used] = byte
  b.used = (+ b.used 1)
end

--@ buf []u8 void
emit-esc b text =
  mut i := 0
  mut run := 0
  n := (len text)
  while (< i n)
    c := text[i]
    entity := if (= c '&')
      "&amp;"
    else if (= c '<')
      "&lt;"
    else if (= c '>')
      "&gt;"
    else if (= c '"')
      "&quot;"
    else if (= c '\'')
      "&#x27;"
    else
      ""
    end
    if (> (len entity) 0)
      if (> i run)
        (emit b text[run:i])
      end
      (emit b entity)
      run = (+ i 1)
    end
    i = (+ i 1)
  end
  if (> n run)
    (emit b text[run:n])
  end
end

--@ buf []u8
buf-finish b =
  (buf-flush b)
  (bytes.join b.chunks "")
end

--@ u64 []u8
fmt-int n =
  digits := (format "{}" n)
  dl := (len digits)
  if (<= dl 3)
    (bytes.copy-bytes digits)
  else
    commas := (/ (- dl 1) 3)
    mut out := (new []u8 (+ dl commas))
    mut oi := 0
    mut i := 0
    while (< i dl)
      if (and (> i 0) (= (% (- dl i) 3) 0))
        out[oi] = ','
        oi = (+ oi 1)
      end
      out[oi] = digits[i]
      oi = (+ oi 1)
      i = (+ i 1)
    end
    out
  end
end

--@ u64 i64 []u8
fmt-frac frac digits =
  mut out := (new []u8 (as u64 digits))
  mut f := frac
  mut i := digits
  while (> i 0)
    i = (- i 1)
    digit := (% f 10)
    out[(as u64 i)] = (+ '0' (as u8 digit))
    f = (/ f 10)
  end
  out
end

--@ f64 i64 []u8
fmt-fixed value digits =
  mut scale := 1.0
  mut i := 0
  while (< i digits)
    scale = (* scale 10.0)
    i = (+ i 1)
  end
  raw := (* value scale)
  mut scaled := (as u64 raw)
  remainder := (- raw (as f64 scaled))
  if (> remainder 0.5)
    scaled = (+ scaled 1)
  else if (= remainder 0.5)
    if (= (% scaled 2) 1)
      scaled = (+ scaled 1)
    end
  end
  p10u := (as u64 scale)
  whole := (/ scaled p10u)
  frac := (% scaled p10u)
  fractext := (fmt-frac frac digits)
  (format "{}.{}" whole fractext)
end

--@ u64 u64 []u8
fmt-pct part total =
  if (= total 0)
    (new []u8 "0%")
  else
    value := (/ (* (as f64 part) 100.0) (as f64 total))
    (format "{}%" (fmt-fixed value 2))
  end
end

--@ u64 u64 []u8
fmt-pct-num part total =
  if (= total 0)
    (new []u8 "0.000000")
  else
    value := (/ (* (as f64 part) 100.0) (as f64 total))
    (fmt-fixed value 6)
  end
end

--@ u64 u64 []u8
fmt-share value total =
  if (= total 0)
    (fmt-fixed 0.0 4)
  else
    ratio := (/ (* (as f64 value) 100.0) (as f64 total))
    (fmt-fixed ratio 4)
  end
end

--@ []u8 []u8
trim-decimal text =
  mut stop := (len text)
  while (and (> stop 0) (= text[(- stop 1)] '0'))
    stop = (- stop 1)
  end
  if (and (> stop 0) (= text[(- stop 1)] '.'))
    stop = (- stop 1)
  end
  (bytes.copy-bytes text[0:stop])
end

--@ u64 []u8
fmt-bytes n =
  if (< n 1024)
    (format "{} B" n)
  else
    mut value := (as f64 n)
    mut unit := 0
    mut keep := true
    while keep
      value = (/ value 1024.0)
      unit = (+ unit 1)
      if (or (< value 1024.0) (= unit 5))
        keep = false
      end
    end
    label := if (= unit 1)
      "KiB"
    else if (= unit 2)
      "MiB"
    else if (= unit 3)
      "GiB"
    else if (= unit 4)
      "TiB"
    else
      "PiB"
    end
    rounded := (fmt-fixed value 2)
    text := (trim-decimal rounded)
    (format "{} {}" text label)
  end
end

--@ []u8 []u8
shell-quote arg =
  mut out := (new [..]u8 0)
  (append out '\'')
  mut i := 0
  while (< i (len arg))
    c := arg[i]
    if (= c '\'')
      (append out '\'')
      (append out '\\')
      (append out '\'')
      (append out '\'')
    else
      (append out c)
    end
    i = (+ i 1)
  end
  (append out '\'')
  out
end

// slices of slices should not have spaces between
--@ [][]u8 [][]u8 []u8
build-command prefix command =
  // this is silly, why are having a wrapper for the []u8?
  b := (buf-new)
  mut i := 0
  while (< i (len prefix))
    if (> i 0)
      (emit b " ")
    end
    (emit b (shell-quote prefix[i]))
    i = (+ i 1)
  end
  i = 0
  while (< i (len command))
    if (or (> i 0) (> (len prefix) 0))
      (emit b " ")
    end
    (emit b (shell-quote command[i]))
    i = (+ i 1)
  end
  (buf-finish b)
end

--@ i32 i32
decode-status st =
  if (= (% st 256) 0)
    (/ st 256)
  else
    (+ 128 (% st 127))
  end
end

--@ []u8 i32
run-shell command =
  st := (c-system (cstr command))
  (decode-status st)
end

--@ []u8 bool
command-exists name =
  line := (format "command -v {} >/dev/null 2>&1" (shell-quote name))
  (= (c-system (cstr line)) 0)
end

--@ []u8 i32
make-dir dir =
  line := (format "mkdir -p -- {}" (shell-quote dir))
  (c-system (cstr line))
end

--@ []u8 bool
ignore-remove file =
  match (fs.remove-file file)
  .ok _
    true
  .err _
    false
  end
end

--@ []u8 bool
cleanup-work work =
  (ignore-remove (path.join work "callgrind.out"))
  (ignore-remove (path.join work "callgrind.log"))
  (ignore-remove (path.join work "mem.tsv"))
  line := (format "rmdir -- {} >/dev/null 2>&1" (shell-quote work))
  st := (c-system (cstr line))
  true
end

--@ []u8 i32 void
fail message code =
  out := (format "profile: {}\n" message)
  (fs.write-stderr out)
  (process.exit code)
end

--@ []u8 []u8 i32 void
fail-work work message code =
  (cleanup-work work)
  (fail message code)
end

--@ void
noop =
  (assert true "")
end

type cg-node =
  name []u8
  self_cost u64
  cost u64
  parent i64
  first_child i64
  next_sibling i64
end

type cg-tree =
  nodes [..]cg-node
  intern (table []u8 []u8)
  cur []u8
  has_cur bool
  skip_call bool
  leaf_index i64
  leaf_valid bool
  positions i64
  event_index i64
  has_cost bool
end

--@ cg-tree
cg-tree-new =
  mut t := (new cg-tree)
  t.nodes = (new [..]cg-node 0)
  t.intern = (new (table []u8 []u8))
  t.cur = (new []u8 0)
  t.has_cur = false
  t.skip_call = false
  t.leaf_index = 0
  t.leaf_valid = false
  t.positions = 1
  t.event_index = 0
  t.has_cost = false
  (append t.nodes (cg-node (new []u8 "all") 0 0 -1 -1 -1))
  t
end

// Names are views into the callgrind buffer (or previously interned views),
// which stays alive for the whole parse and render phase.
--@ cg-tree []u8 []u8
intern-text g text =
  match g.intern[text]
  .some existing
    existing
  .none
    g.intern[text] = text
    text
  end
end

--@ cg-tree []u8 []u8
intern-name g raw0 =
  raw := (bytes.trim raw0)
  if (and (> (len raw) 0) (= raw[0] '('))
    mut close := -1
    mut i := 0
    while (and (< close 0) (< i (len raw)))
      if (= raw[i] ')')
        close = (as i64 i)
      end
      i = (+ i 1)
    end
    if (>= close 0)
      stop := (as u64 (+ close 1))
      key-slice := raw[0:stop]
      name-slice := (bytes.trim raw[stop:(len raw)])
      if (> (len name-slice) 0)
        nm := (intern-text g name-slice)
        g.intern[key-slice] = nm
        nm
      else
        match g.intern[key-slice]
        .some existing
          existing
        .none
          (intern-text g key-slice)
        end
      end
    else
      (intern-text g raw)
    end
  else
    (intern-text g raw)
  end
end

--@ cg-tree i64 []u8 i64
cg-child g parent name =
  mut c := g.nodes[(as u64 parent)].first_child
  mut prev := -1
  mut found := -1
  while (and (>= c 0) (< found 0))
    if (bytes.equal g.nodes[(as u64 c)].name name)
      found = c
    else
      prev = c
      c = g.nodes[(as u64 c)].next_sibling
    end
  end
  if (>= found 0)
    found
  else
    idx := (as i64 (len g.nodes))
    (append g.nodes (cg-node name 0 0 parent -1 -1))
    if (< prev 0)
      g.nodes[(as u64 parent)].first_child = idx
    else
      g.nodes[(as u64 prev)].next_sibling = idx
    end
    idx
  end
end

--@ cg-tree u64 void
cg-add-cur-cost g amount =
  mut idx := 0
  if g.leaf_valid
    idx = g.leaf_index
  else
    name := g.cur
    nlen := (len name)
    mut stop := nlen
    mut has := false
    mut keep := true
    while keep
      mut quote := -1
      mut scan := (- (as i64 stop) 1)
      while (and (< quote 0) (>= scan 0))
        if (= name[(as u64 scan)] '\'')
          quote = scan
        else
          scan = (- scan 1)
        end
      end
      seg-start := if (>= quote 0) (as u64 (+ quote 1)) else (as u64 0) end
      seg := name[seg-start:stop]
      if (and (> (len seg) 0) (not (bytes.equal seg "(below main)")))
        idx = (cg-child g idx seg)
        has = true
      end
      if (>= quote 0)
        stop = (as u64 quote)
      else
        keep = false
      end
    end
    if (not has)
      idx = (cg-child g idx name)
    end
    g.leaf_index = idx
    g.leaf_valid = true
  end
  g.nodes[(as u64 idx)].self_cost = (+ g.nodes[(as u64 idx)].self_cost amount)
  g.has_cost = true
end

--@ []u8 u64
event-index line =
  start := (as u64 7)
  mut idx := 0
  mut i := start
  mut found := false
  mut result := 0
  while (< i (len line))
    while (and (< i (len line)) (bytes.is-space line[i]))
      i = (+ i 1)
    end
    if (< i (len line))
      tstart := i
      while (and (< i (len line)) (not (bytes.is-space line[i])))
        i = (+ i 1)
      end
      tok := line[tstart:i]
      if (and (not found) (bytes.equal tok "Ir"))
        result = idx
        found = true
      end
      idx = (+ idx 1)
    end
  end
  (as u64 result)
end

--@ []u8 u64 u64
count-tokens line start =
  mut count := 0
  mut i := start
  while (< i (len line))
    while (and (< i (len line)) (bytes.is-space line[i]))
      i = (+ i 1)
    end
    if (< i (len line))
      count = (+ count 1)
      while (and (< i (len line)) (not (bytes.is-space line[i])))
        i = (+ i 1)
      end
    end
  end
  count
end

--@ []u8 u64 u64 []u8
token-at line start target =
  mut idx := 0
  mut i := start
  mut found := false
  mut result-start := (as u64 0)
  mut result-stop := (as u64 0)
  while (and (not found) (< i (len line)))
    while (and (< i (len line)) (bytes.is-space line[i]))
      i = (+ i 1)
    end
    if (< i (len line))
      tstart := i
      while (and (< i (len line)) (not (bytes.is-space line[i])))
        i = (+ i 1)
      end
      if (= idx target)
        result-start = tstart
        result-stop = i
        found = true
      end
      idx = (+ idx 1)
    end
  end
  if found
    line[result-start:result-stop]
  else
    (new []u8 0)
  end
end

--@ u8 bool
is-alpha-byte c =
  (or (and (>= c 'a') (<= c 'z'))
      (and (>= c 'A') (<= c 'Z')))
end

--@ cg-tree []u8 void
cg-line g line =
  c0 := line[0]
  if (and (= c0 'e') (bytes.starts-with line "events:"))
    g.event_index = (as i64 (event-index line))
  else if (and (= c0 'p') (bytes.starts-with line "positions:"))
    n := (count-tokens line 10)
    if (< n 1)
      g.positions = 1
    else
      g.positions = (as i64 n)
    end
  else if (and (= c0 'f') (bytes.starts-with line "fn="))
    raw := line[3:(len line)]
    name := (intern-name g raw)
    g.cur = name
    g.has_cur = true
    g.skip_call = false
    g.leaf_valid = false
  else if (and (= c0 'c') (bytes.starts-with line "cfn="))
    raw := line[4:(len line)]
    ignored := (intern-name g raw)
  else if (and (= c0 'c') (bytes.starts-with line "calls="))
    g.skip_call = true
  else if (is-alpha-byte c0)
    ignored := line
  else
    mut i := 0
    while (and (< i (len line)) (bytes.is-space line[i]))
      i = (+ i 1)
    end
    if (< i (len line))
      if g.skip_call
        g.skip_call = false
      else if g.has_cur
        target := (as u64 (+ g.positions g.event_index))
        tok := (token-at line 0 target)
        if (> (len tok) 0)
          match (parse.parse-uint tok)
          .ok value
            if (> value 0)
              (cg-add-cur-cost g value)
            end
          .err _
            (noop)
          end
        end
      end
    end
  end
end

--@ cg-tree []u8 bool
parse-callgrind g data =
  mut pos := 0
  while (< pos (len data))
    mut nl := pos
    while (and (< nl (len data)) (not= data[nl] '\n'))
      nl = (+ nl 1)
    end
    mut line-stop := nl
    if (and (> line-stop pos) (= data[(- line-stop 1)] '\r'))
      line-stop = (- line-stop 1)
    end
    line := data[pos:line-stop]
    if (and (> (len line) 0) (not= line[0] '#'))
      (cg-line g line)
    end
    pos = (+ nl 1)
  end
  mut i := 0
  while (< i (len g.nodes))
    g.nodes[i].cost = g.nodes[i].self_cost
    i = (+ i 1)
  end
  mut j := (- (as i64 (len g.nodes)) 1)
  while (> j 0)
    pidx := g.nodes[(as u64 j)].parent
    if (>= pidx 0)
      g.nodes[(as u64 pidx)].cost = (+ g.nodes[(as u64 pidx)].cost g.nodes[(as u64 j)].cost)
    end
    j = (- j 1)
  end
  g.has_cost
end

type fn-agg =
  name []u8
  self_cost u64
  incl u64
end

type cpu-stat =
  funcs [..]fn-agg
  findex (table []u8 i64)
  leaves [..]i64
end

--@ cpu-stat
cpu-stat-new =
  mut s := (new cpu-stat)
  s.funcs = (new [..]fn-agg 0)
  s.findex = (new (table []u8 i64))
  s.leaves = (new [..]i64 0)
  s
end

--@ cg-tree cpu-stat i64 void
walk-cpu tree stat ni =
  node-name := tree.nodes[(as u64 ni)].name
  mut anc := tree.nodes[(as u64 ni)].parent
  mut on-path := false
  while (>= anc 0)
    if (bytes.equal tree.nodes[(as u64 anc)].name node-name)
      on-path = true
    end
    anc = tree.nodes[(as u64 anc)].parent
  end
  found := stat.findex[node-name] or -1
  mut fi := found
  if (< fi 0)
    fi = (as i64 (len stat.funcs))
    (append stat.funcs (fn-agg node-name 0 0))
    stat.findex[node-name] = fi
  end
  fiu := (as u64 fi)
  stat.funcs[fiu].self_cost = (+ stat.funcs[fiu].self_cost tree.nodes[(as u64 ni)].self_cost)
  if (not on-path)
    stat.funcs[fiu].incl = (+ stat.funcs[fiu].incl tree.nodes[(as u64 ni)].cost)
  end
  if (> tree.nodes[(as u64 ni)].self_cost 0)
    (append stat.leaves ni)
  end
  mut c := tree.nodes[(as u64 ni)].first_child
  while (>= c 0)
    (walk-cpu tree stat c)
    c = tree.nodes[(as u64 c)].next_sibling
  end
end

--@ cg-tree cpu-stat
build-cpu-stat tree =
  stat := (cpu-stat-new)
  mut c := tree.nodes[0].first_child
  while (>= c 0)
    (walk-cpu tree stat c)
    c = tree.nodes[(as u64 c)].next_sibling
  end
  stat
end

--@ []i64 cg-tree cpu-stat i32 void
sort-indices idxs tree stat mode =
  subregion sort-scratch
    n := (as i64 (len idxs))
    if (> n 1)
      mut temp := (new []i64 (as u64 n))
      mut width := (as i64 1)
      while (< width n)
        mut left := (as i64 0)
        while (< left n)
          mid := (min (+ left width) n)
          right := (min (+ left (* width 2)) n)
          mut a := left
          mut b := mid
          mut k := left
          while (and (< a mid) (< b right))
            ai := idxs[(as u64 a)]
            bi := idxs[(as u64 b)]
            mut take-left := true
            if (= mode 0)
              take-left = (>= tree.nodes[(as u64 ai)].self_cost tree.nodes[(as u64 bi)].self_cost)
            else
              take-left = (>= stat.funcs[(as u64 ai)].incl stat.funcs[(as u64 bi)].incl)
            end
            if take-left
              temp[(as u64 k)] = ai
              a = (+ a 1)
            else
              temp[(as u64 k)] = bi
              b = (+ b 1)
            end
            k = (+ k 1)
          end
          while (< a mid)
            temp[(as u64 k)] = idxs[(as u64 a)]
            a = (+ a 1)
            k = (+ k 1)
          end
          while (< b right)
            temp[(as u64 k)] = idxs[(as u64 b)]
            b = (+ b 1)
            k = (+ k 1)
          end
          left = right
        end
        mut j := 0
        while (< j n)
          idxs[(as u64 j)] = temp[(as u64 j)]
          j = (+ j 1)
        end
        width = (* width 2)
      end
    end
  end
end

--@ []cg-node i64 []u8
path-text nodes ni =
  mut chain := (new [..]i64 0)
  mut cur := ni
  while (>= cur 0)
    (append chain cur)
    cur = nodes[(as u64 cur)].parent
  end
  mut out := (new [..]u8 0)
  sep := " › "
  mut k := (- (as i64 (len chain)) 2)
  mut first := true
  while (>= k 0)
    if (not first)
      mut s := 0
      while (< s (len sep))
        (append out sep[s])
        s = (+ s 1)
      end
    end
    first = false
    ci := chain[(as u64 k)]
    name := nodes[(as u64 ci)].name
    mut j := 0
    while (< j (len name))
      c := name[j]
      ent := if (= c '&')
        "&amp;"
      else if (= c '<')
        "&lt;"
      else if (= c '>')
        "&gt;"
      else if (= c '"')
        "&quot;"
      else if (= c '\'')
        "&#x27;"
      else
        ""
      end
      if (> (len ent) 0)
        mut e := 0
        while (< e (len ent))
          (append out ent[e])
          e = (+ e 1)
        end
      else
        (append out c)
      end
      j = (+ j 1)
    end
    k = (- k 1)
  end
  out
end

--@ []u8 []u8
frame-color name =
  if (bytes.equal name "all")
    (new []u8 "#475569")
  else
    mut value := (as u64 0)
    mut i := 0
    while (< i (len name))
      value = (+ value (* (+ i 1) (as u64 name[i])))
      i = (+ i 1)
    end
    hue := (+ 6 (% value 46))
    light := (+ 52 (% (/ value 7) 14))
    (format "hsl({},72%,{}%)" hue light)
  end
end

--@ []u8 f64 []u8
fit-text name width =
  limit := (as i64 (/ (- width 8.0) 6.2))
  if (< limit 2)
    (new []u8 0)
  else if (<= (as i64 (len name)) limit)
    (bytes.copy-bytes name)
  else
    cut := (as u64 (- limit 1))
    (bytes.concat name[0:cut] "…")
  end
end

type frame =
  index i64
  depth i64
  x f64
  w f64
end

type flame-state =
  frames [..]frame
  max_depth i64
end

--@ flame-state
flame-new =
  mut f := (new flame-state)
  f.frames = (new [..]frame 0)
  f.max_depth = 0
  f
end

--@ []cg-node i64 []i64
sorted-children nodes ni =
  mut count := (as i64 0)
  mut c := nodes[(as u64 ni)].first_child
  while (>= c 0)
    count = (+ count 1)
    c = nodes[(as u64 c)].next_sibling
  end
  mut arr := (new []i64 (as u64 count))
  c = nodes[(as u64 ni)].first_child
  mut i := (as i64 0)
  while (>= c 0)
    arr[(as u64 i)] = c
    i = (+ i 1)
    c = nodes[(as u64 c)].next_sibling
  end
  mut k := (as i64 1)
  while (< k count)
    key := arr[(as u64 k)]
    keycost := nodes[(as u64 key)].cost
    mut j := (- k 1)
    while (and (>= j 0) (< nodes[(as u64 arr[(as u64 j)])].cost keycost))
      arr[(as u64 (+ j 1))] = arr[(as u64 j)]
      j = (- j 1)
    end
    arr[(as u64 (+ j 1))] = key
    k = (+ k 1)
  end
  arr
end

--@ flame-state []cg-node i64 i64 f64 f64 void
place-frame fs nodes ni depth x w =
  if (and (>= w 0.4) (<= depth 64))
    (append fs.frames (frame ni depth x w))
    if (> depth fs.max_depth)
      fs.max_depth = depth
    end
    node-cost := nodes[(as u64 ni)].cost
    if (> node-cost 0)
      kids := (sorted-children nodes ni)
      mut cursor := x
      mut k := 0
      while (< k (len kids))
        ci := kids[k]
        cw := (/ (* w (as f64 nodes[(as u64 ci)].cost)) (as f64 node-cost))
        (place-frame fs nodes ci (+ depth 1) cursor cw)
        cursor = (+ cursor cw)
        k = (+ k 1)
      end
    end
  end
end

--@ buf cg-tree u64 void
emit-flamegraph b tree total =
  fs := (flame-new)
  (place-frame fs tree.nodes 0 0 0.0 1200.0)
  height := (+ (* (+ fs.max_depth 1) 22) 4)
  (emit b "<svg class=\"flame\" viewBox=\"0 0 1200 ")
  (emit b (format "{}" height))
  (emit b "\" preserveAspectRatio=\"xMinYMin meet\" xmlns=\"http://www.w3.org/2000/svg\">")
  mut i := 0
  while (< i (len fs.frames))
    subregion frame-scratch
      fr := fs.frames[i]
      ni := fr.index
      node := tree.nodes[(as u64 ni)]
      x := fr.x
      w := fr.w
      y := (* fr.depth 22)
      color := (frame-color node.name)
      self-pct := (fmt-pct node.self_cost total)
      cost-pct := (fmt-pct node.cost total)
      cost-int := (fmt-int node.cost)
      self-int := (fmt-int node.self_cost)
      x-text := (fmt-fixed x 2)
      y-text := (format "{}" y)
      w-text := (fmt-fixed w 2)
      label := (fit-text node.name w)
      label-x := (fmt-fixed (+ x 4.0) 2)
      label-y := (format "{}" (+ y 15))
      path := (path-text tree.nodes ni)
      using b
        (emit b "\n<g class=\"frame\">")
        (emit b "\n<title>")
        (emit-esc b node.name)
        (emit b " — ")
        (emit-esc b cost-pct)
        (emit b " inclusive, ")
        (emit-esc b self-pct)
        (emit b " self (")
        (emit b cost-int)
        (emit b " Ir inclusive, ")
        (emit b self-int)
        (emit b " self)\n")
        (emit b path)
        (emit b "</title><rect x=\"")
        (emit b x-text)
        (emit b "\" y=\"")
        (emit b y-text)
        (emit b "\" width=\"")
        (emit b w-text)
        (emit b "\" height=\"21\" rx=\"2\" fill=\"")
        (emit-esc b color)
        (emit b "\"/>")
        if (> (len label) 0)
          (emit b "\n<text x=\"")
          (emit b label-x)
          (emit b "\" y=\"")
          (emit b label-y)
          (emit b "\" font-size=\"11\">")
          (emit-esc b label)
          (emit b "</text>")
        end
        (emit b "\n</g>")
      end
    end
    i = (+ i 1)
  end
  (emit b "\n</svg>")
end

--@ buf cg-tree cpu-stat u64 void
emit-cpu-section b tree stat total =
  (emit b "\n<p class=\"muted\">Valgrind Callgrind retired-instruction counts (Ir). Frame width is\ninclusive cost; hover any frame for its call path. This is a deterministic CPU\ncost proxy, not wall-clock time.</p>\n<div class=\"card flame-wrap\">")
  (emit-flamegraph b tree total)
  (emit b "</div>\n<h3>Top functions</h3>\n<table class=\"sortable\" id=\"cpu-functions\">\n<thead><tr>\n<th>Function</th><th class=\"num\">Self Ir</th><th class=\"num\">Self %</th>\n<th class=\"num\">Inclusive Ir</th><th class=\"num\">Inclusive %</th><th>Inclusive share</th>\n</tr></thead>\n<tbody>")
  mut fi := (new []i64 (len stat.funcs))
  mut idx := 0
  while (< idx (len fi))
    fi[idx] = (as i64 idx)
    idx = (+ idx 1)
  end
  (sort-indices fi tree stat 1)
  max-incl := if (> (len fi) 0) stat.funcs[(as u64 fi[0])].incl else (as u64 1) end
  mut k := 0
  while (< k (len fi))
    subregion func-row
      func := stat.funcs[(as u64 fi[k])]
      self-cost := func.self_cost
      incl := func.incl
      bar := if (= max-incl 0) 0.0 else (/ (* (as f64 incl) 100.0) (as f64 max-incl)) end
      self-lit := (format "{}" self-cost)
      self-int := (fmt-int self-cost)
      self-pct-num := (fmt-pct-num self-cost total)
      self-pct := (fmt-pct self-cost total)
      incl-lit := (format "{}" incl)
      incl-int := (fmt-int incl)
      incl-pct-num := (fmt-pct-num incl total)
      incl-pct := (fmt-pct incl total)
      bar-text := (fmt-fixed bar 2)
      using b
        (emit b "<tr><td class=\"mono\">")
        (emit-esc b func.name)
        (emit b "</td><td class=\"num\" data-v=\"")
        (emit b self-lit)
        (emit b "\">")
        (emit b self-int)
        (emit b "</td><td class=\"num\" data-v=\"")
        (emit b self-pct-num)
        (emit b "\">")
        (emit b self-pct)
        (emit b "</td><td class=\"num\" data-v=\"")
        (emit b incl-lit)
        (emit b "\">")
        (emit b incl-int)
        (emit b "</td><td class=\"num\" data-v=\"")
        (emit b incl-pct-num)
        (emit b "\">")
        (emit b incl-pct)
        (emit b "</td><td><div class=\"cellbar\"><i style=\"width:")
        (emit b bar-text)
        (emit b "%;background:rgba(194,65,12,.28)\"></i></div></td></tr>")
      end
    end
    k = (+ k 1)
  end
  (emit b "</tbody>\n</table>\n<h3>Hottest self-time call contexts</h3>\n<table class=\"sortable\" id=\"cpu-contexts\">\n<thead><tr><th class=\"num\">Self Ir</th><th class=\"num\">Self %</th><th>Call path (self → caller)</th></tr></thead>\n<tbody>")
  mut leaves := (new []i64 (len stat.leaves))
  idx = 0
  while (< idx (len leaves))
    leaves[idx] = stat.leaves[idx]
    idx = (+ idx 1)
  end
  (sort-indices leaves tree stat 0)
  mut shown := 0
  k = 0
  while (and (< k (len leaves)) (< shown 40))
    subregion context-row
      ni := leaves[k]
      node := tree.nodes[(as u64 ni)]
      self-cost := node.self_cost
      self-lit := (format "{}" self-cost)
      self-int := (fmt-int self-cost)
      self-pct-num := (fmt-pct-num self-cost total)
      self-pct := (fmt-pct self-cost total)
      path := (path-text tree.nodes ni)
      using b
        (emit b "<tr><td class=\"num\" data-v=\"")
        (emit b self-lit)
        (emit b "\">")
        (emit b self-int)
        (emit b "</td><td class=\"num\" data-v=\"")
        (emit b self-pct-num)
        (emit b "\">")
        (emit b self-pct)
        (emit b "</td><td><strong>")
        (emit-esc b node.name)
        (emit b "</strong><div class=\"muted path\">")
        (emit b path)
        (emit b "</div></td></tr>")
      end
    end
    shown = (+ shown 1)
    k = (+ k 1)
  end
  if (= shown 0)
    (emit b "<tr><td colspan=\"3\" class=\"muted\">No CPU samples.</td></tr>")
  end
  (emit b "</tbody>\n</table>\n")
end
type mem-totals =
  live_handles u64
  live_bytes u64
  peak_handles u64
  peak_bytes u64
  allocs u64
  total_bytes u64
  committed_bytes u64
  reserved_bytes u64
  metadata_bytes u64
  live_arenas u64
  storage_arenas u64
  open_contexts u64
  orphan_storages u64
end

type mem-site =
  address []u8
  live_handles u64
  live_bytes u64
  peak_handles u64
  peak_bytes u64
  allocs u64
  total_bytes u64
  name []u8
end

type mem-data =
  totals mem-totals
  sites [..]mem-site
end

--@ mem-data
mem-data-new =
  mut d := (new mem-data)
  d.totals = (new mem-totals)
  d.sites = (new [..]mem-site 0)
  d
end

--@ mem-data []u8 bool
parse-mem-data d data =
  mut ok := true
  mut found-version := false
  mut found-totals := false
  mut pos := 0
  while (< pos (len data))
    mut nl := pos
    while (and (< nl (len data)) (not= data[nl] '\n'))
      nl = (+ nl 1)
    end
    mut line-stop := nl
    if (and (> line-stop pos) (= data[(- line-stop 1)] '\r'))
      line-stop = (- line-stop 1)
    end
    line := data[pos:line-stop]
    if (> (len line) 0)
      fields := (bytes.split line '\t')
      if (> (len fields) 0)
        if (bytes.equal fields[0] "version")
          if (or (not= (len fields) 2) (not (bytes.equal fields[1] "1")))
            ok = false
          else
            found-version = true
          end
        else if (bytes.equal fields[0] "totals")
          if (< (len fields) 14)
            ok = false
          else
            mut vals := (new []u64 13)
            mut good := true
            mut fi := 0
            while (and good (< fi 13))
              match (parse.parse-uint fields[(+ fi 1)])
              .ok value
                vals[fi] = value
              .err _
                good = false
              end
              fi = (+ fi 1)
            end
            if good
              found-totals = true
              d.totals.live_handles = vals[0]
              d.totals.live_bytes = vals[1]
              d.totals.peak_handles = vals[2]
              d.totals.peak_bytes = vals[3]
              d.totals.allocs = vals[4]
              d.totals.total_bytes = vals[5]
              d.totals.committed_bytes = vals[6]
              d.totals.reserved_bytes = vals[7]
              d.totals.metadata_bytes = vals[8]
              d.totals.live_arenas = vals[9]
              d.totals.storage_arenas = vals[10]
              d.totals.open_contexts = vals[11]
              d.totals.orphan_storages = vals[12]
            else
              ok = false
            end
          end
        else if (bytes.equal fields[0] "site")
          if (< (len fields) 9)
            ok = false
          else
            mut vals := (new []u64 6)
            mut good := true
            mut fi := 0
            while (and good (< fi 6))
              match (parse.parse-uint fields[(+ fi 2)])
              .ok value
                vals[fi] = value
              .err _
                good = false
              end
              fi = (+ fi 1)
            end
            if good
              address := (bytes.copy-bytes fields[1])
              name := (bytes.join fields[8:(len fields)] "\t")
              (append d.sites (mem-site address vals[0] vals[1] vals[2] vals[3] vals[4] vals[5] name))
            else
              ok = false
            end
          end
        end
      end
    end
    pos = (+ nl 1)
  end
  (and (and ok found-version) found-totals)
end

--@ buf []u8 []u8 []u8 []u8 void
emit-card b label value sub title =
  (emit b "<div class=\"stat\"")
  if (> (len title) 0)
    (emit b " title=\"")
    (emit-esc b title)
    (emit b "\"")
  end
  (emit b "><div class=\"stat-label\">")
  (emit-esc b label)
  (emit b "</div><div class=\"stat-value\">")
  (emit-esc b value)
  (emit b "</div><div class=\"stat-sub\">")
  (emit-esc b sub)
  (emit b "</div></div>")
end

--@ buf []u8 u64 []u8 u64 void
emit-stacked-segment b label value color total =
  if (and (> value 0) (> total 0))
    (emit b "<span class=\"seg\" style=\"width:")
    (emit b (fmt-share value total))
    (emit b "%;background:")
    (emit b color)
    (emit b "\" title=\"")
    (emit-esc b label)
    (emit b ": ")
    (emit-esc b (fmt-bytes value))
    (emit b " (")
    (emit-esc b (fmt-pct value total))
    (emit b ")\"></span>")
  end
end

--@ buf []u8 u64 []u8 u64 void
emit-legend-item b label value color total =
  (emit b "<span class=\"legend-item\"><i style=\"background:")
  (emit b color)
  (emit b "\"></i>")
  (emit-esc b label)
  (emit b " <strong>")
  (emit-esc b (fmt-bytes value))
  (emit b "</strong> <span class=\"muted\">")
  (emit-esc b (fmt-pct value total))
  (emit b "</span></span>")
end

--@ buf []u8 []u8 u64 []u8 []u8 u64 []u8 void
emit-stacked-bar b title l1 v1 c1 l2 v2 c2 =
  total := (+ v1 v2)
  (emit b "<div class=\"footprint\"><div class=\"footprint-title\">")
  (emit-esc b title)
  (emit b " <span class=\"muted\">· ")
  (emit-esc b (fmt-bytes total))
  (emit b "</span></div><div class=\"bar\">")
  (emit-stacked-segment b l1 v1 c1 total)
  (emit-stacked-segment b l2 v2 c2 total)
  if (= total 0)
    (emit b "<span class=\"seg\" style=\"width:100%;background:#e5e7eb\"></span>")
  end
  (emit b "</div><div class=\"legend\">")
  (emit-legend-item b l1 v1 c1 total)
  (emit-legend-item b l2 v2 c2 total)
  (emit b "</div></div>")
end

--@ u64 u64 []u8
cellbar-width value maximum =
  if (= maximum 0)
    "0.00"
  else
    ratio := (/ (* (as f64 value) 100.0) (as f64 maximum))
    (fmt-fixed ratio 2)
  end
end

--@ buf []u8 []u8 []u8 void
emit-cellbar b width-text value-text color =
  using b
    (emit b "<div class=\"cellbar\"><i style=\"width:")
    (emit b width-text)
    (emit b "%;background:")
    (emit b color)
    (emit b "\"></i><span>")
    (emit-esc b value-text)
    (emit b "</span></div>")
  end
end

--@ u64 u64 u64
sat-sub a b =
  if (> a b)
    (- a b)
  else
    (as u64 0)
  end
end

--@ mem-data i64 i64 bool
site-take-left d ai bi =
  mut left := d.sites[(as u64 ai)]
  mut right := d.sites[(as u64 bi)]
  if (not= left.live_bytes right.live_bytes)
    (> left.live_bytes right.live_bytes)
  else if (not= left.peak_bytes right.peak_bytes)
    (> left.peak_bytes right.peak_bytes)
  else
    (>= left.total_bytes right.total_bytes)
  end
end

--@ []i64 mem-data void
sort-site-indices idxs d =
  subregion site-sort-scratch
    n := (as i64 (len idxs))
    if (> n 1)
      mut temp := (new []i64 (as u64 n))
      mut width := (as i64 1)
      while (< width n)
        mut left := (as i64 0)
        while (< left n)
          mid := (min (+ left width) n)
          right := (min (+ left (* width 2)) n)
          mut a := left
          mut b := mid
          mut k := left
          while (and (< a mid) (< b right))
            ai := idxs[(as u64 a)]
            bi := idxs[(as u64 b)]
            if (site-take-left d ai bi)
              temp[(as u64 k)] = ai
              a = (+ a 1)
            else
              temp[(as u64 k)] = bi
              b = (+ b 1)
            end
            k = (+ k 1)
          end
          while (< a mid)
            temp[(as u64 k)] = idxs[(as u64 a)]
            a = (+ a 1)
            k = (+ k 1)
          end
          while (< b right)
            temp[(as u64 k)] = idxs[(as u64 b)]
            b = (+ b 1)
            k = (+ k 1)
          end
          left = right
        end
        mut j := 0
        while (< j n)
          idxs[(as u64 j)] = temp[(as u64 j)]
          j = (+ j 1)
        end
        width = (* width 2)
      end
    end
  end
end

--@ buf mem-data u64 u64 u64 u64 i64 void
emit-site-row b d max-live max-peak max-total max-churn si =
  subregion site-row
    site := d.sites[(as u64 si)]
    churn := (sat-sub site.total_bytes site.live_bytes)
    live-lit := (format "{}" site.live_bytes)
    peak-lit := (format "{}" site.peak_bytes)
    total-lit := (format "{}" site.total_bytes)
    churn-lit := (format "{}" churn)
    live-handles-lit := (format "{}" site.live_handles)
    peak-handles-lit := (format "{}" site.peak_handles)
    allocs-lit := (format "{}" site.allocs)
    live-int := (fmt-int site.live_handles)
    peak-int := (fmt-int site.peak_handles)
    allocs-int := (fmt-int site.allocs)
    live-w := (cellbar-width site.live_bytes max-live)
    live-v := (fmt-bytes site.live_bytes)
    peak-w := (cellbar-width site.peak_bytes max-peak)
    peak-v := (fmt-bytes site.peak_bytes)
    total-w := (cellbar-width site.total_bytes max-total)
    total-v := (fmt-bytes site.total_bytes)
    churn-w := (cellbar-width churn max-churn)
    churn-v := (fmt-bytes churn)
    using b
      (emit b "<tr><td data-v=\"")
      (emit-esc b site.name)
      (emit b "\"><div class=\"site-name\">")
      (emit-esc b site.name)
      (emit b "</div><div class=\"muted mono\">0x")
      (emit-esc b site.address)
      (emit b "</div></td><td class=\"num\" data-v=\"")
      (emit b live-lit)
      (emit b "\">")
      (emit-cellbar b live-w live-v "rgba(37,99,235,.35)")
      (emit b "</td><td class=\"num\" data-v=\"")
      (emit b peak-lit)
      (emit b "\">")
      (emit-cellbar b peak-w peak-v "rgba(124,58,237,.35)")
      (emit b "</td><td class=\"num\" data-v=\"")
      (emit b total-lit)
      (emit b "\">")
      (emit-cellbar b total-w total-v "rgba(13,148,136,.35)")
      (emit b "</td><td class=\"num\" data-v=\"")
      (emit b churn-lit)
      (emit b "\">")
      (emit-cellbar b churn-w churn-v "rgba(245,158,11,.4)")
      (emit b "</td><td class=\"num\" data-v=\"")
      (emit b live-handles-lit)
      (emit b "\">")
      (emit b live-int)
      (emit b "</td><td class=\"num\" data-v=\"")
      (emit b peak-handles-lit)
      (emit b "\">")
      (emit b peak-int)
      (emit b "</td><td class=\"num\" data-v=\"")
      (emit b allocs-lit)
      (emit b "\">")
      (emit b allocs-int)
      (emit b "</td></tr>")
    end
  end
end

--@ buf mem-data void
emit-mem-section b d =
  t := d.totals
  live := t.live_bytes
  peak := t.peak_bytes
  allocated := t.total_bytes
  committed := t.committed_bytes
  reserved := t.reserved_bytes
  metadata := t.metadata_bytes
  churn := (sat-sub allocated live)
  peak-gap := (sat-sub peak live)
  committed-unused := (sat-sub committed live)
  reserved-unused := (sat-sub reserved committed)
  (emit b "\n<p class=\"muted\">Arenas: ")
  (emit b (format "{}" t.live_arenas))
  (emit b " live / ")
  (emit b (format "{}" t.storage_arenas))
  (emit b " storage; open contexts: ")
  (emit b (format "{}" t.open_contexts))
  (emit b "; orphan storages: ")
  (emit b (format "{}" t.orphan_storages))
  (emit b ".</p>\n<div class=\"stats\">")
  (emit-card b "Live" (fmt-bytes live)
             (format "{} handles" (fmt-int t.live_handles))
             (format "{} bytes" live))
  (emit-card b "Peak" (fmt-bytes peak)
             (format "{} handles" (fmt-int t.peak_handles))
             (format "{} bytes" peak))
  (emit-card b "Allocated" (fmt-bytes allocated)
             (format "{} allocations" (fmt-int t.allocs))
             (format "{} bytes" allocated))
  (emit-card b "Committed" (fmt-bytes committed)
             (format "{} live arenas" (fmt-int t.live_arenas))
             (format "{} bytes" committed))
  (emit-card b "Arena reserved" (fmt-bytes reserved)
             "virtual address space"
             (format "{} bytes" reserved))
  (emit-card b "Metadata" (fmt-bytes metadata)
             "runtime bookkeeping"
             (format "{} bytes" metadata))
  (emit-card b "Churn" (fmt-bytes churn)
             "allocated then freed"
             (format "{} bytes" churn))
  (emit-card b "Peak − live" (fmt-bytes peak-gap)
             "transient peak above end"
             (format "{} bytes" peak-gap))
  (emit-card b "Committed − live" (fmt-bytes committed-unused)
             "unused committed pages"
             (format "{} bytes" committed-unused))
  (emit b "</div>\n<h3>Where memory goes</h3>\n<div class=\"card footprints\">")
  (emit-stacked-bar b "Reserved virtual memory"
                    "Committed" committed "#3b82f6"
                    "Reserved, uncommitted" reserved-unused "#cbd5e1")
  (emit-stacked-bar b "Committed pages"
                    "Live" live "#2563eb"
                    "Committed but unused" committed-unused "#93c5fd")
  (emit-stacked-bar b "Peak handle bytes"
                    "Still live" live "#7c3aed"
                    "Peak over live" peak-gap "#c4b5fd")
  (emit-stacked-bar b "Total allocated over run"
                    "Still live" live "#0d9488"
                    "Churn (freed/reallocated)" churn "#f59e0b")
  (emit b "</div>\n<h3>Allocation sites</h3>\n<div class=\"toolbar\"><input id=\"site-filter\" class=\"filter\" type=\"search\" placeholder=\"Filter allocation sites…\"></div>\n<div class=\"table-wrap\"><table class=\"sortable\" id=\"site-table\">\n<thead><tr>\n<th>Allocation site</th>\n<th class=\"num\">Live bytes</th>\n<th class=\"num\">Peak bytes</th>\n<th class=\"num\">Total bytes</th>\n<th class=\"num\">Churn</th>\n<th class=\"num\">Live handles</th>\n<th class=\"num\">Peak handles</th>\n<th class=\"num\">Allocs</th>\n</tr></thead>\n<tbody>")
  mut max-live := (as u64 0)
  mut max-peak := (as u64 0)
  mut max-total := (as u64 0)
  mut max-churn := (as u64 0)
  mut i := (as i64 0)
  while (< i (as i64 (len d.sites)))
    site := d.sites[(as u64 i)]
    if (> site.live_bytes max-live)
      max-live = site.live_bytes
    end
    if (> site.peak_bytes max-peak)
      max-peak = site.peak_bytes
    end
    if (> site.total_bytes max-total)
      max-total = site.total_bytes
    end
    churn := (sat-sub site.total_bytes site.live_bytes)
    if (> churn max-churn)
      max-churn = churn
    end
    i = (+ i 1)
  end
  mut idxs := (new []i64 (len d.sites))
  mut k := 0
  while (< k (len idxs))
    idxs[k] = (as i64 k)
    k = (+ k 1)
  end
  (sort-site-indices idxs d)
  k = 0
  while (< k (len idxs))
    (emit-site-row b d max-live max-peak max-total max-churn idxs[k])
    k = (+ k 1)
  end
  if (= (len idxs) 0)
    (emit b "<tr><td colspan=\"8\" class=\"muted\">No BAMM handle allocations were recorded.</td></tr>")
  end
  (emit b "</tbody>\n</table></div>\n")
end

type cli =
  mode []u8
  output []u8
  command [] []u8
  has-command bool
end

--@ buf void
emit-css b =
  (emit b "\n")
  (emit b ":root { color-scheme: light; }\n")
  (emit b "* { box-sizing: border-box; }\n")
  (emit b "body {\n")
  (emit b "  margin: 0; padding: 28px 24px 60px; background: #f1f5f9; color: #0f172a;\n")
  (emit b "  font-family: ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, \"Segoe UI\", sans-serif;\n")
  (emit b "  line-height: 1.45;\n")
  (emit b "}\n")
  (emit b "main { max-width: 1440px; margin: 0 auto; }\n")
  (emit b "header h1 { margin: 0 0 4px; font-size: 24px; letter-spacing: -0.02em; }\n")
  (emit b "header .cmd {\n")
  (emit b "  margin: 0 0 18px; color: #475569; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;\n")
  (emit b "  font-size: 12px; word-break: break-all;\n")
  (emit b "}\n")
  (emit b "h2 { margin: 22px 0 8px; font-size: 19px; }\n")
  (emit b "h3 { margin: 22px 0 8px; font-size: 15px; }\n")
  (emit b ".muted { color: #64748b; font-size: 12px; }\n")
  (emit b ".mono, .site-name { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }\n")
  (emit b ".site-name { font-size: 12px; word-break: break-all; }\n")
  (emit b ".card {\n")
  (emit b "  background: #fff; border: 1px solid #e2e8f0; border-radius: 10px;\n")
  (emit b "  box-shadow: 0 1px 2px rgba(15, 23, 42, 0.04); padding: 14px;\n")
  (emit b "}\n")
  (emit b ".stats {\n")
  (emit b "  display: grid; grid-template-columns: repeat(auto-fit, minmax(155px, 1fr));\n")
  (emit b "  gap: 10px; margin: 12px 0 18px;\n")
  (emit b "}\n")
  (emit b ".stat {\n")
  (emit b "  background: #fff; border: 1px solid #e2e8f0; border-radius: 10px; padding: 12px 13px;\n")
  (emit b "  box-shadow: 0 1px 2px rgba(15, 23, 42, 0.04);\n")
  (emit b "}\n")
  (emit b ".stat-label { font-size: 11px; font-weight: 650; color: #64748b; text-transform: uppercase; letter-spacing: 0.04em; }\n")
  (emit b ".stat-value { font-size: 20px; font-weight: 700; margin-top: 3px; font-variant-numeric: tabular-nums; }\n")
  (emit b ".stat-sub { font-size: 11px; color: #64748b; margin-top: 2px; }\n")
  (emit b ".footprints { display: grid; gap: 14px; }\n")
  (emit b ".footprint-title { font-size: 13px; font-weight: 650; margin-bottom: 5px; }\n")
  (emit b ".bar { display: flex; height: 24px; border-radius: 6px; overflow: hidden; background: #e2e8f0; }\n")
  (emit b ".seg { display: block; height: 100%; min-width: 2px; }\n")
  (emit b ".legend { display: flex; flex-wrap: wrap; gap: 8px 16px; margin-top: 6px; font-size: 12px; }\n")
  (emit b ".legend-item i { display: inline-block; width: 10px; height: 10px; border-radius: 2px; margin-right: 5px; vertical-align: -1px; }\n")
  (emit b ".flame-wrap { overflow-x: auto; padding: 10px; }\n")
  (emit b ".flame { display: block; width: 100%; min-width: 720px; height: auto; }\n")
  (emit b ".frame rect { stroke: rgba(15, 23, 42, 0.25); stroke-width: 0.5; }\n")
  (emit b ".frame:hover rect { stroke: #fff; stroke-width: 1.5; }\n")
  (emit b ".frame text { fill: #fff; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; pointer-events: none; }\n")
  (emit b "table { border-collapse: collapse; width: 100%; background: #fff; border: 1px solid #e2e8f0; border-radius: 10px; overflow: hidden; font-size: 12px; }\n")
  (emit b "th, td { padding: 7px 9px; border-bottom: 1px solid #eef2f7; text-align: left; vertical-align: middle; }\n")
  (emit b "th { background: #f8fafc; font-weight: 650; color: #475569; white-space: nowrap; }\n")
  (emit b "th.sortable { cursor: pointer; user-select: none; }\n")
  (emit b "th.sortable:hover { background: #eef2f7; }\n")
  (emit b "th.sortable::after { content: \" ↕\"; color: #94a3b8; }\n")
  (emit b "tbody tr:hover { background: #f8fafc; }\n")
  (emit b "tbody tr:last-child td { border-bottom: 0; }\n")
  (emit b ".num { text-align: right; font-variant-numeric: tabular-nums; white-space: nowrap; }\n")
  (emit b ".path { margin-top: 2px; word-break: break-word; }\n")
  (emit b ".cellbar { position: relative; min-width: 112px; height: 18px; background: #f1f5f9; border-radius: 4px; overflow: hidden; text-align: right; }\n")
  (emit b ".cellbar i { position: absolute; left: 0; top: 0; bottom: 0; border-radius: 4px; }\n")
  (emit b ".cellbar span { position: relative; padding: 0 5px; font-variant-numeric: tabular-nums; }\n")
  (emit b ".toolbar { margin: 0 0 8px; }\n")
  (emit b ".filter { width: min(420px, 100%); padding: 8px 10px; border: 1px solid #cbd5e1; border-radius: 8px; font: inherit; font-size: 13px; }\n")
  (emit b ".table-wrap { overflow-x: auto; }\n")
  (emit b ".table-wrap table { min-width: 840px; }\n")
  (emit b ".tabs { display: flex; gap: 8px; margin: 0 0 16px; }\n")
  (emit b ".tabbtn {\n")
  (emit b "  border: 1px solid #cbd5e1; background: #fff; color: #0f172a; border-radius: 8px;\n")
  (emit b "  padding: 8px 16px; font: inherit; font-size: 13px; font-weight: 600; cursor: pointer;\n")
  (emit b "}\n")
  (emit b ".tabbtn.active { background: #0f172a; border-color: #0f172a; color: #fff; }\n")
  (emit b ".tabpane { display: none; }\n")
  (emit b ".tabpane.active { display: block; }\n")
  (emit b ".warn { background: #fef3c7; border: 1px solid #fde68a; color: #78350f; padding: 9px 12px; border-radius: 8px; font-size: 13px; }\n")
end

--@ buf void
emit-script b =
  (emit b "\n")
  (emit b "(function () {\n")
  (emit b "  const tabs = document.querySelectorAll('.tabbtn');\n")
  (emit b "  const panes = document.querySelectorAll('.tabpane');\n")
  (emit b "  tabs.forEach(btn => btn.addEventListener('click', () => {\n")
  (emit b "    tabs.forEach(b => b.classList.toggle('active', b === btn));\n")
  (emit b "    panes.forEach(p => p.classList.toggle('active', p.id === 'pane-' + btn.dataset.tab));\n")
  (emit b "  }));\n")
  (emit b "  document.querySelectorAll('table.sortable th').forEach(th => {\n")
  (emit b "    th.addEventListener('click', () => {\n")
  (emit b "      const table = th.closest('table');\n")
  (emit b "      const tbody = table.tBodies[0];\n")
  (emit b "      const idx = Array.from(th.parentNode.children).indexOf(th);\n")
  (emit b "      const rows = Array.from(tbody.rows);\n")
  (emit b "      const asc = th.dataset.dir !== 'asc';\n")
  (emit b "      th.dataset.dir = asc ? 'asc' : 'desc';\n")
  (emit b "      rows.sort((a, b) => {\n")
  (emit b "        const av = a.cells[idx].dataset.v ?? a.cells[idx].textContent.trim();\n")
  (emit b "        const bv = b.cells[idx].dataset.v ?? b.cells[idx].textContent.trim();\n")
  (emit b "        const an = Number(av), bn = Number(bv);\n")
  (emit b "        if (!Number.isNaN(an) && !Number.isNaN(bn)) return asc ? an - bn : bn - an;\n")
  (emit b "        return asc ? av.localeCompare(bv) : bv.localeCompare(av);\n")
  (emit b "      });\n")
  (emit b "      rows.forEach(row => tbody.appendChild(row));\n")
  (emit b "    });\n")
  (emit b "  });\n")
  (emit b "  const filter = document.getElementById('site-filter');\n")
  (emit b "  if (filter) {\n")
  (emit b "    filter.addEventListener('input', () => {\n")
  (emit b "      const needle = filter.value.toLowerCase();\n")
  (emit b "      document.querySelectorAll('#site-table tbody tr').forEach(row => {\n")
  (emit b "        row.style.display = row.textContent.toLowerCase().includes(needle) ? '' : 'none';\n")
  (emit b "      });\n")
  (emit b "    });\n")
  (emit b "  }\n")
  (emit b "})();\n")
end

--@ [] []u8 []u8 []u8 []u8 i32
run-cpu command envval cg-path log-path =
  b := (buf-new)
  (emit b "BAMM_PROFILE_OUT=")
  (emit b (shell-quote envval))
  (emit b " ")
  (emit b "valgrind --tool=callgrind --separate-callers=16 --separate-recs=6 ")
  (emit b (shell-quote (bytes.concat "--callgrind-out-file=" cg-path)))
  (emit b " ")
  (emit b (shell-quote (bytes.concat "--log-file=" log-path)))
  (emit b " --")
  mut i := 0
  while (< i (len command))
    (emit b " ")
    (emit b (shell-quote command[i]))
    i = (+ i 1)
  end
  (run-shell (buf-finish b))
end

--@ [] []u8 []u8 i32
run-mem command envval =
  b := (buf-new)
  (emit b "BAMM_PROFILE_OUT=")
  (emit b (shell-quote envval))
  mut i := 0
  while (< i (len command))
    (emit b " ")
    (emit b (shell-quote command[i]))
    i = (+ i 1)
  end
  (run-shell (buf-finish b))
end

--@ []u8 void
print-valgrind-tail log-data =
  trimmed := (bytes.trim log-data)
  if (> (len trimmed) 0)
    parts := (bytes.split trimmed '\n')
    start := if (> (len parts) 6) (- (len parts) 6) else (as u64 0) end
    b := (buf-new)
    (emit b "profile: valgrind log tail:\n")
    mut i := start
    while (< i (len parts))
      (emit b "  ")
      (emit b parts[i])
      (emit b "\n")
      i = (+ i 1)
    end
    (fs.write-stderr (buf-finish b))
    (noop)
  end
end

--@ []u8 []u8 []u8 void
fail-no-callgrind work cg-path log-path =
  b := (buf-new)
  (emit b "Callgrind did not produce a profile")
  match (fs.read-file log-path)
  .ok log-data
    if (> (len log-data) 0)
      start := if (> (len log-data) 2000) (- (len log-data) 2000) else (as u64 0) end
      (emit b "\n")
      (emit b log-data[start:(len log-data)])
    end
  .err _
    (noop)
  end
  (fail-work work (buf-finish b) 1)
end

--@ buf cli bool []u8 bool []u8 []u8 void
emit-page b cfg has-cpu cpu-body has-mem mem-body warn-text =
  (emit b "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>Monk profile report</title>\n<style>")
  (emit-css b)
  (emit b "</style>\n</head>\n<body>\n<main>\n<header>\n<h1>Monk profile report</h1>\n<div class=\"cmd\">")
  command-text := (bytes.join cfg.command " ")
  (emit-esc b command-text)
  (emit b "</div>\n</header>\n")
  if (> (len warn-text) 0)
    (emit b "<p class=\"warn\">")
    (emit-esc b warn-text)
    (emit b "</p>")
  end
  (emit b "\n")
  if (and has-cpu has-mem)
    (emit b "<nav class=\"tabs\"><button class=\"tabbtn active\" data-tab=\"cpu\">CPU hot paths</button><button class=\"tabbtn\" data-tab=\"mem\">Memory</button></nav>")
  end
  (emit b "\n")
  if has-cpu
    (emit b "<section id=\"pane-cpu\" class=\"tabpane active\"><h2>CPU hot paths</h2>")
    (emit b cpu-body)
    (emit b "</section>")
  end
  if has-mem
    if has-cpu
      (emit b "<section id=\"pane-mem\" class=\"tabpane\"><h2>Memory usage &amp; waste</h2>")
    else
      (emit b "<section id=\"pane-mem\" class=\"tabpane active\"><h2>Memory usage &amp; waste</h2>")
    end
    (emit b mem-body)
    (emit b "</section>")
  end
  (emit b "\n</main>\n<script>")
  (emit-script b)
  (emit b "</script>\n</body>\n</html>\n")
end

main =
  argv := args.argv
  argc := (len argv)
  if (<= argc 1)
    (fs.write-stderr usage-text)
    (process.exit 0)
  end
  if (or (bytes.equal argv[1] "-h") (bytes.equal argv[1] "--help"))
    (fs.write-stderr usage-text)
    (process.exit 0)
  end
  mode := argv[1]
  if (not (or (or (bytes.equal mode "cpu") (bytes.equal mode "mem")) (bytes.equal mode "all")))
    (fail (bytes.concat "expected mode cpu, mem, or all\n" usage-text) 2)
  end
  mut cfg := (new cli)
  cfg.mode = mode
  cfg.output = (new []u8 "monk-profile.html")
  cfg.command = (new [][]u8 0)
  cfg.has-command = false
  mut i := 2
  mut parsing := true
  while (and parsing (< i argc))
    arg := argv[i]
    if (bytes.equal arg "--")
      if (>= (+ i 1) argc)
        (fail (bytes.concat "missing command after --\n" usage-text) 2)
      end
      cfg.command = argv[(+ i 1):argc]
      cfg.has-command = true
      parsing = false
    else if (or (bytes.equal arg "-o") (bytes.equal arg "--output"))
      i = (+ i 1)
      if (>= i argc)
        (fail (bytes.concat "missing value for " arg) 2)
      end
      cfg.output = argv[i]
      i = (+ i 1)
    else if (bytes.starts-with arg "--output=")
      cfg.output = arg[9:(len arg)]
      i = (+ i 1)
    else if (or (bytes.equal arg "-h") (bytes.equal arg "--help"))
      (fs.write-stderr usage-text)
      (process.exit 0)
    else
      (fail (bytes.concat (bytes.concat "unknown option " arg) (bytes.concat "\n" usage-text)) 2)
    end
  end
  if (not cfg.has-command)
    (fail (bytes.concat "missing command after --\n" usage-text) 2)
  end

  if (or (bytes.equal mode "cpu") (bytes.equal mode "all"))
    if (not (command-exists "valgrind"))
      (fail "valgrind is required for CPU profiling" 127)
    end
  end

  tmp0 := (env.get "TMPDIR") or "/tmp"
  tmp := if (> (len tmp0) 0) tmp0 else "/tmp" end
  pid := (c-getpid)
  work := (path.join tmp (format "monk-profile-{}" pid))
  (make-dir work)
  cg-path := (path.join work "callgrind.out")
  log-path := (path.join work "callgrind.log")
  tsv-path := (path.join work "mem.tsv")

  cpu-buf := (buf-new)
  mem-buf := (buf-new)
  warn-buf := (buf-new)
  mut has-cpu := false
  mut has-mem := false
  mut exit-code := 0

  if (or (bytes.equal mode "cpu") (bytes.equal mode "all"))
    region cpu-phase
      (ignore-remove cg-path)
      (ignore-remove log-path)
      if (bytes.equal mode "all")
        (ignore-remove tsv-path)
      end
      envval := if (bytes.equal mode "all")
        tsv-path
      else
        (new []u8 "/dev/null")
      end
      rc := (run-cpu cfg.command envval cg-path log-path)
      if (not= rc 0)
        exit-code = rc
        (emit warn-buf (format "Command exited with status {}." rc))
        match (fs.read-file log-path)
        .ok log-data
          (print-valgrind-tail log-data)
        .err _
          (noop)
        end
      end
      match (fs.read-file cg-path)
      .ok cg-data
        if (= (len cg-data) 0)
          (fail-no-callgrind work cg-path log-path)
        else
          tree := (cg-tree-new)
          if (parse-callgrind tree cg-data)
            stat := (build-cpu-stat tree)
            total := tree.nodes[0].cost
            (emit-cpu-section cpu-buf tree stat total)
            has-cpu = true
          else
            (fail-work work (bytes.concat "no Callgrind cost records in " cg-path) 1)
          end
        end
      .err _
        (fail-no-callgrind work cg-path log-path)
      end
    end
  end

  if (bytes.equal mode "mem")
    region mem-phase
      if (not (command-exists cfg.command[0]))
        (fail-work work (bytes.concat "command not found: " cfg.command[0]) 127)
      end
      (ignore-remove tsv-path)
      rc := (run-mem cfg.command tsv-path)
      if (not= rc 0)
        exit-code = rc
        (emit warn-buf (format "Command exited with status {}." rc))
      end
      match (fs.read-file tsv-path)
      .ok tsv-data
        if (> (len tsv-data) 0)
          d := (mem-data-new)
          if (parse-mem-data d tsv-data)
            (emit-mem-section mem-buf d)
            has-mem = true
          else
            (fail-work work (bytes.concat "memory profile is malformed: " tsv-path) 1)
          end
        else
          (fail-work work "no memory profile written to BAMM_PROFILE_OUT; build the program with `monk --profile` and let it exit normally" 1)
        end
      .err _
        (fail-work work "no memory profile written to BAMM_PROFILE_OUT; build the program with `monk --profile` and let it exit normally" 1)
      end
    end
  end

  if (bytes.equal mode "all")
    mut got-mem := false
    region all-mem-phase
      match (fs.read-file tsv-path)
      .ok tsv-data
        if (> (len tsv-data) 0)
          d := (mem-data-new)
          if (parse-mem-data d tsv-data)
            (emit-mem-section mem-buf d)
            got-mem = true
          else
            (fail-work work (bytes.concat "memory profile is malformed: " tsv-path) 1)
          end
        end
      .err _
        (noop)
      end
    end
    if got-mem
      has-mem = true
    else
      (emit mem-buf "<p class=\"warn\">No memory profile was written. Build the program with <code>monk --profile</code> to collect allocation-site data.</p>")
      has-mem = true
      (fs.write-stderr "profile: no memory profile written; build with `monk --profile` for memory data\n")
      (noop)
    end
  end

  outdir := (path.dirname cfg.output)
  (make-dir outdir)
  page := (buf-new)
  cpu-html := (buf-finish cpu-buf)
  mem-html := (buf-finish mem-buf)
  warn-html := (buf-finish warn-buf)
  (emit-page page cfg has-cpu cpu-html has-mem mem-html warn-html)
  match (fs.write-file cfg.output (buf-finish page))
  .ok _
    (noop)
  .err _
    (fail-work work (bytes.concat "cannot write " cfg.output) 1)
  end
  (println "wrote {}" cfg.output)
  (cleanup-work work)
  (process.exit exit-code)
end
