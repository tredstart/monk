use monk::{check, parse};

const PRE: &str = r#"
type node =
  name []u8
  next (option node)
end

type (owning list) =
  head (option node)
end

--@ node node void
put x y =
  x.next = (.some y)
end
"#;

fn errors(body: &str) -> Vec<String> {
    let src = format!("{PRE}\n{body}\n");
    let program = parse(&src).expect("parse");
    check(&program).into_iter().map(|e| e.message).collect()
}

fn rejects(body: &str) {
    assert!(!errors(body).is_empty(), "unsound program was accepted");
}

fn accepts(body: &str) {
    assert_eq!(errors(body), Vec::<String>::new());
}

#[test]
fn local_passed_to_storing_callee() {
    rejects(r#"
--@ node void
outer x =
  mut fresh := (new node)
  (put x fresh)
end

main =
  region long
    mut o := (new node)
    region short
      (outer o)
    end
  end
end"#);
}

#[test]
fn write_through_returned_handle() {
    rejects(r#"
--@ node (option node)
next-of h =
  h.next
end

main =
  region long
    mut m := (new node)
    region short
      mut h := (new node)
      h.next = (.some m)
      mut x := (new node)
      match (next-of h)
      .some a
        a.next = (.some x)
      .none
        (puts "n")
      end
    end
  end
end"#);
}

#[test]
fn returned_head_outlives_invalidate() {
    rejects(r#"
--@ list (option node)
first l =
  l.head
end

main =
  mut l := (new list)
  using l
    mut n := (new node)
    n.name = "a"
  end
  l.head = (.some n)
  got := (first l)
  (invalidate l)
  match got
  .some a
    (puts a.name)
  .none
    (puts "n")
  end
end"#);
}

#[test]
fn self_cycle_made_by_call() {
    rejects(r#"
main =
  region long
    mut keep := (new node)
    region short
      mut v := (new node)
      (put v v)
      mut c := (clone v long)
      match c.next
      .some a
        keep.next = (.some a)
      .none
        (puts "n")
      end
      (invalidate c)
    end
  end
end"#);
}

#[test]
fn legal_short_points_at_long() {
    accepts(r#"
main =
  region long
    mut o := (new node)
    region short
      mut x := (new node)
      (put x o)
    end
  end
end"#);
}

#[test]
fn legal_cycle_in_one_region() {
    accepts(r#"
main =
  mut a := (new node)
  mut b := (new node)
  (put a b)
  (put b a)
end"#);
}

#[test]
fn load_after_direct_store_uses_stored_origin() {
    rejects(r#"
--@ node node void
f v0 v1 =
  v0.next = (.some v1)
  match v0.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (puts "-")
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn load_after_callee_store_uses_stored_origin() {
    rejects(r#"
--@ node (option node)
next-of h =
  h.next
end

--@ node node void
f v0 v1 =
  v0.next = (.some v1)
  match (next-of v0)
  .some v
    v.name = (new []u8 "zz")
  .none
    (puts "-")
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn load_after_put_uses_stored_origin() {
    rejects(r#"
--@ node node void
f v0 v1 =
  (put v0 v1)
  match v0.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (puts "-")
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn loop_load_before_store_uses_stored_origin() {
    rejects(r#"
--@ node node void
f v0 v1 =
  mut done := false
  while (not done)
    match v0.next
    .some v
      v.name = (new []u8 "zz")
    .none
      (puts "-")
    end
    v0.next = (.some v1)
    done = true
  end
end

main =
  mut long := (new node)
  region short
    mut s := (new node)
    (f s long)
  end
end"#);
}

#[test]
fn legal_store_into_stored_origin_in_same_region() {
    accepts(r#"
--@ node node void
f v0 v1 =
  v0.next = (.some v1)
  match v0.next
  .some v
    v.name = (new []u8 "zz")
  .none
    (puts "-")
  end
end

main =
  region same
    mut long := (new node)
    mut s := (new node)
    (f s long)
  end
end"#);
}
