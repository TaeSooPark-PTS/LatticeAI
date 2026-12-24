#[derive(Default)]
pub struct Device {
    pub registers: std::collections::BTreeMap<u16, u16>,
    connected: bool,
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
                [6, a, b, c, d] => {
                    self.registers
                        .insert(u16::from_be_bytes([*a, *b]), u16::from_be_bytes([*c, *d]));
                    Ok(data)
                }
                [3, a, b, 0, 1] => {
                    let [x, y] = self
                        .registers
                        .get(&u16::from_be_bytes([*a, *b]))
                        .ok_or(Malformed)?
                        .to_be_bytes();
                    Ok(vec![3, 2, x, y])
                }
                _ => Err(Malformed),
            },
            Protocol::Mqtt => {
                let [kind, len, body @ ..] = data.as_slice() else {
                    return Err(Malformed);
                };
                if *len >= 128 || usize::from(*len) != body.len() {
                    return Err(Malformed);
                }
                match (*kind, body) {
                    (16, [0, 4, 77, 81, 84, 84, 4, 2, _, _, 0, n, id @ ..])
                        if usize::from(*n) == id.len() =>
                    {
                        self.connected = true;
                        Ok(vec![32, 2, 0, 0])
                    }
                    _ if !self.connected => Err(Disconnected),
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
