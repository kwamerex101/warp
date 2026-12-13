use serde_json::{Value, json};

use super::*;

fn event(text: &str) -> CdpEvent {
    match parse_incoming(text) {
        Some(CdpIncoming::Event(event)) => event,
        other => panic!("expected an event, got {other:?}"),
    }
}

#[test]
fn request_serializes_with_session_id() {
    let request = CdpRequest {
        id: 7,
        method: "Page.navigate",
        params: json!({"url": "https://example.com"}),
        session_id: Some("S1".to_owned()),
    };
    let value: Value = serde_json::from_str(&request.to_json()).unwrap();
    assert_eq!(
        value,
        json!({
            "id": 7,
            "method": "Page.navigate",
            "params": {"url": "https://example.com"},
            "sessionId": "S1",
        })
    );
}

#[test]
fn request_without_session_omits_the_field() {
    let request = CdpRequest {
        id: 1,
        method: "Target.setDiscoverTargets",
        params: json!({"discover": true}),
        session_id: None,
    };
    let value: Value = serde_json::from_str(&request.to_json()).unwrap();
    assert!(value.get("sessionId").is_none());
}

#[test]
fn parses_response_ok_and_error() {
    assert_eq!(
        parse_incoming(r#"{"id":3,"result":{"frameId":"F"}}"#),
        Some(CdpIncoming::Response {
            id: 3,
            result: Ok(json!({"frameId": "F"})),
        })
    );
    assert_eq!(
        parse_incoming(r#"{"id":4,"error":{"code":-32000,"message":"No such target"}}"#),
        Some(CdpIncoming::Response {
            id: 4,
            result: Err("No such target".to_owned()),
        })
    );
}

#[test]
fn parses_screencast_frame_with_meta() {
    let text = r#"{"method":"Page.screencastFrame","sessionId":"S1","params":{
        "data":"AAAA","sessionId":12,
        "metadata":{"offsetTop":0,"pageScaleFactor":1,"deviceWidth":800,"deviceHeight":600,
                    "scrollOffsetX":0,"scrollOffsetY":0,"timestamp":1.5}}}"#;
    assert_eq!(
        event(text),
        CdpEvent::ScreencastFrame {
            session_id: Some("S1".to_owned()),
            data_b64: "AAAA".to_owned(),
            frame_ack_id: 12,
            meta: FrameMeta {
                device_width: 800.,
                device_height: 600.,
                offset_top: 0.,
                page_scale_factor: 1.,
            },
        }
    );
}

#[test]
fn parses_navigation_events() {
    let main = r#"{"method":"Page.frameNavigated","sessionId":"S","params":{"frame":{"id":"A","url":"https://a.test/"}}}"#;
    assert_eq!(
        event(main),
        CdpEvent::FrameNavigated {
            session_id: Some("S".to_owned()),
            url: "https://a.test/".to_owned(),
            is_main: true,
        }
    );
    let child = r#"{"method":"Page.frameNavigated","params":{"frame":{"id":"B","parentId":"A","url":"https://b.test/"}}}"#;
    assert_eq!(
        event(child),
        CdpEvent::FrameNavigated {
            session_id: None,
            url: "https://b.test/".to_owned(),
            is_main: false,
        }
    );
    let within = r##"{"method":"Page.navigatedWithinDocument","params":{"frameId":"A","url":"https://a.test/#x"}}"##;
    assert_eq!(
        event(within),
        CdpEvent::NavigatedWithinDocument {
            session_id: None,
            url: "https://a.test/#x".to_owned(),
        }
    );
}

#[test]
fn parses_target_events() {
    let created = r#"{"method":"Target.targetCreated","params":{"targetInfo":{
        "targetId":"T1","type":"page","title":"t","url":"about:blank","attached":false,"openerId":"T0"}}}"#;
    assert_eq!(
        event(created),
        CdpEvent::TargetCreated(TargetInfo {
            target_id: "T1".to_owned(),
            kind: "page".to_owned(),
            url: "about:blank".to_owned(),
            attached: false,
            opener_id: Some("T0".to_owned()),
        })
    );
    let changed = r#"{"method":"Target.targetInfoChanged","params":{"targetInfo":{
        "targetId":"T1","type":"page","title":"t","url":"https://a.test","attached":true}}}"#;
    assert_eq!(
        event(changed),
        CdpEvent::TargetInfoChanged(TargetInfo {
            target_id: "T1".to_owned(),
            kind: "page".to_owned(),
            url: "https://a.test".to_owned(),
            attached: true,
            opener_id: None,
        })
    );
    assert_eq!(
        event(r#"{"method":"Target.targetDestroyed","params":{"targetId":"T1"}}"#),
        CdpEvent::TargetDestroyed {
            target_id: "T1".to_owned()
        }
    );
}

#[test]
fn parses_dialog_opening() {
    let text = r#"{"method":"Page.javascriptDialogOpening","sessionId":"S","params":{
        "url":"https://a.test","message":"Name?","type":"prompt","hasBrowserHandler":false,"defaultPrompt":"Bob"}}"#;
    assert_eq!(
        event(text),
        CdpEvent::JavascriptDialogOpening {
            session_id: Some("S".to_owned()),
            kind: DialogKind::Prompt,
            message: "Name?".to_owned(),
            default_prompt: "Bob".to_owned(),
        }
    );
}

#[test]
fn parses_file_chooser() {
    assert_eq!(
        event(
            r#"{"method":"Page.fileChooserOpened","sessionId":"S","params":{"mode":"selectSingle"}}"#
        ),
        CdpEvent::FileChooserOpened {
            session_id: Some("S".to_owned())
        }
    );
}

#[test]
fn unknown_event_is_other() {
    assert_eq!(
        event(r#"{"method":"Network.requestWillBeSent","params":{}}"#),
        CdpEvent::Other
    );
}

#[test]
fn malformed_known_event_is_other() {
    assert_eq!(
        event(r#"{"method":"Page.screencastFrame","params":{"data":"AAAA"}}"#),
        CdpEvent::Other
    );
}

#[test]
fn garbage_is_none() {
    assert_eq!(parse_incoming("not json"), None);
    assert_eq!(parse_incoming(r#"{"hello":1}"#), None);
}
