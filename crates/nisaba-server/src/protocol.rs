//! Wire format of the `/sync` WebSocket. See `PROTOCOL.md` for the prose version.
//!
//! One binary frame is `u32 header length (big endian) | JSON header | blobs`.
//! The header lists the blob lengths in `blob_lens`, so Loro updates and
//! version vectors travel as raw bytes, with no base64.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

/// Doc id of the vault manifest. Real ids never start with `_`.
pub const MANIFEST_ID: &str = "_manifest";

/// Close codes. Auth is checked before the upgrade, so a bad token is an
/// HTTP 401 and never reaches these.
pub mod close {
    /// Malformed frame, text frame, or a message before `hello`.
    pub const BAD_MESSAGE: u16 = 4000;
    /// `v` in the header is not [`super::PROTOCOL_VERSION`].
    pub const VERSION_MISMATCH: u16 = 4002;
    /// The workspace named in `hello` does not exist on this server.
    pub const UNKNOWN_WORKSPACE: u16 = 4004;
    /// The workspace stopped while the socket was open.
    pub const INTERNAL: u16 = 1011;
    /// The server is shutting down or restarting. Reconnect later.
    pub const RESTART: u16 = 1012;
}

/// Messages from client to server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    /// First message. Blobs: one encoded version vector per id in `dirty`.
    Hello {
        workspace: String,
        #[serde(default)]
        last_seq: i64,
        #[serde(default)]
        dirty: Vec<String>,
    },
    /// One Loro update for one doc. Blob: the update.
    Update {
        id: String,
        #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
        reference: Option<u64>,
    },
    /// Answer to `sync.need`. Blobs: one update per id.
    Push { ids: Vec<String> },
    /// Presence (cursors). Relayed to the other clients, never stored. Blob: opaque.
    Eph { id: String },
}

/// Outcome of one pushed update, inside `pushed`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushAck {
    pub id: String,
    /// Seq of the stored row. None when the update added nothing new.
    pub seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Messages from server to client.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    /// Reply to `hello`. Blobs: one per entry of `docs` (ids may repeat: a
    /// snapshot followed by later updates), then one server version vector
    /// per entry of `need`. The client is up to date with `seq` once it has
    /// imported the blobs.
    Sync {
        seq: i64,
        docs: Vec<String>,
        need: Vec<String>,
    },
    /// Reply to `push`, after everything in it is stored.
    Pushed { seq: i64, acks: Vec<PushAck> },
    /// Reply to `update`, after it is stored. `seq` is None when the update
    /// added nothing new. `copy` is set when the update created a second
    /// version of an existing doc and was stored as a conflict copy instead.
    Ack {
        id: String,
        #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
        reference: Option<u64>,
        seq: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<String>,
    },
    /// A stored update from someone else or from the server. Blob: the update.
    Update { id: String, seq: i64 },
    /// Relayed presence. Blob: opaque.
    Eph { id: String },
    Error {
        code: String,
        msg: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
        reference: Option<u64>,
    },
}

/// Error codes in [`ServerMsg::Error`].
pub mod code {
    pub const BAD_MESSAGE: &str = "bad_message";
    pub const VERSION_MISMATCH: &str = "version_mismatch";
    pub const UNKNOWN_WORKSPACE: &str = "unknown_workspace";
    pub const BAD_UPDATE: &str = "bad_update";
    pub const MISSING_DEPS: &str = "missing_deps";
    /// The doc was split into a conflict copy and this update mixes both
    /// versions. Drop the local replica and fetch the doc and its copy again.
    pub const CONFLICT_COPY: &str = "conflict_copy";
    pub const STORAGE: &str = "storage";
}

#[derive(Serialize)]
struct OutEnvelope<'a, M: Serialize> {
    v: u32,
    #[serde(flatten)]
    msg: &'a M,
    blob_lens: Vec<usize>,
}

#[derive(Deserialize)]
struct InEnvelope<M> {
    #[serde(flatten)]
    msg: M,
    #[serde(default)]
    blob_lens: Vec<usize>,
}

/// Encode a message and its blobs into one frame.
pub fn encode<M: Serialize>(msg: &M, blobs: &[&[u8]]) -> Vec<u8> {
    let header = serde_json::to_vec(&OutEnvelope {
        v: PROTOCOL_VERSION,
        msg,
        blob_lens: blobs.iter().map(|b| b.len()).collect(),
    })
    .expect("protocol messages always serialise");
    let total = 4 + header.len() + blobs.iter().map(|b| b.len()).sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&(header.len() as u32).to_be_bytes());
    out.extend_from_slice(&header);
    for b in blobs {
        out.extend_from_slice(b);
    }
    out
}

#[derive(Debug, PartialEq)]
pub enum DecodeError {
    /// The frame is not `length | JSON | blobs`, or the JSON has no numeric `v`.
    Malformed(String),
    /// The header carries another protocol version.
    Version(u64),
    /// Right version, but the message is not one this side understands.
    Unknown(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Malformed(m) => write!(f, "malformed frame: {m}"),
            DecodeError::Version(v) => write!(
                f,
                "protocol version {v} is not supported, this server speaks {PROTOCOL_VERSION}"
            ),
            DecodeError::Unknown(m) => write!(f, "unknown message: {m}"),
        }
    }
}

/// Decode a frame. The version is checked before the message type, so an
/// old or new client always gets a version error rather than a parse error.
pub fn decode<M: for<'de> Deserialize<'de>>(
    frame: &[u8],
) -> Result<(M, Vec<Vec<u8>>), DecodeError> {
    let malformed = |m: &str| DecodeError::Malformed(m.to_string());
    if frame.len() < 4 {
        return Err(malformed("shorter than the length prefix"));
    }
    let len = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
    let header = frame
        .get(4..4 + len)
        .ok_or_else(|| malformed("header length past the end"))?;
    let value: serde_json::Value =
        serde_json::from_slice(header).map_err(|e| DecodeError::Malformed(e.to_string()))?;
    let v = value
        .get("v")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| malformed("header has no numeric v"))?;
    if v != PROTOCOL_VERSION as u64 {
        return Err(DecodeError::Version(v));
    }
    let env: InEnvelope<M> =
        serde_json::from_value(value).map_err(|e| DecodeError::Unknown(e.to_string()))?;
    let mut blobs = Vec::with_capacity(env.blob_lens.len());
    let mut at = 4 + len;
    for n in env.blob_lens {
        let end = at
            .checked_add(n)
            .filter(|&e| e <= frame.len())
            .ok_or_else(|| malformed("blob past the end"))?;
        blobs.push(frame[at..end].to_vec());
        at = end;
    }
    if at != frame.len() {
        return Err(malformed("trailing bytes after the last blob"));
    }
    Ok((env.msg, blobs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let msg = ClientMsg::Hello {
            workspace: "main".into(),
            last_seq: 7,
            dirty: vec!["a".into()],
        };
        let frame = encode(&msg, &[b"xyz"]);
        let (back, blobs): (ClientMsg, _) = decode(&frame).unwrap();
        assert_eq!(back, msg);
        assert_eq!(blobs, vec![b"xyz".to_vec()]);
    }

    #[test]
    fn version_checked_first() {
        let mut frame = Vec::new();
        let h = br#"{"v":9,"t":"nonsense"}"#;
        frame.extend_from_slice(&(h.len() as u32).to_be_bytes());
        frame.extend_from_slice(h);
        assert_eq!(
            decode::<ClientMsg>(&frame).unwrap_err(),
            DecodeError::Version(9)
        );
    }

    #[test]
    fn rejects_truncated_frames() {
        let frame = encode(&ClientMsg::Eph { id: "a".into() }, &[b"12345"]);
        assert!(matches!(
            decode::<ClientMsg>(&frame[..frame.len() - 1]),
            Err(DecodeError::Malformed(_))
        ));
        assert!(matches!(
            decode::<ClientMsg>(b"\xff\xff"),
            Err(DecodeError::Malformed(_))
        ));
    }
}
