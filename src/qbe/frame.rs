// Functions can call code whose result layout is not known yet. Record the
// size dependencies during lowering and resolve them before writing QBE.
// Sibling values need disjoint storage (sum), exclusive arms share it (max).
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Size {
    Fixed(u64),
    Node(usize),
}

impl Default for Size {
    fn default() -> Self {
        Self::Fixed(0)
    }
}

impl Size {
    pub(super) fn get(self, sizes: &[u64]) -> u64 {
        match self {
            Self::Fixed(n) => n,
            Self::Node(i) => sizes[i],
        }
    }
}

enum Op {
    Sum([Size; 2]),
    Max(Vec<Size>),
}

#[derive(Default)]
pub(super) struct Frames {
    ops: Vec<Op>,
    results: HashMap<String, usize>,
}

impl Frames {
    fn push(&mut self, op: Op) -> Size {
        let id = self.ops.len();
        self.ops.push(op);
        Size::Node(id)
    }

    // One node per callee, even for calls discovered before its definition.
    fn result(&mut self, key: String) -> usize {
        *self.results.entry(key).or_insert_with(|| {
            let id = self.ops.len();
            self.ops.push(Op::Max(Vec::new()));
            id
        })
    }

    pub(super) fn call(&mut self, key: String) -> Size {
        Size::Node(self.result(key))
    }

    pub(super) fn sum(&mut self, a: Size, b: Size) -> Size {
        match (a, b) {
            (Size::Fixed(0), _) => b,
            (_, Size::Fixed(0)) => a,
            _ => self.push(Op::Sum([a, b])),
        }
    }

    pub(super) fn max(&mut self, a: Size, b: Size) -> Size {
        match (a, b) {
            (Size::Fixed(0), _) => b,
            (_, Size::Fixed(0)) => a,
            _ if a == b => a,
            _ => self.push(Op::Max(vec![a, b])),
        }
    }

    pub(super) fn define(&mut self, symbol: &str, ty: String, size: Size) {
        // A direct call has one definition. Indirect calls reserve space
        // for the largest possible result of the given return type.
        for key in [symbol.to_owned(), ty] {
            let id = self.result(key);
            let Op::Max(results) = &mut self.ops[id] else {
                unreachable!()
            };
            results.push(size);
        }
    }

    pub(super) fn resolve(&self) -> Result<Vec<u64>, String> {
        let n = self.ops.len();
        let mut users = vec![Vec::new(); n];
        for (i, op) in self.ops.iter().enumerate() {
            let inputs: &[Size] = match op {
                Op::Max(arms) => arms,
                Op::Sum(pair) => pair,
            };
            for &input in inputs {
                if let Size::Node(id) = input {
                    users[id].push(i);
                }
            }
        }
        let mut sizes = vec![0; n];
        let mut pending: Vec<_> = (0..n).collect();
        let mut queued = vec![true; n];
        let mut next = Vec::new();
        // Changes only need to travel along simple paths. Growth after n
        // rounds means a recursive cycle adds storage on every traversal.
        for _ in 0..=n {
            for i in pending.drain(..) {
                queued[i] = false;
                let bytes = match &self.ops[i] {
                    Op::Sum([a, b]) => a.get(&sizes) + b.get(&sizes),
                    Op::Max(arms) => arms.iter().map(|s| s.get(&sizes)).max().unwrap_or(0),
                };
                if bytes > i32::MAX as u64 {
                    return Err("result is too large for a QBE frame".into());
                }
                if sizes[i] != bytes {
                    sizes[i] = bytes;
                    for &user in &users[i] {
                        if !queued[user] {
                            queued[user] = true;
                            next.push(user);
                        }
                    }
                }
            }
            if next.is_empty() {
                return Ok(sizes);
            }
            std::mem::swap(&mut pending, &mut next);
        }
        Err("unbounded stack result in recursive call; use `new`".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_forwarding_shares_space_but_recursive_growth_fails() {
        let mut frames = Frames::default();
        let caller = frames.call("a".into());
        let callee = frames.call("b".into());
        let branch = frames.max(callee, Size::Fixed(96));
        frames.define("a", "point".into(), branch);
        frames.define("b", "point".into(), caller);
        let sizes = frames.resolve().unwrap();
        assert_eq!(caller.get(&sizes), 96);
        assert_eq!(callee.get(&sizes), 96);

        let mut frames = Frames::default();
        let tail = frames.call("list".into());
        let node = frames.sum(Size::Fixed(104), tail);
        frames.define("list", "node".into(), node);
        assert!(
            frames
                .resolve()
                .unwrap_err()
                .contains("unbounded stack result")
        );
    }
}
