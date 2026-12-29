//! Fitting a tab's tree to what an arrangement wants of it, with as little
//! of it moved as can be. A pane keeps its place only while the dividers
//! above it stay where they are with it on the same side, so the tree
//! wanted is grown on the one there is: a run of dividers going one way
//! keeps those of its panes that are still wanted there in that order, a
//! pane that comes takes the side one left empty or shares the place of
//! one beside it, and a divider left with one side gives its place to
//! what's on it. What comes of it has the panes where the arrangement
//! wants them, though not always under the dividers it would have made
//! from nothing.

/// What a tab's tree has in a place.
#[derive(Debug, Clone, PartialEq)]
pub enum Old<T, P> {
    /// A pane, a stack, or anything else that isn't a divider.
    Leaf(T),
    /// A divider, its sides side by side or with `down` one above the
    /// other, and what's on them.
    Pair { paned: P, down: bool, start: Box<Old<T, P>>, end: Box<Old<T, P>> },
    /// A divider's side with nothing on it.
    Empty,
}

/// What an arrangement wants in a place.
#[derive(Debug, Clone, PartialEq)]
pub enum Want<T> {
    Leaf(T),
    /// Parts side by side or with `down` one above another, each with its
    /// share of them all. None of them is a run going the same way.
    Run {
        down: bool,
        parts: Vec<(f64, Want<T>)>,
    },
}

/// What a place is to have: `paned` is the divider the tree has there to
/// keep, or `None` for one to make, and `share` its first side's share.
#[derive(Debug, Clone, PartialEq)]
pub enum New<T, P> {
    Leaf(T),
    Pair { paned: Option<P>, down: bool, share: f64, start: Box<New<T, P>>, end: Box<New<T, P>> },
}

/// What a run of dividers going one way has, as it's found: the things
/// between its dividers by their places, and its dividers.
enum Found<'a, P> {
    Child(usize),
    Empty,
    Pair(&'a P, Box<Found<'a, P>>, Box<Found<'a, P>>),
}

fn found<'a, T, P>(old: &'a Old<T, P>, down: bool, olds: &mut Vec<&'a Old<T, P>>) -> Found<'a, P> {
    match old {
        Old::Empty => Found::Empty,
        Old::Pair { paned, down: way, start, end } if *way == down => {
            let start = found(start, down, olds);
            Found::Pair(paned, Box::new(start), Box::new(found(end, down, olds)))
        }
        other => {
            olds.push(other);
            Found::Child(olds.len() - 1)
        }
    }
}

fn old_leaves<'a, T, P>(old: &'a Old<T, P>, out: &mut Vec<&'a T>) {
    match old {
        Old::Leaf(leaf) => out.push(leaf),
        Old::Pair { start, end, .. } => {
            old_leaves(start, out);
            old_leaves(end, out);
        }
        Old::Empty => {}
    }
}

fn wanted_leaves<'a, T>(want: &'a Want<T>, out: &mut Vec<&'a T>) {
    match want {
        Want::Leaf(leaf) => out.push(leaf),
        Want::Run { parts, .. } => parts.iter().for_each(|(_, part)| wanted_leaves(part, out)),
    }
}

/// Which of `keys` to keep for those kept to rise, the ones without a key
/// never kept, with the most `weights` kept that can be.
pub fn rising(keys: &[Option<usize>], weights: &[usize]) -> Vec<bool> {
    // The heaviest rising run ending at each, and the one before it there.
    let mut best: Vec<(usize, Option<usize>)> = Vec::with_capacity(keys.len());
    for (i, key) in keys.iter().enumerate() {
        let Some(key) = key else {
            best.push((0, None));
            continue;
        };
        let before = (0..i)
            .filter(|&j| keys[j].is_some_and(|other| other < *key))
            .max_by_key(|&j| (best[j].0, std::cmp::Reverse(j)));
        let weight = weights.get(i).copied().unwrap_or(1).max(1);
        best.push((weight + before.map_or(0, |j| best[j].0), before));
    }
    let mut kept = vec![false; keys.len()];
    let last = (0..keys.len()).filter(|&i| keys[i].is_some()).max_by_key(|&i| (best[i].0, std::cmp::Reverse(i)));
    let mut at = last;
    while let Some(i) = at {
        kept[i] = true;
        at = best[i].1;
    }
    kept
}

/// `items` one after another, each with its share: each but the last the
/// first side of a new divider whose other side has the rest.
fn chained<T, P>(mut items: Vec<(New<T, P>, f64)>, down: bool) -> Option<(New<T, P>, f64)> {
    let (mut joined, mut rest) = items.pop()?;
    while let Some((part, share)) = items.pop() {
        let all = (share + rest).max(f64::MIN_POSITIVE);
        joined = New::Pair { paned: None, down, share: share / all, start: Box::new(part), end: Box::new(joined) };
        rest += share;
    }
    Some((joined, rest))
}

struct Run<'a, T, P> {
    down: bool,
    parts: &'a [(f64, Want<T>)],
    olds: Vec<&'a Old<T, P>>,
    weight: &'a dyn Fn(&T) -> usize,
    /// For each thing found, the part it stays as.
    stays: Vec<Option<usize>>,
    /// The parts that come between those that stay: for each gap, those
    /// to take the sides left empty there.
    comes: Vec<Vec<usize>>,
    /// How many sides each gap has empty.
    free: Vec<usize>,
    /// The parts that come to share the place of one that stays, before
    /// it and after it.
    before: Vec<Vec<usize>>,
    after: Vec<Vec<usize>>,
    /// As the run is walked: how many that stay have been passed, and how
    /// many empty sides of each gap.
    seen: usize,
    used: Vec<usize>,
}

impl<T: Clone + PartialEq, P: Clone> Run<'_, T, P> {
    fn count(&mut self, found: &Found<'_, P>) {
        match found {
            Found::Pair(_, start, end) => {
                self.count(start);
                self.count(end);
            }
            Found::Child(at) if self.stays[*at].is_some() => self.seen += 1,
            _ => self.free[self.seen] += 1,
        }
    }

    fn made(&self, part: usize) -> Option<(New<T, P>, f64)> {
        let (share, want) = &self.parts[part];
        Some((fit(&Old::Empty, want, self.weight)?, *share))
    }

    fn grow(&mut self, found: &Found<'_, P>) -> Option<(New<T, P>, f64)> {
        match found {
            Found::Pair(paned, start, end) => {
                let start = self.grow(start);
                match (start, self.grow(end)) {
                    (Some((start, first)), Some((end, second))) => {
                        let all = (first + second).max(f64::MIN_POSITIVE);
                        let pair = New::Pair {
                            paned: Some((*paned).clone()),
                            down: self.down,
                            share: first / all,
                            start: Box::new(start),
                            end: Box::new(end),
                        };
                        Some((pair, first + second))
                    }
                    // A divider left with one side gives its place to it.
                    (one, other) => one.or(other),
                }
            }
            Found::Child(at) if self.stays[*at].is_some() => {
                let part = self.stays[*at]?;
                self.seen += 1;
                let mut all = Vec::new();
                for &other in &self.before[part] {
                    all.push(self.made(other)?);
                }
                all.push((fit(self.olds[*at], &self.parts[part].1, self.weight)?, self.parts[part].0));
                for &other in &self.after[part] {
                    all.push(self.made(other)?);
                }
                chained(all, self.down)
            }
            _ => {
                let gap = self.seen;
                let at = self.used[gap];
                self.used[gap] += 1;
                let comes = &self.comes[gap];
                if at >= comes.len() {
                    return None;
                }
                // The last empty side has all that are left to come.
                let these = if at + 1 == self.free[gap] { &comes[at..] } else { &comes[at..=at] };
                let all: Option<Vec<_>> = these.iter().map(|&part| self.made(part)).collect();
                chained(all?, self.down)
            }
        }
    }
}

fn run<T: Clone + PartialEq, P: Clone>(
    old: &Old<T, P>,
    down: bool,
    parts: &[(f64, Want<T>)],
    weight: &dyn Fn(&T) -> usize,
) -> Option<(New<T, P>, f64)> {
    let mut olds = Vec::new();
    let found = found(old, down, &mut olds);
    // What each part could stay as: the pane it is, or for a run going
    // the other way, the divider there that has the most of its panes.
    let mut could: Vec<Option<usize>> = parts
        .iter()
        .map(|(_, part)| match part {
            Want::Leaf(leaf) => olds.iter().position(|old| matches!(old, Old::Leaf(other) if other == leaf)),
            Want::Run { .. } => None,
        })
        .collect();
    let mut weights: Vec<usize> = parts
        .iter()
        .map(|(_, part)| match part {
            Want::Leaf(leaf) => weight(leaf),
            Want::Run { .. } => 0,
        })
        .collect();
    let mut shared: Vec<(usize, usize, usize)> = Vec::new();
    for (i, (_, part)) in parts.iter().enumerate().filter(|(_, (_, part))| matches!(part, Want::Run { .. })) {
        let mut wanted = Vec::new();
        wanted_leaves(part, &mut wanted);
        for (at, old) in olds.iter().enumerate().filter(|(_, old)| matches!(old, Old::Pair { .. })) {
            let mut has = Vec::new();
            old_leaves(old, &mut has);
            let both: usize = has.iter().filter(|leaf| wanted.contains(leaf)).map(|leaf| weight(leaf)).sum();
            if both > 0 {
                shared.push((both, i, at));
            }
        }
    }
    shared.sort_by_key(|found| std::cmp::Reverse(found.0));
    for (both, i, at) in shared {
        if could[i].is_none() && !could.contains(&Some(at)) {
            could[i] = Some(at);
            weights[i] = both;
        }
    }
    let kept = rising(&could, &weights);
    let mut stays = vec![None; olds.len()];
    for (i, at) in could.iter().enumerate().filter(|(i, _)| kept[*i]) {
        stays[at.expect("a kept part has a place")] = Some(i);
    }
    let gaps = kept.iter().filter(|kept| **kept).count() + 1;
    let mut run = Run {
        down,
        parts,
        olds,
        weight,
        stays,
        comes: vec![Vec::new(); gaps],
        free: vec![0; gaps],
        before: vec![Vec::new(); parts.len()],
        after: vec![Vec::new(); parts.len()],
        seen: 0,
        used: vec![0; gaps],
    };
    run.count(&found);
    run.seen = 0;
    let mut gap = 0;
    for (i, kept) in kept.iter().enumerate() {
        match kept {
            true => gap += 1,
            false => run.comes[gap].push(i),
        }
    }
    // With no side empty where they come, they share the place of the
    // one that stays before them or after: the one with less in it.
    let staying: Vec<usize> = (0..parts.len()).filter(|i| kept[*i]).collect();
    for gap in 0..gaps {
        if run.free[gap] > 0 || run.comes[gap].is_empty() {
            continue;
        }
        let comes = std::mem::take(&mut run.comes[gap]);
        let (before, after) = (gap.checked_sub(1).map(|b| staying[b]), staying.get(gap).copied());
        match (before, after) {
            (Some(before), Some(after)) if weights[after] < weights[before] => run.before[after] = comes,
            (Some(before), _) => run.after[before] = comes,
            (None, Some(after)) => run.before[after] = comes,
            (None, None) => return None,
        }
    }
    run.grow(&found)
}

/// What `old` is to become for it to lay out what `want` says, keeping of
/// it what it can: of two things it could keep, the one `weight` gives
/// more.
pub fn fit<T: Clone + PartialEq, P: Clone>(
    old: &Old<T, P>,
    want: &Want<T>,
    weight: &dyn Fn(&T) -> usize,
) -> Option<New<T, P>> {
    match want {
        Want::Leaf(leaf) => Some(New::Leaf(leaf.clone())),
        Want::Run { down, parts } => run(old, *down, parts, weight).map(|(new, _)| new),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Tree = Old<char, u32>;

    fn leaf(c: char) -> Tree {
        Old::Leaf(c)
    }

    fn across(paned: u32, start: Tree, end: Tree) -> Tree {
        Old::Pair { paned, down: false, start: Box::new(start), end: Box::new(end) }
    }

    fn down(paned: u32, start: Tree, end: Tree) -> Tree {
        Old::Pair { paned, down: true, start: Box::new(start), end: Box::new(end) }
    }

    fn row(leaves: &str) -> Want<char> {
        Want::Run { down: false, parts: leaves.chars().map(|c| (1.0, Want::Leaf(c))).collect() }
    }

    fn column(leaves: &str) -> Want<char> {
        Want::Run { down: true, parts: leaves.chars().map(|c| (1.0, Want::Leaf(c))).collect() }
    }

    fn one(c: char) -> Want<char> {
        Want::Leaf(c)
    }

    fn rows(parts: Vec<Want<char>>) -> Want<char> {
        Want::Run { down: true, parts: parts.into_iter().map(|part| (1.0, part)).collect() }
    }

    fn columns(parts: Vec<(f64, Want<char>)>) -> Want<char> {
        Want::Run { down: false, parts }
    }

    type Rects = Vec<(char, [f64; 4])>;

    fn wanted_rects(want: &Want<char>, at: [f64; 4], out: &mut Rects) {
        match want {
            Want::Leaf(c) => out.push((*c, at)),
            Want::Run { down, parts } => {
                let all: f64 = parts.iter().map(|(share, _)| share).sum();
                let mut before = 0.0;
                for (share, part) in parts {
                    let share = share / all;
                    let part_at = match down {
                        true => [at[0], at[1] + at[3] * before, at[2], at[3] * share],
                        false => [at[0] + at[2] * before, at[1], at[2] * share, at[3]],
                    };
                    wanted_rects(part, part_at, out);
                    before += share;
                }
            }
        }
    }

    fn new_rects(new: &New<char, u32>, at: [f64; 4], out: &mut Rects) {
        match new {
            New::Leaf(c) => out.push((*c, at)),
            New::Pair { down, share, start, end, .. } => {
                let (first, second) = match down {
                    true => (
                        [at[0], at[1], at[2], at[3] * share],
                        [at[0], at[1] + at[3] * share, at[2], at[3] * (1.0 - share)],
                    ),
                    false => (
                        [at[0], at[1], at[2] * share, at[3]],
                        [at[0] + at[2] * share, at[1], at[2] * (1.0 - share), at[3]],
                    ),
                };
                new_rects(start, first, out);
                new_rects(end, second, out);
            }
        }
    }

    type Places = Vec<(char, Vec<(u32, bool)>)>;
    /// The same of a new tree, with `None` for a pane under no kept divider.
    type NewPlaces = Vec<(char, Option<Vec<(u32, bool)>>)>;

    fn old_places(old: &Tree, above: &[(u32, bool)], out: &mut Places) {
        match old {
            Old::Leaf(c) => out.push((*c, above.to_vec())),
            Old::Pair { paned, start, end, .. } => {
                old_places(start, &[above, &[(*paned, true)]].concat(), out);
                old_places(end, &[above, &[(*paned, false)]].concat(), out);
            }
            Old::Empty => {}
        }
    }

    /// Where each pane of `new` is, for those under kept dividers only.
    fn new_places(new: &New<char, u32>, above: Option<&[(u32, bool)]>, out: &mut NewPlaces) {
        match new {
            New::Leaf(c) => out.push((*c, above.map(|above| above.to_vec()))),
            New::Pair { paned, start, end, .. } => {
                let under = |first: bool| Some([above?, &[((*paned)?, first)]].concat());
                new_places(start, under(true).as_deref(), out);
                new_places(end, under(false).as_deref(), out);
            }
        }
    }

    /// Fits `old` to `want`, checks that what comes of it lays the panes
    /// out as wanted, and gives the panes that keep their place.
    fn stay(old: &Tree, want: &Want<char>) -> String {
        let new = fit(old, want, &|_| 1).expect("something to lay out");
        let (mut wanted, mut got) = (Vec::new(), Vec::new());
        wanted_rects(want, [0.0, 0.0, 1.0, 1.0], &mut wanted);
        new_rects(&new, [0.0, 0.0, 1.0, 1.0], &mut got);
        assert_eq!(wanted.len(), got.len(), "{new:?}");
        for ((c, a), (d, b)) in wanted.iter().zip(&got) {
            assert_eq!(c, d, "{new:?}");
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9), "{c}: {a:?} and {b:?} in {new:?}");
        }
        let (mut before, mut after) = (Vec::new(), Vec::new());
        old_places(old, &[], &mut before);
        new_places(&new, Some(&[]), &mut after);
        let mut stayed: Vec<char> = after
            .into_iter()
            .filter(|(c, place)| before.iter().any(|(other, was)| other == c && Some(was) == place.as_ref()))
            .map(|(c, _)| c)
            .collect();
        stayed.sort();
        stayed.into_iter().collect()
    }

    #[test]
    fn rising_keeps_the_most_in_order() {
        let keys = [Some(2), Some(0), Some(1), None, Some(3)];
        assert_eq!(rising(&keys, &[1; 5]), [false, true, true, false, true]);
        // One that weighs more than the two it's out of turn with.
        assert_eq!(rising(&keys, &[5, 1, 1, 1, 1]), [true, false, false, false, true]);
        assert_eq!(rising(&[], &[]), Vec::<bool>::new());
        assert_eq!(rising(&[None, None], &[1, 1]), [false, false]);
    }

    #[test]
    fn a_tree_laid_out_as_wanted_stays_as_it_is() {
        let old = across(1, leaf('a'), down(2, leaf('b'), down(3, leaf('c'), leaf('d'))));
        let want = columns(vec![(0.55, one('a')), (0.45, column("bcd"))]);
        assert_eq!(stay(&old, &want), "abcd");
    }

    #[test]
    fn a_pane_that_comes_moves_only_the_one_it_shares_a_place_with() {
        let old = across(1, leaf('a'), down(2, leaf('b'), down(3, leaf('c'), leaf('d'))));
        // After the last.
        assert_eq!(stay(&old, &columns(vec![(0.55, one('a')), (0.45, column("bcde"))])), "abc");
        // In the middle: the one before it makes room.
        assert_eq!(stay(&old, &columns(vec![(0.55, one('a')), (0.45, column("bxcd"))])), "acd");
        // First of the column.
        assert_eq!(stay(&old, &columns(vec![(0.55, one('a')), (0.45, column("xbcd"))])), "acd");
    }

    #[test]
    fn the_one_that_matters_more_stays_when_one_comes_beside_it() {
        let old = down(1, leaf('a'), leaf('b'));
        let new = fit(&old, &column("axb"), &|c| if *c == 'a' { 100 } else { 1 }).unwrap();
        let mut places = Vec::new();
        new_places(&new, Some(&[]), &mut places);
        assert_eq!(places[0], ('a', Some(vec![(1, true)])));
        assert_eq!(places[2].1, None);
    }

    #[test]
    fn a_pane_that_goes_moves_only_what_takes_its_dividers_place() {
        let old = across(1, leaf('a'), down(2, leaf('b'), down(3, leaf('c'), leaf('d'))));
        // The last of a column: the one before it has the divider's place.
        assert_eq!(stay(&old, &columns(vec![(0.55, one('a')), (0.45, column("bc"))])), "ab");
        // One in the middle, its side of the divider left empty.
        let holed = across(1, leaf('a'), down(2, leaf('b'), down(3, Old::Empty, leaf('d'))));
        assert_eq!(stay(&holed, &columns(vec![(0.55, one('a')), (0.45, column("bd"))])), "ab");
    }

    #[test]
    fn a_side_left_empty_is_taken_by_what_comes_there() {
        // The main pane closed: the first of the rest is main, where it was.
        let old = across(1, Old::Empty, down(2, leaf('b'), down(3, leaf('c'), leaf('d'))));
        let want = columns(vec![(0.55, one('b')), (0.45, column("cd"))]);
        assert_eq!(stay(&old, &want), "");
        let new = fit(&old, &want, &|_| 1).unwrap();
        assert!(matches!(new, New::Pair { paned: Some(1), .. }), "{new:?}");
        // One pane for another on the same side moves nothing else.
        let old = across(1, leaf('a'), down(2, Old::Empty, leaf('c')));
        assert_eq!(stay(&old, &columns(vec![(0.55, one('a')), (0.45, column("xc"))])), "ac");
    }

    #[test]
    fn a_grid_that_grows_keeps_what_it_can() {
        let old = down(1, across(2, leaf('a'), leaf('b')), across(3, leaf('c'), leaf('d')));
        let want = rows(vec![row("abc"), row("de")]);
        assert_eq!(stay(&old, &want), "a");
        let old = down(1, across(2, leaf('a'), leaf('b')), leaf('c'));
        assert_eq!(stay(&old, &rows(vec![row("ab"), row("cd")])), "ab");
    }

    #[test]
    fn panes_on_another_side_all_move() {
        let old = across(1, leaf('a'), down(2, leaf('b'), leaf('c')));
        // The main pane on the right: a divider's sides can't change
        // places without both leaving it.
        assert_eq!(stay(&old, &columns(vec![(0.45, column("bc")), (0.55, one('a'))])), "");
        // And above.
        assert_eq!(stay(&old, &rows(vec![one('a'), row("bc")])), "");
    }

    #[test]
    fn a_tree_is_made_from_nothing() {
        assert_eq!(stay(&Old::Empty, &columns(vec![(0.55, one('a')), (0.45, column("bcd"))])), "");
        assert_eq!(stay(&leaf('a'), &row("ab")), "");
        assert_eq!(stay(&leaf('a'), &one('a')), "a");
    }
}
