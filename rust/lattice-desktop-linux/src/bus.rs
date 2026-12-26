//! The message bus of the session.

use std::future::{poll_fn, Future};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use lattice_harness_api::{HarnessError, HarnessResult};
use zbus::export::futures_core::Stream;
use zbus::{connection, Connection, MatchRule, Message, MessageStream};

/// How long a program may take for one answer.
pub(crate) const ANSWER: Duration = Duration::from_secs(1);

pub(crate) fn failed<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> HarnessError + '_ {
    move |error| HarnessError::backend("d-bus", format!("{what}: {error}"), true)
}

/// A runtime for a thread that does nothing but talk to the bus.
pub(crate) fn runtime() -> HarnessResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| HarnessError::internal(format!("start a runtime: {error}")))
}

pub(crate) async fn session() -> HarnessResult<Connection> {
    session_within(ANSWER).await
}

/// The session bus, for programs that may take `limit` for one answer.
pub(crate) async fn session_within(limit: Duration) -> HarnessResult<Connection> {
    connection::Builder::session()
        .map_err(failed("find the session bus"))?
        .method_timeout(limit)
        .build()
        .await
        .map_err(failed("join the session bus"))
}

/// Runs all of `work` at the same time and keeps the order of the results.
pub(crate) async fn all<F: Future>(work: impl IntoIterator<Item = F>) -> Vec<F::Output> {
    let mut running: Vec<Pin<Box<F>>> = work.into_iter().map(Box::pin).collect();
    let mut done: Vec<Option<F::Output>> = running.iter().map(|_| None).collect();
    poll_fn(|context| {
        let mut waits = false;
        for (task, result) in running.iter_mut().zip(&mut done) {
            if result.is_none() {
                match task.as_mut().poll(context) {
                    Poll::Ready(output) => *result = Some(output),
                    Poll::Pending => waits = true,
                }
            }
        }
        if waits {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    done.into_iter().flatten().collect()
}

/// Signals of one interface, from one sender only.
pub(crate) async fn signals(
    bus: &Connection,
    sender: &str,
    interface: &str,
) -> HarnessResult<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(sender)
        .and_then(|rule| rule.interface(interface))
        .map_err(failed("listen to signals"))?
        .build();
    MessageStream::for_match_rule(rule, bus, None)
        .await
        .map_err(failed("listen to signals"))
}

pub(crate) async fn next(stream: &mut MessageStream) -> Option<Message> {
    loop {
        match poll_fn(|context| Pin::new(&mut *stream).poll_next(context)).await {
            Some(Ok(message)) => return Some(message),
            Some(Err(_)) => {}
            None => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_keep_the_order_of_the_work() {
        let runtime = runtime().expect("runtime");
        let results = runtime.block_on(all([30u64, 0, 10].map(|wait| async move {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            wait
        })));
        assert_eq!(results, [30, 0, 10]);
    }
}
