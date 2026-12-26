//! Answering the application over a pair of pipes.

use std::sync::Arc;

use lattice_control_core::protocol::{
    ControlCall, ControlMessage, ControlReply, Greeting, Numbered, CONTROL_PROTOCOL,
};
use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_ipc_proto::{read_frame, write_frame};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use super::session::ControlSession;

/// Answers that may wait to be written.
const QUEUE: usize = 64;
/// Calls that may run at once before the other end counts as broken.
const MAX_RUNNING: usize = 256;

async fn answer(session: &ControlSession, call: ControlCall) -> HarnessResult<ControlReply> {
    match call {
        ControlCall::Status => Ok(ControlReply::Status(session.status().await)),
        ControlCall::Observe(query) => session.observe(query).await.map(ControlReply::Observed),
        ControlCall::Capture(query) => session
            .capture(query)
            .await
            .map(|picture| ControlReply::Captured(Box::new(picture))),
        ControlCall::Outline => session
            .outline()
            .await
            .map(|outline| ControlReply::Outlined(Box::new(outline))),
        ControlCall::PointOut { places } => {
            session.point_out(places).await.map(|()| ControlReply::Done)
        }
        ControlCall::Step(step) => Ok(ControlReply::Stepped(session.step(*step).await)),
        ControlCall::Hello { .. } | ControlCall::Stop { .. } | ControlCall::Reset => {
            Err(HarnessError::invalid("this call is answered in order"))
        }
    }
}

fn stop(session: &ControlSession, reason: &str) {
    if !session.switch().engaged() {
        session.switch().engage(reason);
    }
}

/// Serves one application until it closes its end. Whatever was still allowed
/// or held ends with the connection.
pub async fn serve<R, W>(
    session: Arc<ControlSession>,
    greeting: Greeting,
    mut reader: R,
    mut writer: W,
) -> HarnessResult<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out, mut queue) = mpsc::channel::<ControlMessage>(QUEUE);
    let (stops, mut stopped) = watch::channel(String::new());
    let mut writing = JoinSet::new();
    writing.spawn(async move {
        loop {
            let message = tokio::select! {
                biased;
                Ok(()) = stopped.changed() => ControlMessage::Stopped {
                    reason: stopped.borrow_and_update().clone(),
                },
                message = queue.recv() => match message {
                    Some(message) => message,
                    None => return,
                },
            };
            if write_frame(&mut writer, &message).await.is_err() {
                return;
            }
        }
    });
    session
        .switch()
        .on_engage(move |reason| stops.send_modify(|why| *why = reason.to_string()));
    let mut greeted = false;
    let mut running = JoinSet::new();
    let ended = loop {
        let Numbered { id, call } = match read_frame(&mut reader).await {
            Ok(Some(call)) => call,
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        };
        let ready = match call {
            ControlCall::Hello { protocol } if protocol == CONTROL_PROTOCOL => {
                greeted = true;
                Ok(Ok(ControlReply::Hello(greeting.clone())))
            }
            ControlCall::Hello { protocol } => Ok(Err(HarnessError::unsupported(format!(
                "control protocol {protocol}"
            )))),
            _ if !greeted => Ok(Err(HarnessError::invalid(
                "the first call must be a greeting",
            ))),
            ControlCall::Stop { reason } => {
                stop(&session, &reason);
                Ok(Ok(ControlReply::Done))
            }
            ControlCall::Reset => {
                session.switch().reset();
                Ok(Ok(ControlReply::Done))
            }
            call => Err(call),
        };
        while running.try_join_next().is_some() {}
        if running.len() >= MAX_RUNNING {
            break Err(HarnessError::ipc("too many calls at once"));
        }
        let (session, out) = (session.clone(), out.clone());
        running.spawn(async move {
            let result = match ready {
                Ok(result) => result,
                Err(call) => answer(&session, call).await,
            };
            let _closed = out.send(ControlMessage::Answer { id, result }).await;
        });
    };
    stop(&session, "the application closed");
    while running.join_next().await.is_some() {}
    drop(out);
    while writing.join_next().await.is_some() {}
    ended
}
