//! A set of indexes kept as sorted runs, so that a million consecutive (or nearly so)
//! addresses cost a few entries, in memory and in `payments.json`.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

/// Start of each run to one past its end. Runs neither overlap nor touch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Runs(BTreeMap<u32, u32>);

impl Runs {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many indexes the set holds.
    pub fn len(&self) -> u64 {
        self.0
            .iter()
            .map(|(start, end)| u64::from(end - start))
            .sum()
    }

    pub fn contains(&self, index: u32) -> bool {
        self.0
            .range(..=index)
            .next_back()
            .is_some_and(|(_, end)| index < *end)
    }

    /// One past the highest index held, or zero.
    pub fn end(&self) -> u32 {
        self.0.last_key_value().map_or(0, |(_, end)| *end)
    }

    /// Adds `start..end`.
    pub fn insert_range(&mut self, mut start: u32, mut end: u32) {
        if start >= end {
            return;
        }
        if let Some((&before, &before_end)) = self.0.range(..=start).next_back()
            && before_end >= start
        {
            start = before;
            end = end.max(before_end);
        }
        while let Some((&next, &next_end)) = self.0.range(start..=end).next() {
            end = end.max(next_end);
            self.0.remove(&next);
        }
        self.0.insert(start, end);
    }

    /// Adds one index below 2³¹. `true` if it was not held.
    pub fn insert(&mut self, index: u32) -> bool {
        let new = !self.contains(index);
        self.insert_range(index, index.saturating_add(1));
        new
    }

    pub fn remove(&mut self, index: u32) {
        let Some((&start, &end)) = self.0.range(..=index).next_back() else {
            return;
        };
        if index >= end {
            return;
        }
        self.0.remove(&start);
        if start < index {
            self.0.insert(start, index);
        }
        if index + 1 < end {
            self.0.insert(index + 1, end);
        }
    }

    pub fn extend(&mut self, other: &Self) {
        for (start, end) in &other.0 {
            self.insert_range(*start, *end);
        }
    }

    /// The indexes from `from` on, ascending.
    pub fn iter_from(&self, from: u32) -> impl Iterator<Item = u32> + '_ {
        let first = self
            .0
            .range(..from)
            .next_back()
            .filter(|(_, end)| **end > from)
            .map(|(_, end)| from..*end);
        first
            .into_iter()
            .chain(self.0.range(from..).map(|(start, end)| *start..*end))
            .flatten()
    }

    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.iter_from(0)
    }

    /// Whether `other` holds an index this set does not.
    pub fn misses(&self, other: &Self) -> bool {
        other.0.iter().any(|(start, end)| {
            self.0
                .range(..=*start)
                .next_back()
                .is_none_or(|(_, held)| held < end)
        })
    }
}

impl Serialize for Runs {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|(start, end)| [*start, end - start]))
    }
}

impl<'de> Deserialize<'de> for Runs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let pairs = Vec::<[u32; 2]>::deserialize(deserializer)?;
        let mut runs = Self::default();
        for [start, length] in pairs {
            let end = start
                .checked_add(length)
                .filter(|end| *end <= crate::derivation::HARDENED)
                .ok_or_else(|| serde::de::Error::custom("invalid run"))?;
            runs.insert_range(start, end);
        }
        Ok(runs)
    }
}

#[cfg(test)]
mod tests {
    use super::Runs;

    #[test]
    fn runs_merge_split_and_walk() {
        let mut runs = Runs::default();
        for i in [5, 3, 4, 10, 6, 0] {
            assert!(runs.insert(i));
        }
        assert!(!runs.insert(4));
        assert_eq!(
            serde_json::to_string(&runs).unwrap(),
            "[[0,1],[3,4],[10,1]]"
        );
        assert_eq!(runs.len(), 6);
        assert_eq!(runs.end(), 11);
        assert_eq!(runs.iter_from(4).collect::<Vec<_>>(), [4, 5, 6, 10]);
        assert_eq!(runs.iter_from(7).collect::<Vec<_>>(), [10]);
        runs.remove(4);
        assert_eq!(runs.iter().collect::<Vec<_>>(), [0, 3, 5, 6, 10]);
        let mut all = Runs::default();
        all.insert_range(0, 11);
        assert!(!all.misses(&runs));
        assert!(runs.misses(&all));
        runs.extend(&all);
        assert_eq!(runs, all);
        assert!(serde_json::from_str::<Runs>("[[4294967295,2]]").is_err());
    }

    #[test]
    fn a_million_consecutive_addresses_stay_tiny() {
        let mut runs = Runs::default();
        for i in (0..1_000_000).rev() {
            runs.insert(i);
        }
        assert_eq!(serde_json::to_string(&runs).unwrap(), "[[0,1000000]]");
    }
}
