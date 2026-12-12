use std::io::{self, Cursor, Read, Write};

use flate2::{write::ZlibEncoder, Compression};
use tdx::protocol::{decode, encode, read_from, Frame, Response, RESPONSE_MARKER, RESPONSE_PREFIX};
use tdx::Error;

const GO_RESPONSE: &str = concat!(
    "b1cb74001c00000000000d005100bd00",
    "789c6378c1cecb252ace6066c5b4898987b9050ed1f90cc5b74c18a5bc18c1b43490",
    "fecff09c81819191f13fc3c9f3bb169f5e7dfefeb5ef57f7199a305009308208e5b32",
    "bb6bcbf70148712002d7f1e13",
);

fn from_hex(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0);
    (0..hex.len())
        .step_by(2)
        .map(|offset| u8::from_str_radix(&hex[offset..offset + 2], 16).unwrap())
        .collect()
}

fn response(body: &[u8], raw_length: u16) -> Vec<u8> {
    let mut bytes = RESPONSE_MARKER.to_vec();
    bytes.push(0x1c);
    bytes.extend_from_slice(&0x1234_5678u32.to_le_bytes());
    bytes.push(0x42);
    bytes.extend_from_slice(&0x052du16.to_le_bytes());
    bytes.extend_from_slice(&u16::try_from(body.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(&raw_length.to_le_bytes());
    bytes.extend_from_slice(body);
    bytes
}

#[test]
fn request_matches_exact_go_golden() {
    let frame = Frame {
        msg_id: 1,
        control: 1,
        r#type: 0x000d,
        data: vec![1],
        ..Frame::default()
    };
    assert_eq!(frame.prefix, 0x0c);
    assert_eq!(
        frame.encode().unwrap(),
        from_hex("0c0100000001030003000d0001")
    );
    assert_eq!(encode(&frame).unwrap(), frame.encode().unwrap());
}

#[test]
fn request_prefix_override_zero_default_and_little_endian_fields() {
    let mut frame = Frame {
        msg_id: 0x1234_5678,
        control: 0x1c,
        r#type: 0x052d,
        prefix: 0x01,
        ..Frame::default()
    };
    assert_eq!(
        frame.encode().unwrap(),
        from_hex("01785634121c020002002d05")
    );
    frame.prefix = 0;
    assert_eq!(frame.encode().unwrap()[0], 0x0c);
}

#[test]
fn request_rejects_length_overflow_without_wrapping() {
    let mut frame = Frame {
        data: vec![0; usize::from(u16::MAX) - 2],
        ..Frame::default()
    };
    let encoded = frame.encode().unwrap();
    assert_eq!(&encoded[6..10], &[0xff, 0xff, 0xff, 0xff]);
    frame.data.push(0);
    assert!(matches!(frame.encode(), Err(Error::InvalidData(_))));
}

#[test]
fn uncompressed_response_preserves_all_header_fields() {
    let bytes = response(b"hello", 5);
    let decoded = Response::decode(&bytes).unwrap();
    assert_eq!(decoded.prefix, RESPONSE_PREFIX);
    assert_eq!(decoded.control, 0x1c);
    assert_eq!(decoded.msg_id, 0x1234_5678);
    assert_eq!(decoded.unknown, 0x42);
    assert_eq!(decoded.r#type, 0x052d);
    assert_eq!(decoded.zip_length, 5);
    assert_eq!(decoded.raw_length, 5);
    assert_eq!(decoded.data.as_slice(), b"hello");
    assert_eq!(decode(&response(b"", 0)).unwrap().data.as_slice(), b"");
}

#[test]
fn error_control_bit_is_not_a_codec_failure_matching_go() {
    let mut bytes = response(b"error", 5);
    bytes[4] = 0x0c;
    assert_eq!(decode(&bytes).unwrap().control, 0x0c);
}

#[test]
fn decodes_original_go_zlib_fixture() {
    let bytes = from_hex(GO_RESPONSE);
    let decoded = decode(&bytes).unwrap();
    assert_eq!(decoded.prefix, RESPONSE_PREFIX);
    assert_eq!(decoded.control, 0x1c);
    assert_eq!(decoded.msg_id, 0);
    assert_eq!(decoded.unknown, 0);
    assert_eq!(decoded.r#type, 0x000d);
    assert_eq!(decoded.zip_length, 81);
    assert_eq!(decoded.raw_length, 189);
    assert_eq!(decoded.data.len(), 189);
}

#[test]
fn decodes_small_embedded_zlib_vector() {
    let body = from_hex("789ccb48cdc9c90700062c0215");
    let decoded = decode(&response(&body, 5)).unwrap();
    assert_eq!(decoded.data.as_slice(), b"hello");
    assert_eq!(decoded.zip_length, 13);
    assert_eq!(decoded.raw_length, 5);
}

#[test]
fn decode_rejects_bad_marker_truncation_and_extra_bytes() {
    let bytes = response(b"hello", 5);
    for end in 0..bytes.len() {
        assert!(matches!(decode(&bytes[..end]), Err(Error::InvalidData(_))));
    }
    let mut invalid = bytes.clone();
    invalid[0] ^= 1;
    assert!(matches!(decode(&invalid), Err(Error::InvalidData(_))));
    let mut extra = bytes;
    extra.push(0);
    assert!(matches!(decode(&extra), Err(Error::InvalidData(_))));
}

#[test]
fn decode_rejects_invalid_zlib_and_incorrect_raw_lengths() {
    assert!(matches!(
        decode(&response(b"not zlib", 1)),
        Err(Error::InvalidData(_))
    ));
    let body = from_hex("789ccb48cdc9c90700062c0215");
    for raw_length in [0, 4, 6] {
        assert!(matches!(
            decode(&response(&body, raw_length)),
            Err(Error::InvalidData(_))
        ));
    }
    let mut corrupt = body;
    *corrupt.last_mut().unwrap() ^= 1;
    assert!(matches!(
        decode(&response(&corrupt, 5)),
        Err(Error::InvalidData(_))
    ));
}

#[test]
fn decompression_output_is_bounded_by_advertised_raw_length() {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&vec![b'x'; 64 * 1024]).unwrap();
    let compressed = encoder.finish().unwrap();
    assert!(matches!(
        decode(&response(&compressed, 16)),
        Err(Error::InvalidData(_))
    ));
}

#[test]
fn stream_scan_handles_every_alignment_and_preserves_next_frame() {
    let first = from_hex(GO_RESPONSE);
    let second = response(b"second", 6);
    for noise_length in 0..8 {
        let mut noise = vec![0x7f; noise_length];
        // Partial and overlapping marker candidates must not hide the real marker.
        noise.extend_from_slice(&[0xb1, 0xb1, 0xcb, 0x74]);
        let mut stream = noise.clone();
        stream.extend_from_slice(&first);
        stream.extend_from_slice(&second);
        let mut cursor = Cursor::new(stream);
        assert_eq!(read_from(&mut cursor).unwrap(), first);
        assert_eq!(cursor.position() as usize, noise.len() + first.len());
        assert_eq!(
            Response::read_from(&mut cursor).unwrap().data.as_slice(),
            b"second"
        );
    }
}

struct Fragmented<R>(R);

impl<R: Read> Read for Fragmented<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = buffer.len().min(1);
        self.0.read(&mut buffer[..length])
    }
}

#[test]
fn stream_accepts_short_reads() {
    let bytes = from_hex(GO_RESPONSE);
    let mut reader = Fragmented(Cursor::new(bytes.clone()));
    assert_eq!(read_from(&mut reader).unwrap(), bytes);
}

#[test]
fn stream_rejects_truncated_header_and_body_as_unexpected_eof() {
    let bytes = response(b"hello", 5);
    for end in 0..bytes.len() {
        let mut reader = Cursor::new(&bytes[..end]);
        assert!(matches!(
            read_from(&mut reader),
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof
        ));
    }
}

#[test]
fn a_bad_body_does_not_discard_the_next_valid_frame() {
    let first = response(b"not zlib", 1);
    let second = response(b"next", 4);
    let mut stream = first;
    stream.extend_from_slice(&second);
    let mut reader = Cursor::new(stream);
    assert!(matches!(
        Response::read_from(&mut reader),
        Err(Error::InvalidData(_))
    ));
    assert_eq!(
        Response::read_from(&mut reader).unwrap().data.as_slice(),
        b"next"
    );
}
