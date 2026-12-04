use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::mpsc::{channel, Receiver, Sender};

type Spill = Arc<Mutex<VecDeque<String>>>;

fn lock(spill: &Spill) -> MutexGuard<'_, VecDeque<String>> {
    spill
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) struct PieceWriter {
    tx: Sender<String>,
    spill: Spill,
}

pub(crate) struct PieceReader {
    rx: Receiver<String>,
    spill: Spill,
}

pub(crate) fn piece_channel(capacity: usize) -> (PieceWriter, PieceReader) {
    let (tx, rx) = channel(capacity.max(1));
    let spill = Spill::default();
    (
        PieceWriter {
            tx,
            spill: Arc::clone(&spill),
        },
        PieceReader { rx, spill },
    )
}

impl PieceWriter {
    pub(crate) fn push(&self, piece: &str) -> bool {
        if self.tx.is_closed() {
            return false;
        }
        let mut spill = lock(&self.spill);
        if !spill.is_empty() {
            spill.push_back(piece.to_string());
            return true;
        }
        match self.tx.try_send(piece.to_string()) {
            Ok(()) => true,
            Err(TrySendError::Full(piece)) => {
                spill.push_back(piece);
                true
            }
            Err(TrySendError::Closed(_)) => false,
        }
    }
}

impl PieceReader {
    pub(crate) async fn next_batch(&mut self) -> Option<Vec<String>> {
        let first = self.rx.recv().await?;
        let mut batch = vec![first];
        if self.rx.is_empty() {
            batch.extend(lock(&self.spill).drain(..));
        }
        Some(batch)
    }

    pub(crate) fn drain(&mut self) -> Vec<String> {
        let mut batch = Vec::new();
        while let Ok(piece) = self.rx.try_recv() {
            batch.push(piece);
        }
        batch.extend(lock(&self.spill).drain(..));
        batch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_burst_larger_than_the_channel_keeps_every_piece_in_order() {
        let (writer, mut reader) = piece_channel(2);
        for index in 0..7 {
            assert!(writer.push(&format!("p{index}")));
        }
        let mut seen = reader.next_batch().await.unwrap_or_default();
        seen.extend(reader.next_batch().await.unwrap_or_default());
        assert!(writer.push("p7"));
        seen.extend(reader.drain());
        let expected: Vec<String> = (0..8).map(|index| format!("p{index}")).collect();
        assert_eq!(seen, expected);
    }

    #[tokio::test]
    async fn a_dropped_reader_stops_the_writer() {
        let (writer, reader) = piece_channel(1);
        drop(reader);
        assert!(!writer.push("lost"));
    }
}
