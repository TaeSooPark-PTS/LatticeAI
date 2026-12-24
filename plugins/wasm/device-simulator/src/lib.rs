#[derive(Default)]
pub struct Device {
    pub subscriptions: std::collections::BTreeMap<String, u8>,
    pub registers: std::collections::BTreeMap<u16, u16>,
    connected: bool,
    client: Option<Vec<u8>>,
    inflight: std::collections::BTreeMap<[u8; 2], Vec<u8>>,
    pending: Vec<u8>,
    pub uart: Vec<u8>,
    pub published: Vec<Vec<u8>>,
}
pub enum Protocol {
    Uart,
    ModbusPdu,
    Mqtt,
}
pub enum Fault {
    None,
    Timeout,
    Disconnect,
    Flip(usize),
}
#[derive(Debug, PartialEq)]
pub enum Error {
    Timeout,
    Disconnected,
    Malformed,
}
impl Device {
    pub fn exchange(
        &mut self,
        protocol: Protocol,
        mut data: Vec<u8>,
        fault: Fault,
    ) -> Result<Vec<u8>, Error> {
        use Error::*;
        match fault {
            Fault::Timeout => return Err(Timeout),
            Fault::Disconnect => {
                self.connected = false;
                return Err(Disconnected);
            }
            Fault::Flip(i) => *data.get_mut(i).ok_or(Malformed)? ^= 1,
            Fault::None => (),
        }
        match protocol {
            Protocol::Uart => {
                self.uart.extend(&data);
                Ok(data)
            }
            Protocol::ModbusPdu => match data.as_slice() {
                [16, a, b, 0, n, bytes, values @ ..]
                    if (1..=123).contains(n)
                        && *bytes == n * 2
                        && values.len() == usize::from(*bytes) =>
                {
                    let start = u16::from_be_bytes([*a, *b]);
                    start.checked_add(u16::from(*n) - 1).ok_or(Malformed)?;
                    for (offset, pair) in values.as_chunks::<2>().0.iter().enumerate() {
                        self.registers
                            .insert(start + offset as u16, u16::from_be_bytes(*pair));
                    }
                    Ok(data[..5].to_vec())
                }
                [6, a, b, c, d] => {
                    self.registers
                        .insert(u16::from_be_bytes([*a, *b]), u16::from_be_bytes([*c, *d]));
                    Ok(data)
                }

                [3, a, b, 0, n] if (1..=125).contains(n) => {
                    let start = u16::from_be_bytes([*a, *b]);
                    let mut out = vec![3, 2 * n];
                    for i in 0..*n {
                        let Some(v) = start
                            .checked_add(u16::from(i))
                            .and_then(|k| self.registers.get(&k))
                        else {
                            return Ok(vec![131, 2]);
                        };
                        out.extend(v.to_be_bytes())
                    }
                    Ok(out)
                }
                [code @ (3 | 6 | 16), ..] => Ok(vec![code | 128, 3]),
                [code, ..] => Ok(vec![code | 128, 1]),
                [] => Err(Malformed),
            },
            Protocol::Mqtt => {
                let (&kind, mut body) = data.split_first().ok_or(Malformed)?;
                let mut len = 0usize;
                for i in 0..4 {
                    let (&b, tail) = body.split_first().ok_or(Malformed)?;
                    body = tail;
                    len |= usize::from(b & 127) << (7 * i);
                    if b < 128 {
                        break;
                    }
                    if i == 3 {
                        return Err(Malformed);
                    }
                }
                if len != body.len() {
                    return Err(Malformed);
                }
                match (kind, body) {
                    (130, [a, b, h, l, rest @ ..]) if (*a != 0 || *b != 0) && self.connected => {
                        let size = usize::from(u16::from_be_bytes([*h, *l]));
                        if size == 0 || rest.len() != size + 1 || rest[size] > 2 {
                            return Err(Malformed);
                        }
                        self.subscriptions.insert(
                            std::str::from_utf8(&rest[..size])
                                .map_err(|_| Malformed)?
                                .into(),
                            rest[size],
                        );
                        Ok(vec![144, 3, *a, *b, rest[size]])
                    }
                    (98, [a, b]) if self.connected && [*a, *b] != [0, 0] => {
                        if let Some(payload) = self.inflight.remove(&[*a, *b]) {
                            self.published.push(payload)
                        }
                        Ok(vec![112, 2, *a, *b])
                    }
                    (50 | 58 | 52 | 60, [h, l, rest @ ..]) if self.connected => {
                        let size = usize::from(u16::from_be_bytes([*h, *l]));
                        if size == 0 || rest.len() < size + 2 || rest[size..size + 2] == [0, 0] {
                            return Err(Malformed);
                        }
                        if kind & 6 == 4 {
                            let id = [rest[size], rest[size + 1]];
                            if self.inflight.get(&id).is_some_and(|old| old != body) {
                                return Err(Malformed);
                            }
                            self.inflight.insert(id, body.to_vec());
                            return Ok(vec![80, 2, id[0], id[1]]);
                        }
                        self.published.push(body.to_vec());
                        Ok(vec![64, 2, rest[size], rest[size + 1]])
                    }
                    (16, [0, 4, 77, 81, 84, 84, 4, flags @ (0 | 2), _, _, 0, n, id @ ..])
                        if !self.connected
                            && usize::from(*n) == id.len()
                            && (*flags == 2 || !id.is_empty()) =>
                    {
                        let resume = *flags == 0 && self.client.as_deref() == Some(id);
                        if !resume {
                            self.inflight.clear();
                            self.subscriptions.clear()
                        }
                        self.client = (*flags == 0).then(|| id.to_vec());
                        self.connected = true;
                        Ok(vec![32, 2, u8::from(resume), 0])
                    }
                    _ if !self.connected => Err(Disconnected),
                    (224, []) => {
                        self.connected = false;
                        Ok(vec![])
                    }
                    (192, []) => Ok(vec![208, 0]),
                    (48, [0, n, rest @ ..]) if *n > 0 && usize::from(*n) <= rest.len() => {
                        self.published.push(body.to_vec());
                        Ok(vec![])
                    }
                    _ => Err(Malformed),
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let mut d = Device::default();
        let write = vec![6, 0, 1, 0, 9];
        assert!(d
            .exchange(Protocol::ModbusPdu, write.clone(), Fault::Timeout)
            .is_err());
        assert!(d.registers.is_empty());
        d.exchange(Protocol::ModbusPdu, write, Fault::None).unwrap();
        assert_eq!(
            d.exchange(Protocol::ModbusPdu, vec![3, 0, 1, 0, 1], Fault::None)
                .unwrap(),
            [3, 2, 0, 9]
        );
        assert_eq!(
            d.exchange(Protocol::Mqtt, vec![192, 0], Fault::None),
            Err(Error::Disconnected)
        );
    }
}
impl Device {
    pub fn uart_lines(&mut self, chunk: &[u8], fault: Fault) -> Result<Vec<Vec<u8>>, Error> {
        if matches!(fault, Fault::Disconnect) {
            self.pending.clear()
        }
        let mut out = vec![];
        for b in self.exchange(Protocol::Uart, chunk.to_vec(), fault)? {
            if b == 10 {
                out.push(std::mem::take(&mut self.pending))
            } else if self.pending.len() == 4096 {
                self.pending.clear();
                return Err(Error::Malformed);
            } else {
                self.pending.push(b)
            }
        }
        Ok(out)
    }
}
#[test]
fn fragments() {
    let mut d = Device::default();
    assert!(d.uart_lines(b"ab", Fault::None).unwrap().is_empty());
    assert_eq!(d.uart_lines(b"c\n", Fault::Flip(0)).unwrap(), [b"abb"]);
    assert!(d
        .exchange(
            Protocol::ModbusPdu,
            vec![16, 255, 255, 0, 2, 4, 0, 1, 0, 2],
            Fault::None
        )
        .is_err());
    assert!(d.registers.is_empty());
    d.exchange(
        Protocol::ModbusPdu,
        vec![16, 0, 1, 0, 2, 4, 0, 1, 0, 2],
        Fault::None,
    )
    .unwrap();
    assert_eq!(d.registers[&2], 2);
}
#[test]
fn exactly_once_after_disconnect() {
    let mut device = Device::default();
    let connect = vec![16, 13, 0, 4, 77, 81, 84, 84, 4, 0, 0, 0, 0, 1, 65];
    for packet in [
        connect.clone(),
        vec![130, 6, 0, 1, 0, 1, 97, 2],
        vec![52, 6, 0, 1, 97, 0, 3, 89],
        vec![60, 6, 0, 1, 97, 0, 3, 89],
    ] {
        device
            .exchange(Protocol::Mqtt, packet, Fault::None)
            .unwrap();
    }
    assert!(device.published.is_empty());
    assert_eq!(
        device.exchange(Protocol::Mqtt, vec![], Fault::Disconnect),
        Err(Error::Disconnected)
    );
    device
        .exchange(Protocol::Mqtt, connect, Fault::None)
        .unwrap();
    assert_eq!(device.subscriptions.get("a"), Some(&2));
    for _ in 0..2 {
        device
            .exchange(Protocol::Mqtt, vec![98, 2, 0, 3], Fault::None)
            .unwrap();
    }
    assert_eq!(device.published, [vec![0, 1, 97, 0, 3, 89]]);
}
