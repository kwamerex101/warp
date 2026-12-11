use serde_json::json;

use super::*;

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn discovery_json(version: u64, port: i64, token: &str, pid: i64) -> Vec<u8> {
    json!({"version": version, "port": port, "token": token, "pid": pid})
        .to_string()
        .into_bytes()
}

#[test]
fn parses_valid_discovery_file() {
    let discovery = parse_discovery(&discovery_json(1, 51234, TOKEN, 1234)).unwrap();
    assert_eq!(discovery.port, 51234);
    assert_eq!(discovery.pid, 1234);
    assert_eq!(discovery.token, TOKEN);
}

#[test]
fn accepts_uppercase_hex_token_and_extra_whitespace() {
    let bytes = format!(
        "{{ \"version\": 1, \"port\": 1, \"token\": \"{}\", \"pid\": 7 }}\n",
        TOKEN.to_uppercase()
    );
    assert!(parse_discovery(bytes.as_bytes()).is_ok());
}

#[test]
fn rejects_unsupported_version() {
    assert_eq!(
        parse_discovery(&discovery_json(2, 51234, TOKEN, 1234)),
        Err(DiscoveryError::UnsupportedVersion(2))
    );
}

#[test]
fn rejects_out_of_range_port() {
    assert_eq!(
        parse_discovery(&discovery_json(1, 0, TOKEN, 1234)),
        Err(DiscoveryError::InvalidPort(0))
    );
    assert_eq!(
        parse_discovery(&discovery_json(1, 65536, TOKEN, 1234)),
        Err(DiscoveryError::InvalidPort(65536))
    );
    assert!(matches!(
        parse_discovery(&discovery_json(1, -1, TOKEN, 1234)),
        Err(DiscoveryError::Malformed(_))
    ));
}

#[test]
fn rejects_badly_shaped_tokens() {
    for token in [
        &TOKEN[..63],
        &format!("{TOKEN}0"),
        &TOKEN.replace('a', "g"),
        "",
    ] {
        assert_eq!(
            parse_discovery(&discovery_json(1, 51234, token, 1234)),
            Err(DiscoveryError::InvalidToken),
            "token {token:?}"
        );
    }
}

#[test]
fn rejects_invalid_pid() {
    assert_eq!(
        parse_discovery(&discovery_json(1, 51234, TOKEN, 0)),
        Err(DiscoveryError::InvalidPid(0))
    );
    assert_eq!(
        parse_discovery(&discovery_json(1, 51234, TOKEN, i64::from(i32::MAX) + 1)),
        Err(DiscoveryError::InvalidPid(i64::from(i32::MAX) + 1))
    );
}

#[test]
fn rejects_malformed_json_and_missing_fields() {
    assert!(matches!(
        parse_discovery(b"not json"),
        Err(DiscoveryError::Malformed(_))
    ));
    assert!(matches!(
        parse_discovery(br#"{"version": 1, "port": 51234, "pid": 1}"#),
        Err(DiscoveryError::Malformed(_))
    ));
}

#[test]
fn discovery_debug_redacts_token() {
    let discovery = parse_discovery(&discovery_json(1, 51234, TOKEN, 1234)).unwrap();
    let debug = format!("{discovery:?}");
    assert!(!debug.contains(TOKEN));
    assert!(debug.contains("51234"));
}

#[test]
fn current_process_is_alive() {
    assert!(is_process_alive(std::process::id() as i32));
}

#[test]
fn input_events_serialize_to_wire_format() {
    let cases = [
        (
            InputEvent::Tap { x: 0.5, y: 0.4 },
            r#"{"type":"tap","x":0.5,"y":0.4}"#,
        ),
        (
            InputEvent::Drag {
                points: vec![[0.1, 0.2], [0.3, 0.4]],
                duration_ms: 300,
                flick: false,
            },
            r#"{"type":"drag","points":[[0.1,0.2],[0.3,0.4]],"durationMs":300,"flick":false}"#,
        ),
        (
            InputEvent::Scroll {
                x: 0.5,
                y: 0.5,
                dx: 0.,
                dy: -0.1,
            },
            r#"{"type":"scroll","x":0.5,"y":0.5,"dx":0.0,"dy":-0.1}"#,
        ),
        (
            InputEvent::Text {
                text: "hi".to_string(),
            },
            r#"{"type":"text","text":"hi"}"#,
        ),
        (InputEvent::Home, r#"{"type":"home"}"#),
    ];
    for (event, expected) in cases {
        assert_eq!(serde_json::to_string(&event).unwrap(), expected);
    }
}

#[test]
fn embed_request_serializes_to_wire_format() {
    assert_eq!(
        serde_json::to_string(&EmbedRequest { active: false }).unwrap(),
        r#"{"active":false}"#
    );
}

#[test]
fn status_parses_wire_format() {
    let status: Status = serde_json::from_str(
        r#"{"connected": true, "width": 1179, "height": 2556, "control": "wda", "controlReady": true, "frameSeq": 812}"#,
    )
    .unwrap();
    assert_eq!(
        status,
        Status {
            connected: true,
            width: 1179,
            height: 2556,
            control: ControlPath::Wda,
            control_ready: true,
            frame_seq: 812,
        }
    );
    let status: Status = serde_json::from_str(
        r#"{"connected": false, "width": 0, "height": 0, "control": "something-new", "controlReady": false, "frameSeq": 0}"#,
    )
    .unwrap();
    assert_eq!(status.control, ControlPath::Unknown);
}

#[test]
fn decodes_jpeg_into_raw_asset_bytes() {
    let image = image::RgbImage::from_pixel(4, 2, image::Rgb([200, 10, 10]));
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    let frame = decode_frame(9, &jpeg).unwrap();
    assert_eq!(frame.seq, 9);
    assert_eq!(frame.size, Vector2I::new(4, 2));
    assert!(frame.bytes.starts_with(b"warp-img:"));
    assert!(decode_frame(1, b"not a jpeg").is_err());
}

#[test]
fn converts_jpeg_screenshot_to_png() {
    let image = image::RgbImage::from_pixel(4, 2, image::Rgb([10, 200, 10]));
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    let png = jpeg_to_png(&jpeg).unwrap();
    assert_eq!(image::guess_format(&png).unwrap(), image::ImageFormat::Png);
    let decoded = image::load_from_memory(&png).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (4, 2));
    assert!(matches!(
        jpeg_to_png(b"not a jpeg"),
        Err(ClientError::Decode(_))
    ));
}
