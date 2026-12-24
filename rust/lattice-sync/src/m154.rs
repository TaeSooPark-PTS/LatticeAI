use crate::*;
pub struct Item {
    pub collection: Id,
    pub local_only: bool,
    pub age_days: u32,
    pub summary_bytes: u64,
    pub blob_bytes: u64,
}
pub struct Policy {
    pub selected: BTreeSet<Id>,
    pub days: u32,
    pub remaining: u64,
}
impl Policy {
    pub fn reserve(&mut self, item: &Item, fetch_original: bool) -> Result<u64> {
        if item.local_only || !self.selected.contains(&item.collection) || item.age_days > self.days
        {
            return Err(Error::Denied);
        }
        let bytes = if fetch_original {
            item.blob_bytes
        } else {
            item.summary_bytes
        };
        self.remaining = self.remaining.checked_sub(bytes).ok_or(Error::Denied)?;
        Ok(bytes)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let mut p = Policy {
            selected: BTreeSet::from([[1; 32]]),
            days: 1,
            remaining: 5,
        };
        let mut i = Item {
            collection: [1; 32],
            age_days: 1,
            local_only: true,
            summary_bytes: 3,
            blob_bytes: 9,
        };
        assert!(p.reserve(&i, false).is_err());
        i.local_only = false;
        assert!(p.reserve(&i, true).is_err());
        assert_eq!(p.reserve(&i, false), Ok(3));
        assert!(p.reserve(&i, false).is_err());
    }
}
