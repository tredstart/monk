use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    Param(usize),   // the argument itself
    Inside(usize),  // anything loaded out of the argument
    Local,          // allocated by this function, in the caller's current region
    Storage(usize), // allocated in the argument's owned storage
    Main,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub stores: BTreeSet<(Origin, Origin)>, // (destination, value)
    pub fresh_stores: BTreeSet<(Origin, Origin)>, // fresh value paths into (destination, value)
    pub region_stores: BTreeSet<(Origin, Origin)>, // region-backed value paths into (destination, value)
    pub returns: BTreeSet<Origin>, // region-backed returns
    pub fresh_returns: BTreeSet<Origin>, // fresh literal returns
    // Allocation effects include slice growth even when no handles are stored.
    pub allocates: BTreeSet<Origin>,
    pub allocates_named: BTreeSet<String>,
    // Parameter, destination (None for a private region), and deep flag.
    pub moves: BTreeSet<(usize, Option<String>, bool)>,
    pub invalidates: BTreeSet<usize>,
}

impl Summary {
    pub fn union(&mut self, other: &Summary) {
        self.stores.extend(other.stores.iter().copied());
        self.fresh_stores
            .extend(other.fresh_stores.iter().copied());
        self.region_stores
            .extend(other.region_stores.iter().copied());
        self.returns.extend(other.returns.iter().copied());
        self.fresh_returns
            .extend(other.fresh_returns.iter().copied());
        self.allocates.extend(other.allocates.iter().copied());
        self.allocates_named
            .extend(other.allocates_named.iter().cloned());
        self.moves.extend(other.moves.iter().cloned());
        self.invalidates.extend(other.invalidates.iter().copied());
    }

    pub fn add_store(&mut self, dest: Origin, value: Origin) {
        if dest != Origin::Local || value != Origin::Local {
            self.stores.insert((dest, value));
            self.region_stores.insert((dest, value));
        }
    }

    pub fn add_fresh_store(&mut self, dest: Origin, value: Origin) {
        if dest != Origin::Local || value != Origin::Local {
            self.stores.insert((dest, value));
            self.fresh_stores.insert((dest, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check_typed, parse};

    fn summary(src: &str, name: &str) -> Summary {
        let program = parse(src).expect("parse");
        let checked = check_typed(&program).expect("check");
        checked.values[name]
            .sig
            .as_ref()
            .expect("signature")
            .summary
            .clone()
    }

    const NODE: &str = r#"
type node =
  name []u8
  next (option node)
end
"#;

    #[test]
    fn direct_store_between_params() {
        let summary = summary(
            &format!(
                r#"{NODE}
--@ node node void
put x y =
  x.next = (.some y)
end
"#
            ),
            "put",
        );
        assert_eq!(
            summary.stores,
            BTreeSet::from([(Origin::Param(0), Origin::Param(1))])
        );
        assert!(summary.returns.is_empty());
        assert!(summary.invalidates.is_empty());
    }

    #[test]
    fn wrapper_around_direct_store() {
        let summary = summary(
            &format!(
                r#"{NODE}
--@ node node void
put x y =
  x.next = (.some y)
end

--@ node node void
wrapper a b =
  (put a b)
end
"#
            ),
            "wrapper",
        );
        assert_eq!(
            summary.stores,
            BTreeSet::from([(Origin::Param(0), Origin::Param(1))])
        );
    }

    #[test]
    fn fresh_node_stored_into_param() {
        let summary = summary(
            &format!(
                r#"{NODE}
--@ node void
fill x =
  mut fresh := (new node)
  x.next = (.some fresh)
end
"#
            ),
            "fill",
        );
        assert_eq!(
            summary.stores,
            BTreeSet::from([(Origin::Param(0), Origin::Local)])
        );
    }

    #[test]
    fn getter_returns_inside_param() {
        let summary = summary(
            &format!(
                r#"{NODE}
--@ node (option node)
next-of h =
  h.next
end
"#
            ),
            "next-of",
        );
        assert_eq!(summary.returns, BTreeSet::from([Origin::Inside(0)]));
    }

    #[test]
    fn returns_head_of_owning_param() {
        let summary = summary(
            &format!(
                r#"{NODE}
type (owning list) =
  head (option node)
end

--@ list (option node)
first l =
  l.head
end
"#
            ),
            "first",
        );
        assert_eq!(summary.returns, BTreeSet::from([Origin::Inside(0)]));
    }

    #[test]
    fn recursive_function_converges() {
        let summary = summary(
            &format!(
                r#"{NODE}
--@ node node void
chain a b =
  a.next = (.some b)
  (chain a b)
end
"#
            ),
            "chain",
        );
        assert_eq!(
            summary.stores,
            BTreeSet::from([(Origin::Param(0), Origin::Param(1))])
        );
    }

    const POINT_BOX: &str = r#"
type point =
  x i32
end

type box =
  p point
end
"#;

    #[test]
    fn fresh_constructor_return() {
        let summary = summary(
            &format!(
                r#"{POINT_BOX}
--@ i32 point
mk i =
  (point i)
end
"#
            ),
            "mk",
        );
        assert_eq!(summary.fresh_returns, BTreeSet::from([Origin::Local]));
        assert!(summary.returns.is_empty());
    }

    #[test]
    fn new_return_stays_region_backed() {
        let summary = summary(
            &format!(
                r#"{POINT_BOX}
--@ point
mk-new =
  (new point 1)
end
"#
            ),
            "mk-new",
        );
        assert_eq!(summary.returns, BTreeSet::from([Origin::Local]));
        assert!(summary.fresh_returns.is_empty());
    }

    #[test]
    fn wrapper_preserves_fresh_return() {
        let summary = summary(
            &format!(
                r#"{POINT_BOX}
--@ i32 point
mk i =
  (point i)
end

--@ i32 point
wrap i =
  (mk i)
end
"#
            ),
            "wrap",
        );
        assert_eq!(summary.fresh_returns, BTreeSet::from([Origin::Local]));
        assert!(summary.returns.is_empty());
    }

    #[test]
    fn mixed_returns_record_both_kinds() {
        let summary = summary(
            &format!(
                r#"{POINT_BOX}
--@ i32 point
mk-mixed i =
  if true
    (point i)
  else
    mut p := (new point i)
    p
  end
end
"#
            ),
            "mk-mixed",
        );
        assert_eq!(summary.fresh_returns, BTreeSet::from([Origin::Local]));
        assert_eq!(summary.returns, BTreeSet::from([Origin::Local]));
    }

    #[test]
    fn fresh_constructor_store_is_marked_fresh() {
        let summary = summary(
            &format!(
                r#"{POINT_BOX}
--@ box void
stash b =
  b.p = (point 1)
end
"#
            ),
            "stash",
        );
        let pair = (Origin::Param(0), Origin::Local);
        assert_eq!(summary.fresh_stores, BTreeSet::from([pair]));
        assert_eq!(summary.stores, BTreeSet::from([pair]));
        assert!(summary.region_stores.is_empty());
    }

    #[test]
    fn new_store_is_marked_region_backed() {
        let summary = summary(
            &format!(
                r#"{POINT_BOX}
--@ box void
stash b =
  p := (new point 1)
  b.p = p
end
"#
            ),
            "stash",
        );
        let pair = (Origin::Param(0), Origin::Local);
        assert_eq!(summary.region_stores, BTreeSet::from([pair]));
        assert_eq!(summary.stores, BTreeSet::from([pair]));
        assert!(summary.fresh_stores.is_empty());
    }

    #[test]
    fn mixed_return_store_records_both_kinds() {
        let summary = summary(
            &format!(
                r#"{POINT_BOX}
--@ i32 point
mk-mixed i =
  if true
    (point i)
  else
    mut p := (new point i)
    p
  end
end

--@ box void
stash b =
  b.p = (mk-mixed 1)
end
"#
            ),
            "stash",
        );
        let pair = (Origin::Param(0), Origin::Local);
        assert_eq!(summary.fresh_stores, BTreeSet::from([pair]));
        assert_eq!(summary.region_stores, BTreeSet::from([pair]));
        assert_eq!(summary.stores, BTreeSet::from([pair]));
    }
}
