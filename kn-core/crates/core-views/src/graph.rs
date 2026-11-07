//! The source dependency graph (spec p2/29 → Control reads): every filter, record id and
//! formula-input edge, hidden branches included. A cycle is an error in a draft too.

use std::collections::{BTreeMap, BTreeSet};

/// Whether `edges` (source to the source it reads) hold a cycle.
pub(crate) fn has_cycle(edges: &[(String, String)]) -> bool {
    let mut next: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (from, to) in edges {
        next.entry(from).or_default().push(to);
    }
    let mut done = BTreeSet::new();
    for start in next.keys().copied() {
        // An explicit stack: a definition's depth is the author's.
        let mut path = BTreeSet::from([start]);
        let mut stack = vec![(start, 0_usize)];
        while let Some((node, index)) = stack.pop() {
            let Some(target) = next.get(node).and_then(|list| list.get(index)).copied() else {
                path.remove(node);
                done.insert(node);
                continue;
            };
            stack.push((node, index + 1));
            if path.contains(target) {
                return true;
            }
            if !done.contains(target) {
                path.insert(target);
                stack.push((target, 0));
            }
        }
    }
    false
}
