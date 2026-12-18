//! Length-prefixed JSON framing.

use anyhow::{Context, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME: usize = 16 * 1024 * 1024;

pub fn encode<T: Serialize>(msg: &T) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(msg)?;
    if body.len() > MAX_FRAME {
        bail!("frame too large: {} bytes", body.len());
    }
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub async fn write_frame<W, T>(w: &mut W, msg: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    w.write_all(&encode(msg)?).await?;
    Ok(())
}

/// Returns `Ok(None)` on clean EOF at a frame boundary.
pub async fn read_frame<R, T>(r: &mut R) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let Some(body) = read_body(r).await? else {
        return Ok(None);
    };
    Ok(Some(
        serde_json::from_slice(&body).context("malformed frame")?,
    ))
}

/// A frame read by `read_message`: one this build knows, or one from a newer
/// build that it doesn't (a request, push or value added since).
#[derive(Debug)]
pub enum Frame<T> {
    Known(T),
    /// Valid JSON that isn't a `T` this build knows.
    Unknown {
        /// Its `req`, when it has one: the request it asks, or answers.
        req: Option<crate::ReqId>,
        /// Its `t`, when it has one, e.g. `free_disk`.
        t: Option<String>,
        /// Why it didn't decode.
        error: String,
    },
}

/// Like `read_frame`, but a frame from a newer build doesn't end the stream: it
/// comes back as `Frame::Unknown` for the reader to answer or skip, so the two
/// builds keep talking (`PROTOCOL` moves only on breaking changes). Only bytes
/// that aren't JSON at all are an error. A frame this build knows is decoded
/// once, as `read_frame` does.
pub async fn read_message<R, T>(r: &mut R) -> Result<Option<Frame<T>>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let Some(body) = read_body(r).await? else {
        return Ok(None);
    };
    decode(&body).map(Some)
}

/// One frame's body as `Frame`.
pub fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<Frame<T>> {
    let error = match serde_json::from_slice(body) {
        Ok(msg) => return Ok(Frame::Known(msg)),
        Err(e) => e,
    };
    let value: serde_json::Value = serde_json::from_slice(body).context("malformed frame")?;
    Ok(Frame::Unknown {
        req: value.get("req").and_then(serde_json::Value::as_u64),
        t: value.get("t").and_then(|t| t.as_str()).map(String::from),
        error: error.to_string(),
    })
}

async fn read_body<R: AsyncRead + Unpin>(r: &mut R) -> Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        bail!("frame too large: {len} bytes");
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await.context("truncated frame")?;
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    #[tokio::test]
    async fn round_trip() {
        let msgs = vec![
            ClientMsg::Spawn {
                req: 1,
                spec: SpawnSpec {
                    command: vec!["claude".into()],
                    cwd: Some("/tmp".into()),
                    name: None,
                    size: Size { cols: 80, rows: 24 },
                    env: vec![
                        ("SSH_AUTH_SOCK".into(), Some("/tmp/a".into())),
                        ("DISPLAY".into(), None),
                    ],
                    worktree: Some("fix".into()),
                    hidden: false,
                    ..Default::default()
                },
            },
            ClientMsg::Input {
                session: 3,
                data: vec![0x1b, b'[', b'A', 0xff],
            },
            ClientMsg::Here,
            ClientMsg::Presence { req: 4 },
        ];
        let mut buf = Vec::new();
        for m in &msgs {
            write_frame(&mut buf, m).await.unwrap();
        }
        let mut rd = buf.as_slice();
        for m in &msgs {
            let got: ClientMsg = read_frame(&mut rd).await.unwrap().unwrap();
            assert_eq!(&got, m);
        }
        assert!(read_frame::<_, ClientMsg>(&mut rd).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn rejects_oversized_length() {
        let frame = (MAX_FRAME as u32 + 1).to_be_bytes();
        let mut rd = &frame[..];
        assert!(read_frame::<_, ClientMsg>(&mut rd).await.is_err());
    }

    #[tokio::test]
    async fn truncated_body_is_error() {
        let mut frame = encode(&ClientMsg::List { req: 7 }).unwrap();
        frame.truncate(frame.len() - 1);
        let mut rd = frame.as_slice();
        assert!(read_frame::<_, ClientMsg>(&mut rd).await.is_err());
    }

    #[test]
    fn decode_tells_a_newer_frame_from_garbage() {
        let known = encode(&ClientMsg::List { req: 3 }).unwrap();
        assert!(matches!(
            decode::<ClientMsg>(&known[4..]).unwrap(),
            Frame::Known(ClientMsg::List { req: 3 })
        ));
        let newer = br#"{"t":"from_the_future","req":5}"#;
        match decode::<ClientMsg>(newer).unwrap() {
            Frame::Unknown { req, t, .. } => {
                assert_eq!(req, Some(5));
                assert_eq!(t.as_deref(), Some("from_the_future"));
            }
            other => panic!("{other:?}"),
        }
        // A known message with a field it doesn't know still reads.
        assert!(matches!(
            decode::<ClientMsg>(br#"{"t":"list","req":4,"later":true}"#).unwrap(),
            Frame::Known(ClientMsg::List { req: 4 })
        ));
        assert!(decode::<ClientMsg>(b"not json").is_err());
    }
}
