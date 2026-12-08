use crate::messages::{
    AudioFramePacket, FileChunkPacket, SessionMessage, SessionPacket, VideoCodecId,
    VideoFramePacket,
};
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Maximum control/signaling JSON frame size (4 MiB).
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// Maximum binary video frame size (16 MiB).
pub const MAX_VIDEO_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Maximum binary file chunk packet size (4 MiB).
pub const MAX_FILE_CHUNK_BYTES: usize = 4 * 1024 * 1024;
/// Maximum binary audio frame size (512 KiB).
pub const MAX_AUDIO_FRAME_BYTES: usize = 512 * 1024;

const PACKET_TAG_CONTROL: u8 = 0x01;
const PACKET_TAG_VIDEO: u8 = 0x02;
const PACKET_TAG_FILE_DATA: u8 = 0x03;
const PACKET_TAG_AUDIO: u8 = 0x04;
const VIDEO_HEADER_BYTES: usize = 14; // width(2) + height(2) + monitor(1) + codec(1) + ts(8)
const FILE_HEADER_BYTES: usize = 17; // req_id(8) + offset(8) + eof(1)
const AUDIO_HEADER_BYTES: usize = 6; // sample_rate(4) + channels(2)

/// Write a length-prefixed JSON message (4-byte big-endian length + UTF-8 JSON).
pub async fn write_json_frame<W, T>(writer: &mut W, msg: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = serde_json::to_vec(msg).context("failed to serialize message")?;
    if payload.len() > MAX_FRAME_BYTES {
        bail!("frame size {} exceeds max {}", payload.len(), MAX_FRAME_BYTES);
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Read a length-prefixed JSON message. Returns `Ok(None)` on clean EOF.
pub async fn read_json_frame<R, T>(reader: &mut R) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        bail!("invalid frame length: {}", len);
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    let msg = serde_json::from_slice(&payload).context("failed to deserialize message")?;
    Ok(Some(msg))
}

/// Write a tagged SessionPacket (Control JSON or Binary VideoFrame).
pub async fn write_session_packet<W>(writer: &mut W, packet: &SessionPacket) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    match packet {
        SessionPacket::Control(msg) => {
            let payload = serde_json::to_vec(msg).context("failed to serialize SessionMessage")?;
            if payload.len() > MAX_FRAME_BYTES {
                bail!("control frame size {} exceeds max", payload.len());
            }
            let mut header = [0u8; 5];
            header[0] = PACKET_TAG_CONTROL;
            header[1..5].copy_from_slice(&(payload.len() as u32).to_be_bytes());
            writer.write_all(&header).await?;
            writer.write_all(&payload).await?;
            writer.flush().await?;
        }
        SessionPacket::Video(frame) => {
            let total_len = VIDEO_HEADER_BYTES + frame.data.len();
            if total_len > MAX_VIDEO_FRAME_BYTES {
                bail!("video frame size {} exceeds max", total_len);
            }
            let mut header = [0u8; 5 + VIDEO_HEADER_BYTES];
            header[0] = PACKET_TAG_VIDEO;
            header[1..5].copy_from_slice(&(total_len as u32).to_be_bytes());
            header[5..7].copy_from_slice(&frame.width.to_be_bytes());
            header[7..9].copy_from_slice(&frame.height.to_be_bytes());
            header[9] = frame.monitor_index;
            header[10] = frame.codec as u8;
            header[11..19].copy_from_slice(&frame.timestamp_ms.to_be_bytes());
            writer.write_all(&header).await?;
            writer.write_all(&frame.data).await?;
            writer.flush().await?;
        }
        SessionPacket::FileData(chunk) => {
            let total_len = FILE_HEADER_BYTES + chunk.data.len();
            if total_len > MAX_FILE_CHUNK_BYTES {
                bail!("file chunk size {} exceeds max", total_len);
            }
            let mut header = [0u8; 5 + FILE_HEADER_BYTES];
            header[0] = PACKET_TAG_FILE_DATA;
            header[1..5].copy_from_slice(&(total_len as u32).to_be_bytes());
            header[5..13].copy_from_slice(&chunk.req_id.to_be_bytes());
            header[13..21].copy_from_slice(&chunk.offset.to_be_bytes());
            header[21] = if chunk.eof { 1 } else { 0 };
            writer.write_all(&header).await?;
            writer.write_all(&chunk.data).await?;
            writer.flush().await?;
        }
        SessionPacket::Audio(audio) => {
            let total_len = AUDIO_HEADER_BYTES + audio.pcm16_le.len();
            if total_len > MAX_AUDIO_FRAME_BYTES {
                bail!("audio frame size {} exceeds max", total_len);
            }
            let mut header = [0u8; 5 + AUDIO_HEADER_BYTES];
            header[0] = PACKET_TAG_AUDIO;
            header[1..5].copy_from_slice(&(total_len as u32).to_be_bytes());
            header[5..9].copy_from_slice(&audio.sample_rate.to_be_bytes());
            header[9..11].copy_from_slice(&audio.channels.to_be_bytes());
            writer.write_all(&header).await?;
            writer.write_all(&audio.pcm16_le).await?;
            writer.flush().await?;
        }
    }
    Ok(())
}

/// Read a tagged SessionPacket. Returns `Ok(None)` on clean EOF.
pub async fn read_session_packet<R>(reader: &mut R) -> Result<Option<SessionPacket>>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0u8; 5];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let tag = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;

    match tag {
        PACKET_TAG_CONTROL => {
            if len == 0 || len > MAX_FRAME_BYTES {
                bail!("invalid control frame length: {}", len);
            }
            let mut payload = vec![0u8; len];
            reader.read_exact(&mut payload).await?;
            let msg: SessionMessage =
                serde_json::from_slice(&payload).context("failed to deserialize SessionMessage")?;
            Ok(Some(SessionPacket::Control(msg)))
        }
        PACKET_TAG_VIDEO => {
            if len < VIDEO_HEADER_BYTES || len > MAX_VIDEO_FRAME_BYTES {
                bail!("invalid video frame length: {}", len);
            }
            let mut vhdr = [0u8; VIDEO_HEADER_BYTES];
            reader.read_exact(&mut vhdr).await?;
            let width = u16::from_be_bytes([vhdr[0], vhdr[1]]);
            let height = u16::from_be_bytes([vhdr[2], vhdr[3]]);
            let monitor_index = vhdr[4];
            let codec = VideoCodecId::try_from(vhdr[5])?;
            let timestamp_ms = u64::from_be_bytes([
                vhdr[6], vhdr[7], vhdr[8], vhdr[9], vhdr[10], vhdr[11], vhdr[12], vhdr[13],
            ]);
            let mut data = vec![0u8; len - VIDEO_HEADER_BYTES];
            reader.read_exact(&mut data).await?;
            Ok(Some(SessionPacket::Video(VideoFramePacket {
                width,
                height,
                monitor_index,
                codec,
                timestamp_ms,
                data,
            })))
        }
        PACKET_TAG_FILE_DATA => {
            if len < FILE_HEADER_BYTES || len > MAX_FILE_CHUNK_BYTES {
                bail!("invalid file chunk length: {}", len);
            }
            let mut fhdr = [0u8; FILE_HEADER_BYTES];
            reader.read_exact(&mut fhdr).await?;
            let req_id = u64::from_be_bytes(fhdr[0..8].try_into().unwrap());
            let offset = u64::from_be_bytes(fhdr[8..16].try_into().unwrap());
            let eof = fhdr[16] != 0;
            let mut data = vec![0u8; len - FILE_HEADER_BYTES];
            reader.read_exact(&mut data).await?;
            Ok(Some(SessionPacket::FileData(FileChunkPacket {
                req_id,
                offset,
                eof,
                data,
            })))
        }
        PACKET_TAG_AUDIO => {
            if len < AUDIO_HEADER_BYTES || len > MAX_AUDIO_FRAME_BYTES {
                bail!("invalid audio frame length: {}", len);
            }
            let mut ahdr = [0u8; AUDIO_HEADER_BYTES];
            reader.read_exact(&mut ahdr).await?;
            let sample_rate = u32::from_be_bytes(ahdr[0..4].try_into().unwrap());
            let channels = u16::from_be_bytes(ahdr[4..6].try_into().unwrap());
            let mut pcm16_le = vec![0u8; len - AUDIO_HEADER_BYTES];
            reader.read_exact(&mut pcm16_le).await?;
            Ok(Some(SessionPacket::Audio(AudioFramePacket {
                sample_rate,
                channels,
                pcm16_le,
            })))
        }
        other => bail!("unknown session packet tag: 0x{:02x}", other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_session_packet_roundtrip() {
        let (mut client, mut server) = tokio::io::duplex(4096);

        let video = VideoFramePacket {
            width: 1920,
            height: 1080,
            monitor_index: 0,
            codec: VideoCodecId::Jpeg,
            timestamp_ms: 123456789,
            data: vec![0xFF, 0xD8, 0x01, 0x02, 0xFF, 0xD9],
        };

        write_session_packet(&mut client, &SessionPacket::Video(video.clone()))
            .await
            .unwrap();
        write_session_packet(
            &mut client,
            &SessionPacket::Control(SessionMessage::Ping { timestamp_ms: 42 }),
        )
        .await
        .unwrap();

        match read_session_packet(&mut server).await.unwrap().unwrap() {
            SessionPacket::Video(v) => {
                assert_eq!(v.width, 1920);
                assert_eq!(v.height, 1080);
                assert_eq!(v.timestamp_ms, 123456789);
                assert_eq!(v.data, video.data);
            }
            _ => panic!("expected Video packet"),
        }

        match read_session_packet(&mut server).await.unwrap().unwrap() {
            SessionPacket::Control(SessionMessage::Ping { timestamp_ms }) => {
                assert_eq!(timestamp_ms, 42);
            }
            _ => panic!("expected Ping control packet"),
        }
    }
}
