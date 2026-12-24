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

impl Policy {
    pub fn replicate(
        &mut self,
        item: &Item,
        original: bool,
        load: impl FnOnce() -> Result<Vec<u8>>,
        save: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let before = self.remaining;
        let limit = self.reserve(item, original)?;
        let result = load().and_then(|data| {
            if data.len() as u64 != limit {
                return Err(Error::Invalid);
            }
            save(&data)
        });
        if result.is_err() {
            self.remaining = before
        }
        result
    }
}
#[test]
fn transfer() {
    let mut p = Policy {
        selected: BTreeSet::from([[1; 32]]),
        days: 1,
        remaining: 4,
    };
    let mut item = Item {
        collection: [1; 32],
        local_only: true,
        age_days: 0,
        summary_bytes: 2,
        blob_bytes: 5,
    };
    assert!(p
        .replicate(&item, false, || panic!(), |_| panic!())
        .is_err());
    item.local_only = false;
    item.collection = [2; 32];
    assert!(p
        .replicate(&item, false, || panic!(), |_| panic!())
        .is_err());
    item.collection = [1; 32];
    item.age_days = 2;
    assert!(p
        .replicate(&item, false, || panic!(), |_| panic!())
        .is_err());
    item.age_days = 1;
    assert!(p.replicate(&item, true, || panic!(), |_| panic!()).is_err());
    assert!(p
        .replicate(&item, false, || Ok(vec![1; 4]), |_| panic!())
        .is_err());
    p.replicate(&item, false, || Ok(vec![1; 2]), |_| Ok(()))
        .unwrap();
    assert_eq!(p.remaining, 2);
    item.blob_bytes = 2;
    p.replicate(
        &item,
        true,
        || Ok(vec![9; 2]),
        |b| {
            assert_eq!(b, [9, 9]);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(p.remaining, 0);
    assert!(p
        .replicate(&item, false, || panic!(), |_| panic!())
        .is_err());
}
