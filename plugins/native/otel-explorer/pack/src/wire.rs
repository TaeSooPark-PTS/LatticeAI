//! The protobuf wire format, as far as OTLP needs it.

/// What is wrong with a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

pub type Read<T> = Result<T, Damaged>;

/// Most levels of messages in messages.
pub const DEEPEST: u32 = 64;

/// The value of a field.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field<'a> {
    Varint(u64),
    Eight(u64),
    Four(u32),
    Bytes(&'a [u8]),
}

impl<'a> Field<'a> {
    pub fn bytes(self) -> Read<&'a [u8]> {
        match self {
            Self::Bytes(bytes) => Ok(bytes),
            _ => Err(Damaged),
        }
    }

    pub fn text(self) -> Read<String> {
        self.bytes()
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
    }

    pub fn number(self) -> Read<u64> {
        match self {
            Self::Varint(value) | Self::Eight(value) => Ok(value),
            Self::Four(value) => Ok(value.into()),
            Self::Bytes(_) => Err(Damaged),
        }
    }

    pub fn real(self) -> Read<f64> {
        match self {
            Self::Eight(bits) => Ok(f64::from_bits(bits)),
            _ => Err(Damaged),
        }
    }

    /// A signed number that was folded so that small ones stay short.
    pub fn folded(self) -> Read<i32> {
        let value = self.number()? as u32;
        Ok((value >> 1) as i32 ^ -((value & 1) as i32))
    }

    /// Adds one or many numbers of eight bytes. Lists come packed into one field or one by one.
    pub fn add_eights(self, list: &mut Vec<u64>) -> Read<()> {
        match self {
            Self::Eight(bits) => list.push(bits),
            Self::Bytes(bytes) if bytes.len().is_multiple_of(8) => {
                list.extend(bytes.as_chunks::<8>().0.iter().map(|one| eight(one)));
            }
            _ => return Err(Damaged),
        }
        Ok(())
    }

    pub fn add_varints(self, list: &mut Vec<u64>) -> Read<()> {
        match self {
            Self::Varint(value) => list.push(value),
            Self::Bytes(bytes) => {
                let mut rest = Fields { rest: bytes };
                while !rest.rest.is_empty() {
                    list.push(rest.varint()?);
                }
            }
            _ => return Err(Damaged),
        }
        Ok(())
    }
}

fn eight(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .rev()
        .fold(0, |value, byte| value << 8 | u64::from(*byte))
}

/// The fields of one message.
#[derive(Debug, Clone, Copy)]
pub struct Fields<'a> {
    rest: &'a [u8],
}

pub fn fields(message: &[u8]) -> Fields<'_> {
    Fields { rest: message }
}

impl<'a> Fields<'a> {
    fn varint(&mut self) -> Read<u64> {
        let mut value = 0_u64;
        for place in 0..10 {
            let (byte, rest) = self.rest.split_first().ok_or(Damaged)?;
            self.rest = rest;
            value |= u64::from(byte & 0x7F) << (7 * place);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(Damaged)
    }

    fn take(&mut self, length: u64) -> Read<&'a [u8]> {
        let length = usize::try_from(length).map_err(|_| Damaged)?;
        let (taken, rest) = self.rest.split_at_checked(length).ok_or(Damaged)?;
        self.rest = rest;
        Ok(taken)
    }

    /// The next field with its number, or nothing at the end.
    pub fn next(&mut self) -> Read<Option<(u64, Field<'a>)>> {
        if self.rest.is_empty() {
            return Ok(None);
        }
        let key = self.varint()?;
        let field = match key & 7 {
            0 => Field::Varint(self.varint()?),
            1 => Field::Eight(eight(self.take(8)?)),
            2 => {
                let length = self.varint()?;
                Field::Bytes(self.take(length)?)
            }
            5 => Field::Four(eight(self.take(4)?) as u32),
            _ => return Err(Damaged),
        };
        if key >> 3 == 0 {
            return Err(Damaged);
        }
        Ok(Some((key >> 3, field)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_field_is_read() {
        let message = [
            0x08, 0x96, 0x01, 0x11, 1, 0, 0, 0, 0, 0, 0, 0, 0x1A, 2, b'h', b'i', 0x25, 7, 0, 0, 0,
        ];
        let mut fields = fields(&message);
        assert_eq!(fields.next(), Ok(Some((1, Field::Varint(150)))));
        assert_eq!(fields.next(), Ok(Some((2, Field::Eight(1)))));
        assert_eq!(fields.next(), Ok(Some((3, Field::Bytes(b"hi")))));
        assert_eq!(fields.next(), Ok(Some((4, Field::Four(7)))));
        assert_eq!(fields.next(), Ok(None));
        assert_eq!(Field::Varint(3).folded(), Ok(-2));
        assert_eq!(Field::Varint(4).folded(), Ok(2));
    }

    #[test]
    fn damaged_messages_are_errors() {
        for message in [
            &[0x08][..],
            &[0x0A, 5, 1],
            &[0x0B],
            &[0x02, 0],
            &[0x11, 0, 0],
            &[0xFF; 12],
            &[0x0A, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F],
        ] {
            assert_eq!(fields(message).next(), Err(Damaged), "{message:?}");
        }
    }
}
