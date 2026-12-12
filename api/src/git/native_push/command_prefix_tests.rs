use super::*;
use crate::git::upload::{pkt_line, pkt_line_length};

const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";

fn command(refname: &str) -> Vec<u8> {
    pkt_line(format!("{OLD} {NEW} {refname}\0report-status side-band-64k\n").as_bytes())
}

fn flushed(buffer: &[u8]) -> Result<Option<usize>, ApiError> {
    let mut offset = 0;
    while let Some(header) = buffer.get(offset..offset + 4) {
        let length = pkt_line_length(header)
            .ok_or_else(|| ApiError::bad_request("invalid Git receive-pack command"))?;
        if length == 0 {
            return Ok(Some(offset));
        }
        offset += length;
    }
    Ok(None)
}

async fn read_until_flush(body: Body, deadline: Duration) -> Result<(usize, Body), ApiError> {
    let (flush, buffered, rest) = read_command_prefix(body, deadline, flushed).await?;
    Ok((flush, replay(buffered, rest)))
}

#[tokio::test]
async fn reading_commands_replays_the_whole_body() {
    let mut first = command("refs/heads/agent-1");
    let mut rest = first.split_off(20);
    let flush = first.len() + rest.len();
    rest.extend_from_slice(b"0000PACK-data-follows");
    let expected = [first.clone(), rest.clone()].concat();
    let body = Body::from_stream(stream::iter([
        Ok::<_, std::io::Error>(Bytes::from(first)),
        Ok(Bytes::from(rest)),
    ]));

    let (read_flush, replayed) = read_until_flush(body, Duration::from_secs(5))
        .await
        .unwrap();

    assert_eq!(read_flush, flush);
    let replayed = axum::body::to_bytes(replayed, usize::MAX).await.unwrap();
    assert_eq!(replayed.as_ref(), expected.as_slice());
}

#[tokio::test]
async fn reading_commands_rejects_a_body_without_a_flush() {
    let body = Body::from(command("refs/heads/agent-1"));
    assert!(
        read_until_flush(body, Duration::from_secs(5))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn reading_commands_stops_at_the_deadline_when_the_client_stalls() {
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(1);
    sender
        .send(Ok(Bytes::from(command("refs/heads/agent-1"))))
        .await
        .unwrap();
    let body = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver));

    let read = tokio::time::timeout(
        Duration::from_secs(5),
        read_until_flush(body, Duration::from_millis(100)),
    )
    .await
    .expect("the command read must end at its deadline");

    assert!(read.is_err());
    drop(sender);
}
