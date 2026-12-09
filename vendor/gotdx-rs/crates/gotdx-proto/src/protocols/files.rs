use crate::protocols::common::Protocol;
use crate::wire::{ReqHeader, RespHeader, KMSG_BLOCKINFO, KMSG_BLOCKINFOMETA};
use crate::{Error, Result};

/// Request for remote file metadata.
#[derive(Debug, Clone)]
pub struct GetFileMetaRequest {
    pub filename: [u8; 40],
}

impl Default for GetFileMetaRequest {
    fn default() -> Self {
        Self { filename: [0; 40] }
    }
}

/// Reply for remote file metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct GetFileMetaReply {
    pub size: u32,
    pub unknown1: u8,
    pub hash_value: [u8; 32],
    pub unknown2: u8,
}

/// File metadata protocol.
#[derive(Debug, Clone)]
pub struct GetFileMeta {
    header: ReqHeader,
    request: GetFileMetaRequest,
}

impl GetFileMeta {
    pub fn new(request: GetFileMetaRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_BLOCKINFOMETA);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: GetFileMetaRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_BLOCKINFOMETA, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &GetFileMetaRequest {
        &self.request
    }
}

impl Protocol for GetFileMeta {
    type Reply = GetFileMetaReply;

    fn method(&self) -> u16 {
        KMSG_BLOCKINFOMETA
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        Ok(crate::protocols::common::frame(
            &self.header,
            42,
            &self.request.filename,
        ))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 38 {
            return Err(Error::Decode("file meta response too short".to_string()));
        }
        let mut hash_value = [0u8; 32];
        hash_value.copy_from_slice(&data[5..37]);
        Ok(GetFileMetaReply {
            size: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            unknown1: data[4],
            hash_value,
            unknown2: data[37],
        })
    }
}

/// Request for a file chunk download.
#[derive(Debug, Clone)]
pub struct DownloadFileRequest {
    pub start: u32,
    pub size: u32,
    pub filename: [u8; 300],
}

impl Default for DownloadFileRequest {
    fn default() -> Self {
        Self {
            start: 0,
            size: 0,
            filename: [0; 300],
        }
    }
}

/// Reply for a file chunk download.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct DownloadFileReply {
    pub size: u32,
    pub data: Vec<u8>,
}

/// File chunk download protocol.
#[derive(Debug, Clone)]
pub struct DownloadFile {
    header: ReqHeader,
    request: DownloadFileRequest,
}

impl DownloadFile {
    pub fn new(request: DownloadFileRequest) -> Self {
        let mut header = ReqHeader::new(KMSG_BLOCKINFO);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn with_seq(request: DownloadFileRequest, seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_BLOCKINFO, seq_id);
        header.packet_type = 0x00;
        Self { header, request }
    }

    pub fn request(&self) -> &DownloadFileRequest {
        &self.request
    }
}

impl Protocol for DownloadFile {
    type Reply = DownloadFileReply;

    fn method(&self) -> u16 {
        KMSG_BLOCKINFO
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let mut payload = Vec::with_capacity(308);
        payload.extend_from_slice(&self.request.start.to_le_bytes());
        payload.extend_from_slice(&self.request.size.to_le_bytes());
        payload.extend_from_slice(&self.request.filename);
        Ok(crate::protocols::common::frame(&self.header, 310, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 4 {
            return Err(Error::Decode("download response too short".to_string()));
        }
        let size = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        Ok(DownloadFileReply {
            size,
            data: data[4..].to_vec(),
        })
    }
}
