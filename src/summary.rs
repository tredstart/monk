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
    pub fresh_stores: BTreeSet<(Origin, Origin)>, // inline fresh stores into (destination, value)
    pub returns: BTreeSet<Origin>,
    pub invalidates: BTreeSet<usize>,
}

impl Summary {
    pub fn union(&mut self, other: &Summary) {
        self.stores.extend(other.stores.iter().copied());
        self.fresh_stores
            .extend(other.fresh_stores.iter().copied());
        self.returns.extend(other.returns.iter().copied());
        self.invalidates.extend(other.invalidates.iter().copied());
    }

    pub fn add_store(&mut self, dest: Origin, value: Origin) {
        if dest != Origin::Local || value != Origin::Local {
            self.stores.insert((dest, value));
        }
    }

    pub fn add_fresh_store(&mut self, dest: Origin, value: Origin) {
        if dest != Origin::Local || value != Origin::Local {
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
}
