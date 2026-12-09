use crate::codec::{gbk_to_utf8, local_datetime_normalized};
use crate::protocols::common::Protocol;
use crate::protocols::raw::hex_encode;
use crate::wire::{
    ReqHeader, RespHeader, KMSG_ANNOUNCEMENT, KMSG_EXCHANGEANNOUNCE, KMSG_HEARTBEAT, KMSG_PING,
};
use crate::{Error, Result};

/// Exchange announcement reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct ExchangeAnnouncementReply {
    pub version: u8,
    pub content: String,
}

/// Exchange announcement protocol (empty request payload).
#[derive(Debug, Clone)]
pub struct ExchangeAnnouncement {
    header: ReqHeader,
}

impl ExchangeAnnouncement {
    pub fn new() -> Self {
        let mut header = ReqHeader::new(KMSG_EXCHANGEANNOUNCE);
        header.packet_type = 0x01;
        Self { header }
    }

    pub fn with_seq(seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_EXCHANGEANNOUNCE, seq_id);
        header.packet_type = 0x01;
        Self { header }
    }
}

impl Default for ExchangeAnnouncement {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for ExchangeAnnouncement {
    type Reply = ExchangeAnnouncementReply;

    fn method(&self) -> u16 {
        KMSG_EXCHANGEANNOUNCE
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        Ok(crate::protocols::common::frame(&self.header, 2, &[]))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.is_empty() {
            return Err(Error::Decode(
                "exchange announcement response empty".to_string(),
            ));
        }
        Ok(ExchangeAnnouncementReply {
            version: data[0],
            content: gbk_to_utf8(&data[1..]),
        })
    }
}

/// Heartbeat reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct HeartBeatReply {
    pub date: u32,
}

/// Heartbeat protocol.
#[derive(Debug, Clone)]
pub struct HeartBeat {
    header: ReqHeader,
}

impl HeartBeat {
    pub fn new() -> Self {
        let mut header = ReqHeader::new(KMSG_HEARTBEAT);
        header.packet_type = 0x01;
        Self { header }
    }

    pub fn with_seq(seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_HEARTBEAT, seq_id);
        header.packet_type = 0x01;
        Self { header }
    }
}

impl Default for HeartBeat {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for HeartBeat {
    type Reply = HeartBeatReply;

    fn method(&self) -> u16 {
        KMSG_HEARTBEAT
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        Ok(crate::protocols::common::frame(&self.header, 2, &[]))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 10 {
            return Err(Error::Decode("heartbeat response too short".to_string()));
        }
        Ok(HeartBeatReply {
            date: u32::from_le_bytes([data[6], data[7], data[8], data[9]]),
        })
    }
}

/// Service announcement reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct AnnouncementReply {
    pub has_content: bool,
    pub expire_date: String,
    pub title: String,
    pub author: String,
    pub content: String,
}

/// Service announcement protocol.
#[derive(Debug, Clone)]
pub struct Announcement {
    header: ReqHeader,
}

impl Announcement {
    pub fn new() -> Self {
        let mut header = ReqHeader::new(KMSG_ANNOUNCEMENT);
        header.packet_type = 0x01;
        Self { header }
    }

    pub fn with_seq(seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_ANNOUNCEMENT, seq_id);
        header.packet_type = 0x01;
        Self { header }
    }
}

impl Default for Announcement {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for Announcement {
    type Reply = AnnouncementReply;

    fn method(&self) -> u16 {
        KMSG_ANNOUNCEMENT
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        let payload = [0u8; 54];
        Ok(crate::protocols::common::frame(&self.header, 56, &payload))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.is_empty() {
            return Err(Error::Decode("announcement response empty".to_string()));
        }
        if data[0] != 0x01 {
            return Ok(AnnouncementReply::default());
        }
        if data.len() < 11 {
            return Err(Error::Decode("announcement payload too short".to_string()));
        }
        let date_raw = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
        let title_len = usize::from(u16::from_le_bytes([data[5], data[6]]));
        let author_len = usize::from(u16::from_le_bytes([data[7], data[8]]));
        let content_len = usize::from(u16::from_le_bytes([data[9], data[10]]));
        let end = 11 + title_len + author_len + content_len;
        if end > data.len() {
            return Err(Error::Decode("announcement text truncated".to_string()));
        }
        let mut pos = 11usize;
        let title = gbk_to_utf8(&data[pos..pos + title_len]);
        pos += title_len;
        let author = gbk_to_utf8(&data[pos..pos + author_len]);
        pos += author_len;
        let content = gbk_to_utf8(&data[pos..pos + content_len]);
        Ok(AnnouncementReply {
            has_content: true,
            expire_date: format!(
                "{:04}-{:02}-{:02}",
                date_raw / 10000,
                (date_raw % 10000) / 100,
                date_raw % 100
            ),
            title,
            author,
            content,
        })
    }
}

/// Server info reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub struct InfoReply {
    pub delay: u32,
    pub info: String,
    pub content: String,
    pub server_sign: String,
    pub time_now: String,
    pub unknown1: [String; 3],
    pub unknown2: [String; 3],
    pub unknown3: [u16; 3],
    pub region: u16,
    pub maybe_switch: u16,
}

/// Server info protocol.
#[derive(Debug, Clone)]
pub struct Info {
    header: ReqHeader,
}

impl Info {
    pub fn new() -> Self {
        let mut header = ReqHeader::new(KMSG_PING);
        header.packet_type = 0x00;
        Self { header }
    }

    pub fn with_seq(seq_id: u32) -> Self {
        let mut header = ReqHeader::with_seq(KMSG_PING, seq_id);
        header.packet_type = 0x00;
        Self { header }
    }
}

impl Default for Info {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol for Info {
    type Reply = InfoReply;

    fn method(&self) -> u16 {
        KMSG_PING
    }

    fn build_request(&self) -> Result<Vec<u8>> {
        Ok(crate::protocols::common::frame(&self.header, 2, &[]))
    }

    fn parse_response(&self, _header: &RespHeader, data: &[u8]) -> Result<Self::Reply> {
        if data.len() < 427 {
            return Err(Error::Decode("info response too short".to_string()));
        }
        let delay = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        let info = gbk_to_utf8(&data[16..71]);
        let content = gbk_to_utf8(&data[81..336]);
        let server_sign = gbk_to_utf8(&data[336..356]);
        let date_now = u32::from_le_bytes([data[397], data[398], data[399], data[400]]);
        let time_now_raw = u32::from_le_bytes([data[401], data[402], data[403], data[404]]);
        let time_now = if date_now == 0 {
            String::new()
        } else {
            local_datetime_normalized(
                (date_now / 10000) as i32,
                i64::from((date_now % 10000) / 100),
                i64::from(date_now % 100),
                i64::from(time_now_raw / 10000),
                i64::from((time_now_raw % 10000) / 100),
                i64::from(time_now_raw % 100),
            )
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default()
        };
        let unknown1_a = u16::from_le_bytes([data[4], data[5]]);
        let unknown1_b = u16::from_le_bytes([data[14], data[15]]);
        let unknown2_a = u16::from_le_bytes([data[360], data[361]]);
        let unknown2_b = u16::from_le_bytes([data[362], data[363]]);
        let unknown3_b = u16::from_le_bytes([data[391], data[392]]);
        let region = u16::from_le_bytes([data[389], data[390]]);
        let maybe_switch = u16::from_le_bytes([data[395], data[396]]);
        Ok(InfoReply {
            delay,
            info,
            content,
            server_sign,
            time_now,
            unknown1: [
                unknown1_a.to_string(),
                unknown1_b.to_string(),
                hex_encode(&data[6..14]),
            ],
            unknown2: [
                unknown2_a.to_string(),
                unknown2_b.to_string(),
                hex_encode(&data[364..370]),
            ],
            unknown3: [region, unknown3_b, maybe_switch],
            region,
            maybe_switch,
        })
    }
}
