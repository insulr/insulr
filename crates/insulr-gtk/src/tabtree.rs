//! Tree-style tab order, as Firefox's Tree Style Tab keeps it: tabs in
//! depth-first order, so a tab's children follow it, each with its own
//! children right after it. These functions take the tabs in order; the
//! browser pane keeps each tab's node on its `adw::TabPage`.

use std::collections::HashMap;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    pub id: u64,
    pub parent: Option<u64>,
}

/// Where a new tab goes, relative to the tab at an index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    End,
    ChildOf(usize),
    SiblingOf(usize),
}

/// The position for a new tab and its parent: after the last tab of the
/// reference tab's subtree, under that tab (a child) or under its parent
/// (a sibling). Other new tabs go last, at the top level.
pub fn place(nodes: &[Node], place: Place) -> (usize, Option<u64>) {
    match place {
        Place::ChildOf(i) if i < nodes.len() => (subtree_end(nodes, i), Some(nodes[i].id)),
        Place::SiblingOf(i) if i < nodes.len() => (subtree_end(nodes, i), nodes[i].parent),
        _ => (nodes.len(), None),
    }
}

/// How many ancestors `nodes[i]` has among `nodes`.
pub fn depth(nodes: &[Node], i: usize) -> usize {
    let mut depth = 0;
    let mut parent = nodes[i].parent;
    while let Some(id) = parent {
        let Some(node) = nodes.iter().find(|n| n.id == id) else { break };
        depth += 1;
        // A cycle can't come from these functions, but don't hang on one.
        if depth > nodes.len() {
            break;
        }
        parent = node.parent;
    }
    depth
}

/// For each of `nodes`, the place among them of the one it's under, if
/// it's under one.
pub fn parents(nodes: &[Node]) -> Vec<Option<usize>> {
    let places: HashMap<u64, usize> = nodes.iter().enumerate().map(|(i, node)| (node.id, i)).collect();
    nodes.iter().map(|node| places.get(&node.parent?).copied()).collect()
}

/// How many ancestors each of `nodes` has among them, as `depth` counts
/// one's, without a search for each tab's parent.
pub fn depths(nodes: &[Node]) -> Vec<usize> {
    let mut depths = Vec::with_capacity(nodes.len());
    for (i, parent) in parents(nodes).into_iter().enumerate() {
        depths.push(match parent {
            None => 0,
            Some(parent) if parent < i => depths[parent] + 1,
            // Not in the tree's order, as while a tab moves.
            Some(_) => depth(nodes, i),
        });
    }
    depths
}

/// One past the last tab in `nodes[i]`'s subtree.
pub fn subtree_end(nodes: &[Node], i: usize) -> usize {
    let d = depth(nodes, i);
    (i + 1..nodes.len()).find(|&j| depth(nodes, j) <= d).unwrap_or(nodes.len())
}

/// After `closed` has gone from `nodes`: its children move up one level,
/// to its parent. They already follow that parent's other children, so the
/// order stays as it is.
pub fn adopt(nodes: &mut [Node], closed: Node) {
    for node in nodes.iter_mut().filter(|n| n.parent == Some(closed.id)) {
        node.parent = closed.parent;
    }
}

/// Makes the tree agree with the order again after a tab was dragged
/// elsewhere. A tab's parent must be the tab before it or one of that tab's
/// ancestors; a tab whose parent isn't moves up until it is, or to the top,
/// as do tabs that are under each other in a ring.
pub fn normalize(nodes: &mut [Node]) {
    for i in 0..nodes.len() {
        let allowed: Vec<u64> = match i {
            0 => Vec::new(),
            _ => std::iter::successors(Some(nodes[i - 1]), |n| {
                n.parent.and_then(|p| nodes[..i - 1].iter().copied().find(|m| m.id == p))
            })
            .map(|n| n.id)
            .collect(),
        };
        nodes[i].parent = std::iter::successors(nodes[i].parent, |id| nodes.iter().find(|n| n.id == *id)?.parent)
            .take(nodes.len())
            .find(|id| allowed.contains(id));
    }
}

/// The places from the first tab that isn't the same in `from` and `to` to
/// after the last, in each.
pub fn changed<T: PartialEq>(from: &[T], to: &[T]) -> (Range<usize>, Range<usize>) {
    let start = from.iter().zip(to).take_while(|(a, b)| a == b).count();
    let same = from[start..].iter().rev().zip(to[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    (start..from.len() - same, start..to.len() - same)
}

/// Where a dragged tab goes, relative to the tab at an index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drop {
    /// Just above it, beside it in the tree.
    Before(usize),
    /// Just below it: its first child when it has children, else beside
    /// it.
    After(usize),
    /// Under it, as its last child.
    Into(usize),
    /// Last, at the top level.
    End,
}

/// The tabs after the tab at `from` moves to `to` with its subtree: its
/// descendants keep their places under it. `None` when `to` is in that
/// subtree.
pub fn move_subtree(nodes: &[Node], from: usize, to: Drop) -> Option<Vec<Node>> {
    let moved = from..subtree_end(nodes, from);
    let target = match to {
        Drop::Before(t) | Drop::After(t) | Drop::Into(t) => Some(t),
        Drop::End => None,
    };
    if target.is_some_and(|t| moved.contains(&t) || t >= nodes.len()) {
        return None;
    }
    let mut rest: Vec<Node> = nodes.iter().enumerate().filter(|(i, _)| !moved.contains(i)).map(|(_, n)| *n).collect();
    let at = |t: usize| rest.iter().position(|n| n.id == nodes[t].id).expect("not moved");
    let (position, parent) = match to {
        Drop::Before(t) => (at(t), nodes[t].parent),
        Drop::After(t) if rest.iter().any(|n| n.parent == Some(nodes[t].id)) => (at(t) + 1, Some(nodes[t].id)),
        Drop::After(t) => (at(t) + 1, nodes[t].parent),
        Drop::Into(t) => (subtree_end(&rest, at(t)), Some(nodes[t].id)),
        Drop::End => (rest.len(), None),
    };
    let mut subtree = nodes[moved].to_vec();
    subtree[0].parent = parent;
    rest.splice(position..position, subtree);
    normalize(&mut rest);
    Some(rest)
}

/// A move of a tab from the keyboard. The tabs under it go with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Above the tab before it among its siblings.
    Up,
    /// Below the tab after it among its siblings.
    Down,
    /// Under the tab before it among its siblings, as its last child.
    In,
    /// Out from under its parent, to just after the parent's subtree.
    Out,
}

/// The tabs after the tab at `i` takes `step`, or `None` when it can't,
/// such as up from its parent's first child.
pub fn step(nodes: &[Node], i: usize, step: Step) -> Option<Vec<Node>> {
    let parent = nodes.get(i)?.parent;
    let before = (0..i).rev().take_while(|&j| Some(nodes[j].id) != parent).find(|&j| nodes[j].parent == parent);
    let end = subtree_end(nodes, i);
    let after = (end < nodes.len() && nodes[end].parent == parent).then_some(end);
    match step {
        Step::Up => move_subtree(nodes, i, Drop::Before(before?)),
        // The tab after it goes above it instead.
        Step::Down => move_subtree(nodes, after?, Drop::Before(i)),
        // It follows that tab's subtree already.
        Step::In => {
            let mut nodes = nodes.to_vec();
            nodes[i].parent = Some(nodes[before?].id);
            Some(nodes)
        }
        Step::Out => {
            let p = (0..i).rev().find(|&j| Some(nodes[j].id) == parent)?;
            let moved = i..end;
            let mut rest: Vec<Node> =
                nodes.iter().enumerate().filter(|(j, _)| !moved.contains(j)).map(|(_, n)| *n).collect();
            let position = subtree_end(&rest, rest.iter().position(|n| n.id == nodes[p].id)?);
            let mut subtree = nodes[moved].to_vec();
            subtree[0].parent = nodes[p].parent;
            rest.splice(position..position, subtree);
            Some(rest)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: u64, parent: Option<u64>) -> Node {
        Node { id, parent }
    }

    /// 1
    ///   2
    ///     3
    ///   4
    /// 5
    fn tree() -> Vec<Node> {
        vec![n(1, None), n(2, Some(1)), n(3, Some(2)), n(4, Some(1)), n(5, None)]
    }

    #[test]
    fn depths_and_subtrees() {
        let t = tree();
        assert_eq!(depths(&t), [0, 1, 2, 1, 0]);
        // a parent after its tab, and one that has gone
        let unordered = [n(3, Some(2)), n(2, Some(1)), n(1, None), n(4, Some(9))];
        assert_eq!(depths(&unordered), [2, 1, 0, 0]);
        assert_eq!(subtree_end(&t, 0), 4);
        assert_eq!(subtree_end(&t, 1), 3);
        assert_eq!(subtree_end(&t, 2), 3);
        assert_eq!(subtree_end(&t, 4), 5);
    }

    #[test]
    fn children_and_siblings_go_after_the_subtree() {
        let t = tree();
        // a child of 1 goes after its last descendant, 4
        assert_eq!(place(&t, Place::ChildOf(0)), (4, Some(1)));
        // a child of 2 goes after 3
        assert_eq!(place(&t, Place::ChildOf(1)), (3, Some(2)));
        // a sibling of 2 goes after 2's subtree, under 1
        assert_eq!(place(&t, Place::SiblingOf(1)), (3, Some(1)));
        // a sibling of a top-level tab stays at the top level
        assert_eq!(place(&t, Place::SiblingOf(0)), (4, None));
        assert_eq!(place(&t, Place::ChildOf(4)), (5, Some(5)));
        assert_eq!(place(&t, Place::End), (5, None));
        assert_eq!(place(&[], Place::ChildOf(0)), (0, None));

        // inserting keeps the order depth-first
        let mut t = tree();
        let (at, parent) = place(&t, Place::ChildOf(0));
        t.insert(at, n(6, parent));
        assert_eq!(depths(&t), [0, 1, 2, 1, 1, 0]);
    }

    #[test]
    fn closing_a_parent_moves_its_children_up() {
        let mut t = tree();
        let closed = t.remove(1);
        adopt(&mut t, closed);
        // 3 now sits under 1, next to 4
        assert_eq!(t, [n(1, None), n(3, Some(1)), n(4, Some(1)), n(5, None)]);
        assert_eq!(depths(&t), [0, 1, 1, 0]);

        let mut t = tree();
        let closed = t.remove(0);
        adopt(&mut t, closed);
        // 2 and 4 become top-level; 3 stays under 2
        assert_eq!(t, [n(2, None), n(3, Some(2)), n(4, None), n(5, None)]);
        assert_eq!(depths(&t), [0, 1, 0, 0]);
    }

    #[test]
    fn only_what_lies_between_moved_tabs_changes() {
        assert_eq!(changed(&[1, 2, 3, 4, 5], &[1, 3, 2, 4, 5]), (1..3, 1..3));
        assert_eq!(changed(&[1, 2, 3, 4, 5], &[1, 5, 2, 3, 4]), (1..5, 1..5));
        assert_eq!(changed(&[1, 2, 3], &[1, 2, 3]), (3..3, 3..3));
        assert_eq!(changed(&[1, 1, 2], &[1, 2]), (1..2, 1..1));
        assert_eq!(changed(&[], &[1, 2]), (0..0, 0..2));
    }

    #[test]
    fn dragged_tabs_take_their_subtrees() {
        let ids = |t: &[Node]| t.iter().map(|n| (n.id, n.parent)).collect::<Vec<_>>();
        // 2 (with 3) before 1: both at the top, 3 still under 2
        let t = move_subtree(&tree(), 1, Drop::Before(0)).unwrap();
        assert_eq!(ids(&t), [(2, None), (3, Some(2)), (1, None), (4, Some(1)), (5, None)]);
        // 5 into 2: after 3, under 2
        let t = move_subtree(&tree(), 4, Drop::Into(1)).unwrap();
        assert_eq!(ids(&t), [(1, None), (2, Some(1)), (3, Some(2)), (5, Some(2)), (4, Some(1))]);
        // 5 just below 1, which has children: its first child
        let t = move_subtree(&tree(), 4, Drop::After(0)).unwrap();
        assert_eq!(ids(&t), [(1, None), (5, Some(1)), (2, Some(1)), (3, Some(2)), (4, Some(1))]);
        // 4 just below 5, which has none: beside it
        let t = move_subtree(&tree(), 3, Drop::After(4)).unwrap();
        assert_eq!(ids(&t), [(1, None), (2, Some(1)), (3, Some(2)), (5, None), (4, None)]);
        // 1 to the end takes everything under it
        let t = move_subtree(&tree(), 0, Drop::End).unwrap();
        assert_eq!(ids(&t), [(5, None), (1, None), (2, Some(1)), (3, Some(2)), (4, Some(1))]);
        // a tab can't go into its own subtree
        assert_eq!(move_subtree(&tree(), 0, Drop::Into(2)), None);
        assert_eq!(move_subtree(&tree(), 1, Drop::Before(1)), None);
    }

    #[test]
    fn keyboard_steps_keep_subtrees() {
        let ids = |t: &[Node]| t.iter().map(|n| (n.id, n.parent)).collect::<Vec<_>>();
        // 4 up past 2, which takes 3 along below it
        let t = step(&tree(), 3, Step::Up).unwrap();
        assert_eq!(ids(&t), [(1, None), (4, Some(1)), (2, Some(1)), (3, Some(2)), (5, None)]);
        // 2 down past 4: the same
        assert_eq!(step(&tree(), 1, Step::Down).unwrap(), t);
        // 1 down past 5, with everything under it
        let t = step(&tree(), 0, Step::Down).unwrap();
        assert_eq!(ids(&t), [(5, None), (1, None), (2, Some(1)), (3, Some(2)), (4, Some(1))]);
        // no sibling that way
        assert_eq!(step(&tree(), 1, Step::Up), None);
        assert_eq!(step(&tree(), 3, Step::Down), None);
        assert_eq!(step(&tree(), 2, Step::Up), None);

        // 4 into 2, after 3
        let t = step(&tree(), 3, Step::In).unwrap();
        assert_eq!(ids(&t), [(1, None), (2, Some(1)), (3, Some(2)), (4, Some(2)), (5, None)]);
        assert_eq!(depths(&t), [0, 1, 2, 2, 0]);
        // a first child has nothing to go into
        assert_eq!(step(&tree(), 1, Step::In), None);

        // 3 out of 2, to after it under 1
        let t = step(&tree(), 2, Step::Out).unwrap();
        assert_eq!(ids(&t), [(1, None), (2, Some(1)), (3, Some(1)), (4, Some(1)), (5, None)]);
        // 2 out of 1, after 1's subtree, taking 3 along
        let t = step(&tree(), 1, Step::Out).unwrap();
        assert_eq!(ids(&t), [(1, None), (4, Some(1)), (2, None), (3, Some(2)), (5, None)]);
        assert_eq!(step(&tree(), 0, Step::Out), None);
    }

    #[test]
    fn normalizing_after_a_drag() {
        // 2 dragged to the end, leaving 3 behind: 3 moves up to 1, and 2,
        // now after 5, to the top level.
        let mut t = vec![n(1, None), n(3, Some(2)), n(4, Some(1)), n(5, None), n(2, Some(1))];
        normalize(&mut t);
        assert_eq!(t, [n(1, None), n(3, Some(1)), n(4, Some(1)), n(5, None), n(2, None)]);

        // a child dragged above its parent goes to the top level
        let mut t = vec![n(2, Some(1)), n(1, None)];
        normalize(&mut t);
        assert_eq!(t, [n(2, None), n(1, None)]);

        // tabs in a ring, as another machine could send them
        let mut t = vec![n(1, Some(2)), n(2, Some(1)), n(3, Some(3)), n(4, Some(3))];
        normalize(&mut t);
        assert_eq!(t, [n(1, None), n(2, Some(1)), n(3, None), n(4, Some(3))]);

        // a valid tree is left alone
        let mut t = tree();
        normalize(&mut t);
        assert_eq!(t, tree());
    }
}
