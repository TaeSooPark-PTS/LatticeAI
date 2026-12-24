fn num(b: &[u8]) -> u64 {
    b.iter().fold(0, |a, &v| (a << 8) | u64::from(v))
}
fn var(s: &mut &[u8]) -> Option<usize> {
    let mut v = 0u64;
    for i in 0..9 {
        let (&b, tail) = s.split_first()?;
        *s = tail;
        if i == 8 {
            return usize::try_from((v << 8) | u64::from(b)).ok();
        }
        v = (v << 7) | u64::from(b & 127);
        if b < 128 {
            return usize::try_from(v).ok();
        }
    }
    None
}
fn record(mut b: &[u8]) -> Option<Vec<Vec<u8>>> {
    let original = b;
    let h = var(&mut b)?;
    let mut types = original.get(original.len() - b.len()..h)?;
    let mut data = original.get(h..)?;
    let mut values = vec![];
    while !types.is_empty() {
        if values.len() > 32 {
            return None;
        }
        let t = var(&mut types)?;
        let n = match t {
            0 | 8 | 9 => 0,
            1..=4 => t,
            5 => 6,
            6 | 7 => 8,
            10 | 11 => return None,
            _ => (t - 12) / 2,
        };
        let (v, tail) = data.split_at_checked(n)?;
        values.push(if t == 9 { vec![1] } else { v.to_vec() });
        data = tail;
    }
    Some(values)
}
pub fn read(db: &[u8], key: [u64; 3]) -> Option<Vec<u8>> {
    if !db.starts_with(b"SQLite format 3\0") {
        return None;
    }
    let size = match num(db.get(16..18)?) as usize {
        1 => 65536,
        n if n >= 512 && n.is_power_of_two() => n,
        _ => return None,
    };
    let usable = size.checked_sub(usize::from(*db.get(20)?))?;
    let page = |id: usize| {
        db.get(id.checked_sub(1)?.checked_mul(size)?..)?
            .get(..usable)
    };
    let mut stack = vec![(1, true)];
    let mut seen = std::collections::BTreeSet::new();
    while let Some((id, schema)) = stack.pop() {
        if !seen.insert(id) {
            return None;
        }
        let p = page(id)?;
        let h = p.get(if id == 1 { 100 } else { 0 }..)?;
        let interior = match h.first()? {
            5 => true,
            13 => false,
            _ => return None,
        };
        let count = num(h.get(3..5)?) as usize;
        if interior {
            stack.push((num(h.get(8..12)?) as usize, schema))
        }
        for ptr in h
            .get(if interior { 12 } else { 8 }..)?
            .get(..count * 2)?
            .as_chunks::<2>()
            .0
        {
            let mut cell = p.get(num(ptr) as usize..)?;
            if interior {
                stack.push((num(cell.get(..4)?) as usize, schema));
                continue;
            }
            let len = var(&mut cell)?;
            var(&mut cell)?;
            if len > 16777216 {
                return None;
            }
            let mut local = len;
            if len > usable - 35 {
                let min = (usable - 12) * 32 / 255 - 23;
                local = min + (len - min) % (usable - 4);
                if local > usable - 35 {
                    local = min
                }
            }
            let mut bytes = cell.get(..local)?.to_vec();
            let mut next = cell.get(local..)?;
            while bytes.len() < len {
                let overflow = page(num(next.get(..4)?) as usize)?;
                bytes.extend_from_slice(overflow.get(4..4 + (len - bytes.len()).min(usable - 4))?);
                next = overflow;
            }
            let row = record(&bytes)?;
            if schema {
                if row.get(1)?.as_slice() == b"tiles" && row[0] == b"table" {
                    stack.clear();
                    stack.push((num(row.get(3)?) as usize, false));
                    break;
                }
            } else if row.len() == 4 && row[..3].iter().map(|b| num(b)).eq(key) {
                return row.into_iter().nth(3);
            }
        }
    }
    None
}
