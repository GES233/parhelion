use std::ops::{Add, Sub};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Curve<K, V> {
    pub points: Vec<(K, V)>,
}

impl<K, V> Default for Curve<K, V> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<K, V> Curve<K, V> {
    pub fn empty() -> Self {
        Self { points: Vec::new() }
    }
}

impl<K: Clone, V: Clone> Curve<K, V> {
    pub fn keys(&self) -> Vec<K> {
        keys(self)
    }

    pub fn values(&self) -> Vec<V> {
        values(self)
    }
}

impl<K: Clone + PartialEq, V: Clone> Curve<K, V> {
    pub fn merge_with<Err>(
        &self,
        le: impl Fn(&K, &K) -> bool,
        combine: impl Fn(&K, &V, &V) -> Result<V, Err>,
        source: &Curve<K, V>,
    ) -> Result<Curve<K, V>, Err> {
        merge_with(le, combine, self, source)
    }
}

impl<K: Clone, V> Curve<K, V> {
    pub fn map_value<V2>(&self, f: impl Fn(&V) -> V2) -> Curve<K, V2> {
        map_value(f, self)
    }
}

impl<K: Clone, V> Curve<K, V> {
    pub fn validate_keys<Err>(&self, valid: impl Fn(&K) -> Result<(), Err>) -> Result<(), Err> {
        validate_keys(valid, self)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaggedCurve<K, V> {
    pub channel: String,
    pub curve: Curve<K, V>,
}

pub fn empty<K, V>() -> Curve<K, V> {
    Curve::empty()
}

pub fn keys<K: Clone, V>(c: &Curve<K, V>) -> Vec<K> {
    c.points.iter().map(|(k, _)| k.clone()).collect()
}

pub fn values<K, V: Clone>(c: &Curve<K, V>) -> Vec<V> {
    c.points.iter().map(|(_, v)| v.clone()).collect()
}

pub fn map_value<K: Clone, V, V2>(f: impl Fn(&V) -> V2, c: &Curve<K, V>) -> Curve<K, V2> {
    Curve {
        points: c.points.iter().map(|(k, v)| (k.clone(), f(v))).collect(),
    }
}

pub fn is_strictly_ordered_by<K>(lt: impl Fn(&K, &K) -> bool, xs: &[K]) -> bool {
    xs.iter()
        .enumerate()
        .all(|(i, k)| xs[i + 1..].iter().all(|x| lt(k, x)))
}

pub fn validate_points<K, V, Err>(
    valid: impl Fn(&K) -> Result<(), Err>,
    points: &[(K, V)],
) -> Result<(), Err> {
    for (k, _) in points {
        valid(k)?;
    }
    Ok(())
}

pub fn validate_keys<K, V, Err>(
    valid: impl Fn(&K) -> Result<(), Err>,
    c: &Curve<K, V>,
) -> Result<(), Err> {
    validate_points(valid, &c.points)
}

pub fn insert_sorted_by<K: Clone, V: Clone>(
    le: impl Fn(&K, &K) -> bool,
    p: (K, V),
    xs: &[(K, V)],
) -> Vec<(K, V)> {
    let pos = xs.iter().position(|q| le(&p.0, &q.0));
    let mut out = Vec::with_capacity(xs.len() + 1);
    match pos {
        Some(i) => {
            out.extend_from_slice(&xs[..i]);
            out.push(p);
            out.extend_from_slice(&xs[i..]);
        }
        None => {
            out.extend_from_slice(xs);
            out.push(p);
        }
    }
    out
}

pub fn sort_by_key<K: Clone, V: Clone>(le: impl Fn(&K, &K) -> bool, ps: &[(K, V)]) -> Vec<(K, V)> {
    let mut acc = Vec::with_capacity(ps.len());
    for p in ps.iter().rev() {
        acc = insert_sorted_by(&le, p.clone(), &acc);
    }
    acc
}

pub fn lookup_entry<'a, K: PartialEq, V>(k: &K, xs: &'a [(K, V)]) -> Option<&'a V> {
    xs.iter().find(|(k2, _)| k2 == k).map(|(_, v)| v)
}

pub fn replace_entry<K: PartialEq + Clone, V: Clone>(k: &K, v: &V, xs: &[(K, V)]) -> Vec<(K, V)> {
    let mut replaced = false;
    let mut out = Vec::with_capacity(xs.len() + 1);
    for (k2, v2) in xs {
        if !replaced && k2 == k {
            out.push((k.clone(), v.clone()));
            replaced = true;
        } else {
            out.push((k2.clone(), v2.clone()));
        }
    }
    if !replaced {
        out.push((k.clone(), v.clone()));
    }
    out
}

pub fn merge_step<K, V, Err>(
    combine: &impl Fn(&K, &V, &V) -> Result<V, Err>,
    acc: Result<Vec<(K, V)>, Err>,
    p: (K, V),
) -> Result<Vec<(K, V)>, Err>
where
    K: PartialEq + Clone,
    V: Clone,
{
    let bucket = acc?;
    match lookup_entry(&p.0, &bucket) {
        None => {
            let mut next = bucket;
            next.push(p);
            Ok(next)
        }
        Some(tv) => {
            let v = combine(&p.0, tv, &p.1)?;
            Ok(replace_entry(&p.0, &v, &bucket))
        }
    }
}

pub fn merge_with<K, V, Err>(
    le: impl Fn(&K, &K) -> bool,
    combine: impl Fn(&K, &V, &V) -> Result<V, Err>,
    target: &Curve<K, V>,
    source: &Curve<K, V>,
) -> Result<Curve<K, V>, Err>
where
    K: Clone + PartialEq,
    V: Clone,
{
    let mut acc = Ok(target.points.clone());
    for p in &source.points {
        acc = merge_step(&combine, acc, p.clone());
    }
    acc.map(|pts| Curve {
        points: sort_by_key(le, &pts),
    })
}

pub fn coord_accepts<C>(tolerance: &C, target_val: &C, source_val: &C) -> bool
where
    C: Clone + Sub<Output = C> + Add<Output = C> + PartialOrd,
{
    let lo = target_val.clone() - tolerance.clone();
    let hi = target_val.clone() + tolerance.clone();
    &lo <= source_val && source_val <= &hi
}

pub fn merge_within<K, C>(
    tolerance: &C,
    target: &Curve<K, C>,
    source: &Curve<K, C>,
) -> Result<Curve<K, C>, K>
where
    K: Clone + PartialEq + PartialOrd,
    C: Clone + Sub<Output = C> + Add<Output = C> + PartialOrd,
{
    merge_with(
        |a, b| a <= b,
        |k, tv, sv| {
            if coord_accepts(tolerance, tv, sv) {
                Ok(tv.clone())
            } else {
                Err(k.clone())
            }
        },
        target,
        source,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    type C = i64;

    fn curve(ps: &[(C, C)]) -> Curve<C, C> {
        Curve {
            points: ps.to_vec(),
        }
    }

    #[test]
    fn empty_keys_values_and_map_value() {
        let e: Curve<C, C> = empty();
        assert_eq!(e.keys(), Vec::<C>::new());
        assert_eq!(e.values(), Vec::<C>::new());
        let c = curve(&[(1, 10), (2, 20)]);
        assert_eq!(c.keys(), vec![1, 2]);
        assert_eq!(c.values(), vec![10, 20]);
        assert_eq!(c.map_value(|v| v * 2), curve(&[(1, 20), (2, 40)]));
        assert_eq!(c.keys(), map_value(|v| *v, &c).keys());
    }

    #[test]
    fn strict_order_checks_all_successors() {
        assert!(is_strictly_ordered_by(|a: &C, b| a < b, &[1, 2, 3]));
        assert!(!is_strictly_ordered_by(|a: &C, b| a < b, &[1, 3, 2]));
        assert!(!is_strictly_ordered_by(|a: &C, b| a < b, &[1, 1]));
        assert!(is_strictly_ordered_by(|a: &C, b| a < b, &[]));

        let valid = |k: &C| if *k >= 0 { Ok(()) } else { Err(*k) };
        assert_eq!(validate_keys(valid, &curve(&[(0, 5), (2, 6)])), Ok(()));
        assert_eq!(
            validate_keys(valid, &curve(&[(1, 5), (-3, 6), (-4, 7)])),
            Err(-3)
        );
    }

    #[test]
    fn sort_by_key_is_stable_and_preserves_members() {
        let ps = vec![(2, "a"), (1, "x"), (2, "b"), (1, "y"), (3, "c")];
        let sorted = sort_by_key(|a: &i32, b| a <= b, &ps);
        assert_eq!(
            sorted,
            vec![(1, "x"), (1, "y"), (2, "a"), (2, "b"), (3, "c")]
        );
        let mut keys_sorted = sorted.iter().map(|(k, _)| *k).collect::<Vec<_>>();
        keys_sorted.sort_unstable();
        let mut orig_keys = ps.iter().map(|(k, _)| *k).collect::<Vec<_>>();
        orig_keys.sort_unstable();
        assert_eq!(keys_sorted, orig_keys);
    }

    #[test]
    fn insert_sorted_by_inserts_before_equal() {
        let xs = vec![(1, "a"), (2, "b")];
        assert_eq!(
            insert_sorted_by(|a: &i32, b| a <= b, (1, "z"), &xs),
            vec![(1, "z"), (1, "a"), (2, "b")]
        );
        assert_eq!(
            insert_sorted_by(|a: &i32, b| a <= b, (3, "z"), &xs),
            vec![(1, "a"), (2, "b"), (3, "z")]
        );
    }

    #[test]
    fn lookup_and_replace_first_only() {
        let xs = vec![(1, 10), (2, 20), (1, 30)];
        assert_eq!(lookup_entry(&1, &xs), Some(&10));
        assert_eq!(lookup_entry(&9, &xs), None);
        assert_eq!(replace_entry(&1, &99, &xs), vec![(1, 99), (2, 20), (1, 30)]);
        assert_eq!(
            replace_entry(&4, &40, &xs),
            vec![(1, 10), (2, 20), (1, 30), (4, 40)]
        );
    }

    #[test]
    fn merge_with_folds_source_combines_and_sorts() {
        let target = curve(&[(3, 30), (1, 10)]);
        let source = curve(&[(2, 20), (1, 100), (2, 5)]);
        let merged = merge_with(
            |a: &C, b| a <= b,
            |_k, tv, sv| Ok::<_, ()>(tv + sv),
            &target,
            &source,
        )
        .unwrap();
        assert_eq!(merged, curve(&[(1, 110), (2, 25), (3, 30)]));

        let empty_source = merge_with(
            |a: &C, b| a <= b,
            |_k, tv, _sv| Ok::<_, ()>(*tv),
            &target,
            &empty(),
        )
        .unwrap();
        assert_eq!(empty_source, curve(&[(1, 10), (3, 30)]));
    }

    #[test]
    fn merge_with_short_circuits_error() {
        let target = curve(&[(1, 10)]);
        let source = curve(&[(1, 5), (1, 6)]);
        let err = merge_with(
            |a: &C, b| a <= b,
            |k, _tv, sv| if *k == 1 { Err(*sv) } else { Ok(*sv) },
            &target,
            &source,
        );
        assert_eq!(err, Err(5));
    }

    #[test]
    fn coord_accepts_closed_interval_and_merge_within() {
        assert!(coord_accepts(&2, &10, &8));
        assert!(coord_accepts(&2, &10, &12));
        assert!(coord_accepts(&2, &10, &11));
        assert!(!coord_accepts(&2, &10, &7));
        assert!(!coord_accepts(&2, &10, &13));

        let target = curve(&[(10, 100), (20, 200)]);
        let within = curve(&[(20, 202), (30, 300), (10, 98)]);
        assert_eq!(
            merge_within(&2, &target, &within).unwrap(),
            curve(&[(10, 100), (20, 200), (30, 300)])
        );

        let conflict = curve(&[(10, 103), (30, 301), (20, 300)]);
        assert_eq!(merge_within(&2, &target, &conflict), Err(10));

        let later_conflict = curve(&[(20, 205), (10, 200)]);
        assert_eq!(merge_within(&2, &target, &later_conflict), Err(20));
    }

    #[test]
    fn merge_within_with_rational_like_values() {
        use std::ops::{Add, Sub};
        #[derive(Clone, Debug, PartialEq, PartialOrd)]
        struct Frac(i32);
        impl Sub for Frac {
            type Output = Frac;
            fn sub(self, rhs: Frac) -> Frac {
                Frac(self.0 - rhs.0)
            }
        }
        impl Add for Frac {
            type Output = Frac;
            fn add(self, rhs: Frac) -> Frac {
                Frac(self.0 + rhs.0)
            }
        }
        let t = Curve {
            points: vec![(1i32, Frac(10))],
        };
        let s = Curve {
            points: vec![(1i32, Frac(11))],
        };
        assert_eq!(merge_within(&Frac(1), &t, &s), Ok(t));
    }
}
