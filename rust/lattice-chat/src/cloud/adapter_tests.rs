use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn upstream(
    header_delay: Duration,
) -> (OpenAiCompatibleAdapter, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 4096];
        let _ = socket.read(&mut bytes).await.unwrap();
        tokio::time::sleep(header_delay).await;
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        socket
            .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n")
            .await
            .unwrap();
        std::future::pending::<()>().await;
    });
    (
        OpenAiCompatibleAdapter::from_parts("test-key", origin, "mock").expect("adapter"),
        task,
    )
}

#[tokio::test]
async fn stalled_cloud_headers_and_body_report_their_deadlines() {
    let (adapter, worker) = upstream(Duration::from_secs(1)).await;
    let adapter = adapter.with_stream_deadlines(Duration::from_millis(30), Duration::from_secs(1));
    let error = adapter
        .stream("s", "u", "", None, &mut |_| true)
        .await
        .unwrap_err();
    assert!(error.contains("response headers timed out"), "{error}");
    assert!(!error.contains("test-key"));
    worker.abort();

    let (adapter, worker) = upstream(Duration::ZERO).await;
    let adapter = adapter.with_stream_deadlines(Duration::from_secs(1), Duration::from_millis(30));
    let mut pieces = Vec::new();
    let error = adapter
        .stream("s", "u", "", None, &mut |piece| {
            pieces.push(piece.to_owned());
            true
        })
        .await
        .unwrap_err();
    assert_eq!(pieces, ["hi"]);
    assert!(error.contains("idle stream read timed out"), "{error}");
    worker.abort();
}
