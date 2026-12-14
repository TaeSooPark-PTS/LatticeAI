use lattice_knowledge::intern::{Symbol, SymbolTable};
use sha2::{Digest, Sha256};

pub fn encode_delta_varint(sorted_doc_ids: &[u32]) -> Box<[u8]> {
    let mut out = Vec::with_capacity(sorted_doc_ids.len() * 2);
    let mut prev = 0u32;
    for (idx, &doc_id) in sorted_doc_ids.iter().enumerate() {
        let mut delta = if idx == 0 {
            doc_id
        } else {
            doc_id.saturating_sub(prev)
        };
        prev = doc_id;
        loop {
            let mut byte = (delta & 0x7f) as u8;
            delta >>= 7;
            if delta != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if delta == 0 {
                break;
            }
        }
    }
    out.into_boxed_slice()
}

pub fn decode_delta_varint(encoded: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut prev = 0u32;
    let mut value = 0u32;
    let mut shift = 0u32;
    let mut first = true;
    for &byte in encoded {
        value |= u32::from(byte & 0x7f).wrapping_shl(shift);
        if (byte & 0x80) == 0 {
            let doc_id = if first {
                first = false;
                value
            } else {
                prev.saturating_add(value)
            };
            out.push(doc_id);
            prev = doc_id;
            value = 0;
            shift = 0;
        } else {
            shift = shift.saturating_add(7);
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct DeltaPostingList {
    doc_freq: u32,
    encoded_docs: Box<[u8]>,
}

impl DeltaPostingList {
    pub fn from_sorted_docs(doc_ids: &[u32]) -> Self {
        Self {
            doc_freq: u32::try_from(doc_ids.len()).unwrap_or(u32::MAX),
            encoded_docs: encode_delta_varint(doc_ids),
        }
    }

    pub fn doc_freq(&self) -> u32 {
        self.doc_freq
    }

    pub fn decode_docs(&self) -> Vec<u32> {
        decode_delta_varint(&self.encoded_docs)
    }

    pub fn encoded_bytes(&self) -> usize {
        self.encoded_docs.len()
    }
}

#[derive(Debug, Clone)]
pub struct CompactLexicalIndex {
    symbols: SymbolTable,
    postings: Box<[DeltaPostingList]>,
}

impl CompactLexicalIndex {
    pub fn build<'a, I, T>(docs: I) -> Self
    where
        I: IntoIterator<Item = (u32, T)>,
        T: IntoIterator<Item = &'a str>,
    {
        let mut symbols = SymbolTable::new();
        let mut raw_postings: Vec<Vec<u32>> = Vec::new();
        for (doc_id, terms) in docs {
            for term in terms {
                let sym = symbols.intern(term);
                let idx = sym.as_usize();
                if idx >= raw_postings.len() {
                    raw_postings.resize_with(idx + 1, Vec::new);
                }
                if let Some(list) = raw_postings.get_mut(idx) {
                    list.push(doc_id);
                }
            }
        }
        let postings: Vec<DeltaPostingList> = raw_postings
            .into_iter()
            .map(|mut list| {
                list.sort_unstable();
                list.dedup();
                DeltaPostingList::from_sorted_docs(&list)
            })
            .collect();
        Self {
            symbols,
            postings: postings.into_boxed_slice(),
        }
    }

    pub fn term_id(&self, term: &str) -> Option<Symbol> {
        self.symbols.get(term)
    }

    pub fn doc_freq(&self, term: &str) -> u32 {
        let Some(sym) = self.symbols.get(term) else {
            return 0;
        };
        self.postings
            .get(sym.as_usize())
            .map_or(0, DeltaPostingList::doc_freq)
    }

    pub fn lookup(&self, term: &str) -> Vec<u32> {
        let Some(sym) = self.symbols.get(term) else {
            return Vec::new();
        };
        self.postings
            .get(sym.as_usize())
            .map_or_else(Vec::new, DeltaPostingList::decode_docs)
    }

    pub fn term_count(&self) -> usize {
        self.symbols.len()
    }

    pub fn heap_bytes(&self) -> usize {
        let posting_bytes: usize = self
            .postings
            .iter()
            .map(|p| p.encoded_bytes() + std::mem::size_of::<DeltaPostingList>())
            .sum();
        self.symbols.heap_bytes() + posting_bytes
    }

    pub fn encode_v2(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(self.heap_bytes() + 64);
        buf.extend_from_slice(COMPACT_BM25_V2_MAGIC);
        buf.extend_from_slice(&COMPACT_BM25_V2_VERSION.to_le_bytes());
        let term_count = u32::try_from(self.symbols.len()).unwrap_or(u32::MAX);
        buf.extend_from_slice(&term_count.to_le_bytes());
        for idx in 0..self.symbols.len() {
            let sym = Symbol(u32::try_from(idx).unwrap_or(u32::MAX));
            let term = self.symbols.resolve(sym).unwrap_or("");
            let bytes = term.as_bytes();
            buf.extend_from_slice(&(u32::try_from(bytes.len()).unwrap_or(u32::MAX)).to_le_bytes());
            buf.extend_from_slice(bytes);
            let list = self.postings.get(idx);
            let doc_freq = list.map_or(0, DeltaPostingList::doc_freq);
            let encoded = list.map_or(&[][..], |l| l.encoded_docs.as_ref());
            buf.extend_from_slice(&doc_freq.to_le_bytes());
            buf.extend_from_slice(
                &(u32::try_from(encoded.len()).unwrap_or(u32::MAX)).to_le_bytes(),
            );
            buf.extend_from_slice(encoded);
        }
        let checksum = Sha256::digest(&buf);
        buf.extend_from_slice(&checksum);
        buf
    }

    pub fn decode_v2(raw: &[u8]) -> Result<Self, String> {
        if raw.len() < COMPACT_BM25_V2_MAGIC.len() + 8 + 32 {
            return Err("compact bm25 v2 buffer too short".to_string());
        }
        let payload_len = raw.len() - 32;
        let expected = &raw[payload_len..];
        let actual = Sha256::digest(&raw[..payload_len]);
        if actual.as_slice() != expected {
            return Err("compact bm25 v2 checksum mismatch".to_string());
        }
        if &raw[0..8] != COMPACT_BM25_V2_MAGIC {
            return Err("compact bm25 v2 invalid magic".to_string());
        }
        let version = u32::from_le_bytes(
            raw[8..12]
                .try_into()
                .map_err(|_| "compact bm25 v2 version slice".to_string())?,
        );
        if version != COMPACT_BM25_V2_VERSION {
            return Err(format!("unsupported compact bm25 version {version}"));
        }
        let term_count = u32::from_le_bytes(
            raw[12..16]
                .try_into()
                .map_err(|_| "compact bm25 v2 count slice".to_string())?,
        ) as usize;
        let mut cursor = 16usize;
        let mut symbols = SymbolTable::new();
        let mut postings = Vec::with_capacity(term_count);
        for _ in 0..term_count {
            if cursor + 4 > payload_len {
                return Err("compact bm25 v2 truncated term length".to_string());
            }
            let tlen = u32::from_le_bytes(
                raw[cursor..cursor + 4]
                    .try_into()
                    .map_err(|_| "term len".to_string())?,
            ) as usize;
            cursor += 4;
            if cursor + tlen + 8 > payload_len {
                return Err("compact bm25 v2 truncated term payload".to_string());
            }
            let term = std::str::from_utf8(&raw[cursor..cursor + tlen])
                .map_err(|_| "compact bm25 v2 invalid utf8 term".to_string())?;
            cursor += tlen;
            let doc_freq = u32::from_le_bytes(
                raw[cursor..cursor + 4]
                    .try_into()
                    .map_err(|_| "doc freq".to_string())?,
            );
            cursor += 4;
            let plen = u32::from_le_bytes(
                raw[cursor..cursor + 4]
                    .try_into()
                    .map_err(|_| "postings len".to_string())?,
            ) as usize;
            cursor += 4;
            if cursor + plen > payload_len {
                return Err("compact bm25 v2 truncated postings".to_string());
            }
            let encoded_docs = raw[cursor..cursor + plen].to_vec().into_boxed_slice();
            cursor += plen;
            symbols.intern(term);
            postings.push(DeltaPostingList {
                doc_freq,
                encoded_docs,
            });
        }
        if cursor != payload_len {
            return Err("compact bm25 v2 trailing bytes".to_string());
        }
        Ok(Self {
            symbols,
            postings: postings.into_boxed_slice(),
        })
    }
}

pub const COMPACT_BM25_V2_MAGIC: &[u8; 8] = b"LATBM252";
pub const COMPACT_BM25_V2_VERSION: u32 = 2;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_varint_round_trips_and_compresses_sorted_doc_ids() {
        let docs: Vec<u32> = (0..1000).map(|i| i * 3 + 5).collect();
        let encoded = encode_delta_varint(&docs);
        assert!(encoded.len() < docs.len() * 2);
        assert_eq!(decode_delta_varint(&encoded), docs);
    }

    #[test]
    fn compact_lexical_index_maps_terms_to_u32_symbols_and_postings() {
        let docs = [
            (0u32, vec!["graph", "memory", "graph"]),
            (4u32, vec!["memory", "vector"]),
            (9u32, vec!["graph", "vector", "agent"]),
        ];
        let index = CompactLexicalIndex::build(docs.iter().map(|(id, t)| (*id, t.iter().copied())));
        assert_eq!(index.term_count(), 4);
        assert_eq!(index.doc_freq("graph"), 2);
        assert_eq!(index.lookup("graph"), vec![0, 9]);
        assert_eq!(index.lookup("memory"), vec![0, 4]);
        assert_eq!(index.lookup("missing"), Vec::<u32>::new());
        assert!(index.term_id("agent").is_some());

        let encoded = index.encode_v2();
        let decoded = CompactLexicalIndex::decode_v2(&encoded).expect("decode v2");
        assert_eq!(decoded.term_count(), 4);
        assert_eq!(decoded.lookup("graph"), vec![0, 9]);
        assert_eq!(decoded.lookup("memory"), vec![0, 4]);
        assert_eq!(decoded.lookup("agent"), vec![9]);

        let mut corrupted = encoded.clone();
        corrupted[16] ^= 0xff;
        assert!(CompactLexicalIndex::decode_v2(&corrupted).is_err());
    }
}
