use std::sync::atomic::{AtomicU32, Ordering};

/// Request/response header length used when reading response frames.
pub const MESSAGE_HEADER_BYTES: usize = 0x10;
/// Maximum accepted payload size (32 KiB), mirroring Go `proto.MESSAGE_MAX_BYTES`.
pub const MESSAGE_MAX_BYTES: usize = 1 << 15;

/// Protocol command codes, mirroring Go `proto.KMSG_*`.
pub const KMSG_EXCHANGEANNOUNCE: u16 = 0x0002;
pub const KMSG_CMD1: u16 = 0x000d;
pub const KMSG_CMD2: u16 = 0x0fdb;
pub const KMSG_ANNOUNCEMENT: u16 = 0x000a;
pub const KMSG_TODOB: u16 = 0x000b;
pub const KMSG_PING: u16 = 0x0015;
pub const KMSG_HEARTBEAT: u16 = 0x0004;
pub const KMSG_SECURITYCOUNT: u16 = 0x044e;
pub const KMSG_BLOCKINFOMETA: u16 = 0x02c5;
pub const KMSG_BLOCKINFO: u16 = 0x06b9;
pub const KMSG_COMPANYCATEGORY: u16 = 0x02cf;
pub const KMSG_COMPANYCONTENT: u16 = 0x02d0;
pub const KMSG_FINANCEINFO: u16 = 0x0010;
pub const KMSG_HISTORYMINUTETIMEDATE: u16 = 0x0feb;
pub const KMSG_HISTORYTRANSACTIONDATA: u16 = 0x0fb5;
pub const KMSG_INDEXBARS: u16 = 0x0523;
pub const KMSG_VOLUMEPROFILE: u16 = 0x051a;
pub const KMSG_INDEXMOMENTUM: u16 = 0x051c;
pub const KMSG_INDEXINFO: u16 = 0x051d;
pub const KMSG_SECURITYBARS: u16 = 0x0523;
pub const KMSG_SECURITYBARS_OFFSET: u16 = 0x052d;
pub const KMSG_MINUTETIMEDATA: u16 = 0x0537;
pub const KMSG_SECURITYLIST: u16 = 0x044d;
pub const KMSG_SECURITYLIST_OLD: u16 = 0x0450;
pub const KMSG_SECURITYFEATURE452: u16 = 0x0452;
pub const KMSG_QUOTESLIST: u16 = 0x054b;
pub const KMSG_QUOTES: u16 = 0x054c;
pub const KMSG_QUOTESENCRYPT: u16 = 0x0547;
pub const KMSG_SECURITYQUOTES: u16 = 0x053e;
pub const KMSG_TOPBOARD: u16 = 0x053f;
pub const KMSG_UNUSUAL: u16 = 0x0563;
pub const KMSG_AUCTION: u16 = 0x056a;
pub const KMSG_CHARTSAMPLING: u16 = 0x0fd1;
pub const KMSG_HISTORYORDERS: u16 = 0x0fb4;
pub const KMSG_TRANSACTIONDATA: u16 = 0x0fc5;
pub const KMSG_TRANSACTIONDATA_TRANS: u16 = 0x0fc6;
pub const KMSG_TODOFDE: u16 = 0x0fde;
pub const KMSG_XDXRINFO: u16 = 0x000f;
pub const KMSG_EXLOGIN: u16 = 0x2454;
pub const KMSG_EXSERVERINFO: u16 = 0x2455;
pub const KMSG_EXCOUNT: u16 = 0x23f0;
pub const KMSG_EXCATEGORYLIST: u16 = 0x23f4;
pub const KMSG_EXLIST: u16 = 0x23f5;
pub const KMSG_EXLIST_EXTRA: u16 = 0x23f6;
pub const KMSG_EXKLINE: u16 = 0x23ff;
pub const KMSG_EXHISTORYTRANSACTION: u16 = 0x2412;
pub const KMSG_EXTABLE: u16 = 0x2422;
pub const KMSG_EXTABLEDETAIL: u16 = 0x2423;
pub const KMSG_EXFILEMETA: u16 = 0x2458;
pub const KMSG_EXFILEDOWNLOAD: u16 = 0x2459;
pub const KMSG_EXQUOTESLIST: u16 = 0x2484;
pub const KMSG_EXQUOTES_EXPERIMENT1: u16 = 0x2487;
pub const KMSG_EXQUOTES_EXPERIMENT2: u16 = 0x2488;
pub const KMSG_EXKLINE2: u16 = 0x2489;
pub const KMSG_EXQUOTESINGLE: u16 = 0x23fa;
pub const KMSG_EXQUOTES: u16 = 0x248a;
pub const KMSG_EXQUOTES2: u16 = 0x23fb;
pub const KMSG_EXTICKCHART: u16 = 0x248b;
pub const KMSG_EXHISTORYTICKCHART: u16 = 0x248c;
pub const KMSG_EXCHARTSAMPLING: u16 = 0x254d;
pub const KMSG_EXMAPPING2562: u16 = 0x2562;
pub const KMSG_MACSERVERINFO: u16 = 0x120f;
pub const KMSG_MACFILELIST: u16 = 0x1215;
pub const KMSG_MACFILEDOWNLOAD: u16 = 0x1217;
pub const KMSG_EXBOARDLIST: u16 = 0x1231;
pub const KMSG_MACCAPITALFLOW: u16 = 0x1218;
pub const KMSG_MACSYMBOLINFO: u16 = 0x122a;
pub const KMSG_MACSYMBOLQUOTES: u16 = 0x122b;
pub const KMSG_MACTRANSACTIONS: u16 = 0x122f;
pub const KMSG_MACMARKETMONITOR: u16 = 0x1237;
pub const KMSG_MACSYMBOLBELONGBOARD: u16 = 0x1218;
pub const KMSG_MACBOARDMEMBERS: u16 = 0x122c;
pub const KMSG_MACQUOTES: u16 = 0x122d;
pub const KMSG_MACSYMBOLBARS: u16 = 0x122e;
pub const KMSG_MACAUCTION: u16 = 0x123d;
pub const KMSG_MACTICKCHARTS: u16 = 0x123e;
pub const KMSG_MACKLINEOFFSET: u16 = 0x124a;
pub const KMSG_CLIENT264B: u16 = 0x264b;
pub const KMSG_CLIENT26AC: u16 = 0x26ac;
pub const KMSG_CLIENT26AD: u16 = 0x26ad;
pub const KMSG_CLIENT26AE: u16 = 0x26ae;
pub const KMSG_CLIENT26B1: u16 = 0x26b1;

static SEQ_ID: AtomicU32 = AtomicU32::new(0);

/// Returns the next globally unique request sequence id.
pub fn next_seq_id() -> u32 {
    SEQ_ID.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

/// Request header, 12 bytes on the wire.
///
/// Layout: `zip:u8`, `seq_id:u32`, `packet_type:u8`, `pkg_len1:u16`,
/// `pkg_len2:u16`, `method:u16` (all little-endian).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReqHeader {
    pub zip: u8,
    pub seq_id: u32,
    pub packet_type: u8,
    pub pkg_len1: u16,
    pub pkg_len2: u16,
    pub method: u16,
}

impl ReqHeader {
    /// Builds a standard request header with the shared `0x0c / 0x01` flags.
    pub fn new(method: u16) -> Self {
        Self {
            zip: 0x0c,
            seq_id: next_seq_id(),
            packet_type: 0x01,
            pkg_len1: 0,
            pkg_len2: 0,
            method,
        }
    }

    /// Builds a header with an explicit sequence id (used by fixtures/tests).
    pub fn with_seq(method: u16, seq_id: u32) -> Self {
        Self {
            zip: 0x0c,
            seq_id,
            packet_type: 0x01,
            pkg_len1: 0,
            pkg_len2: 0,
            method,
        }
    }

    /// Encodes the header and payload into the final request frame.
    pub fn encode(&mut self, payload: &[u8]) -> crate::Result<Vec<u8>> {
        let len = u16::try_from(payload.len())
            .map_err(|_| crate::Error::Encode(format!("payload too large: {}", payload.len())))?;
        self.pkg_len1 = len;
        self.pkg_len2 = len;
        let mut out = Vec::with_capacity(12 + payload.len());
        out.push(self.zip);
        out.extend_from_slice(&self.seq_id.to_le_bytes());
        out.push(self.packet_type);
        out.extend_from_slice(&self.pkg_len1.to_le_bytes());
        out.extend_from_slice(&self.pkg_len2.to_le_bytes());
        out.extend_from_slice(&self.method.to_le_bytes());
        out.extend_from_slice(payload);
        Ok(out)
    }

    /// Encodes just the 12-byte header (length fields must already be set).
    pub fn to_bytes(&self) -> [u8; 12] {
        let mut out = [0u8; 12];
        out[0] = self.zip;
        out[1..5].copy_from_slice(&self.seq_id.to_le_bytes());
        out[5] = self.packet_type;
        out[6..8].copy_from_slice(&self.pkg_len1.to_le_bytes());
        out[8..10].copy_from_slice(&self.pkg_len2.to_le_bytes());
        out[10..12].copy_from_slice(&self.method.to_le_bytes());
        out
    }
}

/// Response header, 16 bytes on the wire.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RespHeader {
    pub i1: u32,
    pub i2: u8,
    pub seq_id: u32,
    pub i3: u8,
    pub method: u16,
    pub zip_size: u16,
    pub un_zip_size: u16,
}

impl RespHeader {
    /// Decodes a 16-byte response header.
    pub fn parse(bytes: &[u8]) -> crate::Result<Self> {
        if bytes.len() < MESSAGE_HEADER_BYTES {
            return Err(crate::Error::Decode(format!(
                "response header too short: {}",
                bytes.len()
            )));
        }
        Ok(Self {
            i1: u32::from_le_bytes(bytes[0..4].try_into().expect("4 bytes")),
            i2: bytes[4],
            seq_id: u32::from_le_bytes(bytes[5..9].try_into().expect("4 bytes")),
            i3: bytes[9],
            method: u16::from_le_bytes(bytes[10..12].try_into().expect("2 bytes")),
            zip_size: u16::from_le_bytes(bytes[12..14].try_into().expect("2 bytes")),
            un_zip_size: u16::from_le_bytes(bytes[14..16].try_into().expect("2 bytes")),
        })
    }

    /// Encodes the header (used by fixtures/mock servers).
    pub fn to_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&self.i1.to_le_bytes());
        out[4] = self.i2;
        out[5..9].copy_from_slice(&self.seq_id.to_le_bytes());
        out[9] = self.i3;
        out[10..12].copy_from_slice(&self.method.to_le_bytes());
        out[12..14].copy_from_slice(&self.zip_size.to_le_bytes());
        out[14..16].copy_from_slice(&self.un_zip_size.to_le_bytes());
        out
    }
}

/// Encodes a request frame with an explicit `pkg_len` value.
///
/// Some TDX protocols deliberately declare a length two bytes larger than the
/// actual payload, so the caller must be able to override the computed length.
pub fn encode_frame(header: &ReqHeader, pkg_len: u16, payload: &[u8]) -> Vec<u8> {
    let mut header = *header;
    header.pkg_len1 = pkg_len;
    header.pkg_len2 = pkg_len;
    let mut out = Vec::with_capacity(12 + payload.len());
    out.extend_from_slice(&header.to_bytes());
    out.extend_from_slice(payload);
    out
}

/// Parses a raw response frame (header + payload), returning the header and payload.
pub fn parse_frame(frame: &[u8]) -> crate::Result<(RespHeader, &[u8])> {
    let header = RespHeader::parse(frame)?;
    let size = header.zip_size as usize;
    if size > MESSAGE_MAX_BYTES {
        return Err(crate::Error::TooLarge(size));
    }
    if frame.len() < MESSAGE_HEADER_BYTES + size {
        return Err(crate::Error::Decode(format!(
            "frame payload truncated: need {}, got {}",
            MESSAGE_HEADER_BYTES + size,
            frame.len()
        )));
    }
    Ok((
        header,
        &frame[MESSAGE_HEADER_BYTES..MESSAGE_HEADER_BYTES + size],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_header_is_twelve_bytes() {
        let mut header = ReqHeader::with_seq(KMSG_SECURITYCOUNT, 7);
        let frame = header.encode(&[1, 2, 3]).unwrap();
        assert_eq!(frame.len(), 15);
        assert_eq!(frame[0], 0x0c);
        assert_eq!(u32::from_le_bytes(frame[1..5].try_into().unwrap()), 7);
        assert_eq!(frame[5], 0x01);
        assert_eq!(u16::from_le_bytes(frame[6..8].try_into().unwrap()), 3);
        assert_eq!(u16::from_le_bytes(frame[8..10].try_into().unwrap()), 3);
        assert_eq!(
            u16::from_le_bytes(frame[10..12].try_into().unwrap()),
            KMSG_SECURITYCOUNT
        );
    }

    #[test]
    fn response_header_roundtrip() {
        let header = RespHeader {
            i1: 0x01020304,
            i2: 0x05,
            seq_id: 0x06070809,
            i3: 0x0a,
            method: KMSG_SECURITYQUOTES,
            zip_size: 0x10,
            un_zip_size: 0x20,
        };
        assert_eq!(RespHeader::parse(&header.to_bytes()).unwrap(), header);
    }

    #[test]
    fn sequence_ids_increase() {
        let a = next_seq_id();
        let b = next_seq_id();
        assert!(b > a);
    }
}
