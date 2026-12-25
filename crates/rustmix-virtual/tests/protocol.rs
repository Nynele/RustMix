//! End-to-end loopback protocol tests for `rustmix-virtual`.

use std::io::{Read, Write};
use std::net::TcpStream;

use rustmix_virtual::protocol::{
    HEADER_SIZE, OP_REP_DEVLIST, OP_REP_IMPORT, OP_REQ_DEVLIST, OP_REQ_IMPORT, ST_OK,
    USBIP_CMD_SUBMIT, USBIP_DIR_IN, USBIP_DIR_OUT, USBIP_RET_SUBMIT, USBIP_VERSION,
};
use rustmix_virtual::{BYTES_PER_MS, RustMixChannel, UsbIpServer, create_all_channels};

#[allow(clippy::too_many_arguments)]
fn send_submit(
    stream: &mut TcpStream,
    seqnum: u32,
    direction: u32,
    ep: u32,
    transfer_buffer_length: u32,
    number_of_packets: u32,
    setup: [u8; 8],
    data: &[u8],
) {
    let mut h = [0u8; HEADER_SIZE];
    h[0..4].copy_from_slice(&USBIP_CMD_SUBMIT.to_be_bytes());
    h[4..8].copy_from_slice(&seqnum.to_be_bytes());
    h[8..12].copy_from_slice(&0x0001_0001u32.to_be_bytes());
    h[12..16].copy_from_slice(&direction.to_be_bytes());
    h[16..20].copy_from_slice(&ep.to_be_bytes());
    h[24..28].copy_from_slice(&transfer_buffer_length.to_be_bytes());
    h[32..36].copy_from_slice(&number_of_packets.to_be_bytes());
    h[40..48].copy_from_slice(&setup);
    stream.write_all(&h).expect("write submit header");
    if direction == USBIP_DIR_OUT && !data.is_empty() {
        stream.write_all(data).expect("write submit data");
    }
}

fn read_ret_submit(stream: &mut TcpStream) -> (i32, u32, Vec<u8>) {
    let mut h = [0u8; HEADER_SIZE];
    stream.read_exact(&mut h).expect("read ret header");
    assert_eq!(
        u32::from_be_bytes([h[0], h[1], h[2], h[3]]),
        USBIP_RET_SUBMIT
    );
    let direction = u32::from_be_bytes([h[12], h[13], h[14], h[15]]);
    let status = i32::from_be_bytes([h[20], h[21], h[22], h[23]]);
    let actual_len = u32::from_be_bytes([h[24], h[25], h[26], h[27]]);
    let data = if direction == USBIP_DIR_IN && actual_len > 0 {
        let mut buf = vec![0u8; actual_len as usize];
        stream.read_exact(&mut buf).expect("read ret data");
        buf
    } else {
        Vec::new()
    };
    (status, actual_len, data)
}

#[test]
fn devlist_exports_all_five_rustmix_channels() {
    let mut server = UsbIpServer::start(0, create_all_channels(40)).expect("start server");
    let mut stream = TcpStream::connect(server.local_addr()).expect("connect");

    let mut req = [0u8; 8];
    req[0..2].copy_from_slice(&USBIP_VERSION.to_be_bytes());
    req[2..4].copy_from_slice(&OP_REQ_DEVLIST.to_be_bytes());
    stream.write_all(&req).expect("send devlist");

    let mut hdr = [0u8; 12];
    stream.read_exact(&mut hdr).expect("read devlist header");
    assert_eq!(u16::from_be_bytes([hdr[0], hdr[1]]), USBIP_VERSION);
    assert_eq!(u16::from_be_bytes([hdr[2], hdr[3]]), OP_REP_DEVLIST);
    assert_eq!(u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]), ST_OK);
    assert_eq!(u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]), 5);

    drop(stream);
    server.shutdown();
}

#[test]
fn import_enumerate_and_stream_pcm_over_loopback() {
    let game = RustMixChannel::Game.create_device(40);
    let ring = game.ring.clone();
    let mut server = UsbIpServer::start(0, vec![game]).expect("start server");
    let mut stream = TcpStream::connect(server.local_addr()).expect("connect");

    // OP_REQ_IMPORT for busid "1-1"
    let mut req = [0u8; 40];
    req[0..2].copy_from_slice(&USBIP_VERSION.to_be_bytes());
    req[2..4].copy_from_slice(&OP_REQ_IMPORT.to_be_bytes());
    req[8..11].copy_from_slice(b"1-1");
    stream.write_all(&req).expect("send import");

    let mut rep = [0u8; 8 + 312];
    stream.read_exact(&mut rep).expect("read import reply");
    assert_eq!(u16::from_be_bytes([rep[2], rep[3]]), OP_REP_IMPORT);
    assert_eq!(u32::from_be_bytes([rep[4], rep[5], rep[6], rep[7]]), ST_OK);

    // GET_DESCRIPTOR (Device)
    send_submit(
        &mut stream,
        1,
        USBIP_DIR_IN,
        0,
        18,
        0,
        [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 18, 0],
        &[],
    );
    let (status, len, desc) = read_ret_submit(&mut stream);
    assert_eq!(status, 0);
    assert_eq!(len, 18);
    assert_eq!(desc[0], 18);
    assert_eq!(desc[1], 0x01);

    // Stream 1 ms of PCM audio OUT to EP1
    let pcm = vec![0x42u8; BYTES_PER_MS];
    #[allow(clippy::cast_possible_truncation)]
    let pcm_len = pcm.len() as u32;
    send_submit(&mut stream, 2, USBIP_DIR_OUT, 1, pcm_len, 0, [0u8; 8], &pcm);
    let (status, actual, _) = read_ret_submit(&mut stream);
    assert_eq!(status, 0);
    assert_eq!(actual, pcm_len);

    let mut captured = vec![0u8; BYTES_PER_MS];
    assert_eq!(ring.pop(&mut captured), BYTES_PER_MS);
    assert_eq!(captured, pcm);

    let server_stats = server.stats();
    assert_eq!(server_stats.devices_attached, 1);
    assert_eq!(server_stats.audio_bytes_received, u64::from(pcm_len));

    drop(stream);
    server.shutdown();
}
