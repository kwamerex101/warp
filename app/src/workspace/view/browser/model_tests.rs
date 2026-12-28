use pathfinder_geometry::vector::vec2f;

use super::*;

fn surface(width: f32, height: f32, scale: f32) -> SurfaceMetrics {
    SurfaceMetrics {
        size: vec2f(width, height),
        scale,
    }
}

fn meta(width: f32, height: f32) -> FrameMeta {
    FrameMeta {
        device_width: width,
        device_height: height,
        offset_top: 0.,
        page_scale_factor: 1.,
    }
}

fn rect() -> RectF {
    RectF::new(vec2f(10., 20.), vec2f(400., 300.))
}

#[test]
fn viewport_uses_widest_surface() {
    let viewport = widest_viewport(&[
        surface(400., 700., 2.),
        surface(640.4, 500., 1.),
        surface(500., 900., 2.),
    ]);
    assert_eq!(
        viewport,
        Some(Viewport {
            width: 640,
            height: 500,
            scale: 1.
        })
    );
}

#[test]
fn viewport_ignores_unmeasured_surfaces() {
    assert_eq!(widest_viewport(&[]), None);
    assert_eq!(widest_viewport(&[surface(0., 0., 2.)]), None);
    assert_eq!(widest_viewport(&[surface(f32::NAN, 100., 2.)]), None);
}

#[test]
fn screencast_runs_only_with_surfaces() {
    let page = Some("page-1");
    assert_eq!(screencast_plan(false, page, None), ScreencastPlan::Keep);
    assert_eq!(
        screencast_plan(true, page, None),
        ScreencastPlan::Start("page-1".to_owned())
    );
    assert_eq!(screencast_plan(true, page, page), ScreencastPlan::Keep);
    assert_eq!(
        screencast_plan(false, page, page),
        ScreencastPlan::Stop("page-1".to_owned())
    );
    assert_eq!(screencast_plan(true, None, None), ScreencastPlan::Keep);
}

#[test]
fn screencast_moves_with_the_followed_page() {
    assert_eq!(
        screencast_plan(true, Some("page-2"), Some("page-1")),
        ScreencastPlan::Switch {
            from: "page-1".to_owned(),
            to: "page-2".to_owned()
        }
    );
    assert_eq!(
        screencast_plan(true, None, Some("page-1")),
        ScreencastPlan::Stop("page-1".to_owned())
    );
}

#[test]
fn relaunch_once_then_error() {
    let mut policy = RelaunchPolicy::default();
    assert_eq!(policy.on_exit(), ExitResponse::Relaunch);
    assert_eq!(policy.on_exit(), ExitResponse::GiveUp);
    policy.reset();
    assert_eq!(policy.on_exit(), ExitResponse::Relaunch);
}

fn dialog(kind: DialogKind) -> PendingDialog {
    PendingDialog {
        kind,
        message: "Sure?".to_owned(),
        default_prompt: "default".to_owned(),
    }
}

#[test]
fn dialog_state_round_trip() {
    let mut state = DialogState::default();
    assert_eq!(state.answer(true, None), None);

    state.open(dialog(DialogKind::Confirm));
    assert_eq!(state.pending().map(|d| d.message.as_str()), Some("Sure?"));
    assert_eq!(state.answer(false, None), Some(json!({ "accept": false })));
    assert!(state.pending().is_none());
    assert_eq!(state.answer(true, None), None);
}

#[test]
fn prompt_answer_carries_text_or_default() {
    let mut state = DialogState::default();
    state.open(dialog(DialogKind::Prompt));
    assert_eq!(
        state.answer(true, Some("typed".to_owned())),
        Some(json!({ "accept": true, "promptText": "typed" }))
    );
    state.open(dialog(DialogKind::Prompt));
    assert_eq!(
        state.answer(true, None),
        Some(json!({ "accept": true, "promptText": "default" }))
    );
}

#[test]
fn mouse_press_maps_into_the_page() {
    let mut pressed = None;
    let params = mouse_command(
        &MouseInput::Down {
            point: vec2f(210., 170.),
            image_rect: rect(),
            click_count: 2,
        },
        &mut pressed,
        &meta(800., 600.),
    )
    .unwrap();
    assert_eq!(params["type"], "mousePressed");
    assert_eq!(params["x"], 400.0);
    assert_eq!(params["y"], 300.0);
    assert_eq!(params["clickCount"], 2);
    assert_eq!(pressed, Some(2));
}

#[test]
fn press_outside_the_image_is_dropped() {
    let mut pressed = None;
    let params = mouse_command(
        &MouseInput::Down {
            point: vec2f(5., 5.),
            image_rect: rect(),
            click_count: 1,
        },
        &mut pressed,
        &meta(800., 600.),
    );
    assert!(params.is_none());
    assert_eq!(pressed, None);
}

#[test]
fn release_outside_the_image_still_ends_the_drag() {
    let mut pressed = Some(1);
    let params = mouse_command(
        &MouseInput::Up {
            point: vec2f(900., 900.),
            image_rect: rect(),
        },
        &mut pressed,
        &meta(800., 600.),
    )
    .unwrap();
    assert_eq!(params["type"], "mouseReleased");
    assert_eq!(params["x"], 800.0);
    assert_eq!(params["y"], 600.0);
    assert_eq!(pressed, None);
}

#[test]
fn release_without_a_press_is_dropped() {
    let mut pressed = None;
    assert!(
        mouse_command(
            &MouseInput::Up {
                point: vec2f(100., 100.),
                image_rect: rect(),
            },
            &mut pressed,
            &meta(800., 600.),
        )
        .is_none()
    );
}

#[test]
fn move_reports_the_held_button() {
    let move_at = MouseInput::Move {
        point: vec2f(100., 100.),
        image_rect: rect(),
    };
    let mut pressed = Some(1);
    let held = mouse_command(&move_at, &mut pressed, &meta(800., 600.)).unwrap();
    assert_eq!(held["button"], "left");
    assert_eq!(held["buttons"], 1);

    let mut pressed = None;
    let free = mouse_command(&move_at, &mut pressed, &meta(800., 600.)).unwrap();
    assert_eq!(free["button"], "none");
    assert_eq!(free["buttons"], 0);
}

#[test]
fn wheel_carries_deltas() {
    let mut pressed = None;
    let params = mouse_command(
        &MouseInput::Wheel {
            point: vec2f(100., 100.),
            image_rect: rect(),
            dx: 1.5,
            dy: -40.,
        },
        &mut pressed,
        &meta(800., 600.),
    )
    .unwrap();
    assert_eq!(params["type"], "mouseWheel");
    assert_eq!(params["deltaX"], 1.5);
    assert_eq!(params["deltaY"], -40.0);
}

fn key(text: Option<&str>, commands: Vec<&'static str>) -> CdpKey {
    CdpKey {
        key: "Enter".to_owned(),
        code: "Enter".to_owned(),
        windows_virtual_key_code: 13,
        modifiers: 8,
        text: text.map(str::to_owned),
        commands,
    }
}

#[test]
fn key_with_text_is_key_down_with_text() {
    let [down, up] = key_events(&key(Some("\r"), vec![]));
    assert_eq!(down["type"], "keyDown");
    assert_eq!(down["text"], "\r");
    assert_eq!(down["windowsVirtualKeyCode"], 13);
    assert_eq!(down["modifiers"], 8);
    assert!(down.get("commands").is_none());
    assert_eq!(up["type"], "keyUp");
    assert!(up.get("text").is_none());
}

#[test]
fn key_without_text_is_raw_and_keeps_commands() {
    let [down, _] = key_events(&key(None, vec!["selectAll"]));
    assert_eq!(down["type"], "rawKeyDown");
    assert_eq!(down["commands"], json!(["selectAll"]));
}

#[test]
fn only_web_pages_are_remembered() {
    assert!(should_persist_url("https://example.com/a?b=1"));
    assert!(should_persist_url("http://localhost:3000"));
    assert!(!should_persist_url("about:blank"));
    assert!(!should_persist_url("chrome-error://chromewebdata/"));
    assert!(!should_persist_url(""));
}

#[test]
fn launch_url_never_forwards_flag_like_values() {
    assert_eq!(launch_url("https://example.com"), "https://example.com");
    assert_eq!(launch_url(""), BLANK_URL);
    assert_eq!(launch_url("--remote-allow-origins=*"), BLANK_URL);
}

#[test]
fn connect_toast_names_agents() {
    assert_eq!(
        connect_toast(&[Ok("Claude Code"), Ok("Codex")]),
        "Browser and notes tools added for Claude Code and Codex. Restart running agents to use them."
    );
    assert_eq!(
        connect_toast(&[Err("boom".to_owned())]),
        "Couldn't add the browser and notes tools: boom"
    );
    assert_eq!(
        connect_toast(&[Ok("Codex"), Err("boom".to_owned())]),
        "Browser and notes tools added for Codex. Restart running agents to use them. (but Couldn't add the browser and notes tools: boom)"
    );
    assert_eq!(
        connect_toast(&[]),
        "Claude Code and Codex weren't found on this Mac"
    );
}

#[test]
fn disconnect_toast_names_agents() {
    assert_eq!(
        disconnect_toast(&[Ok("Codex")]),
        "Browser and notes tools removed for Codex."
    );
    assert_eq!(
        disconnect_toast(&[Err("boom".to_owned())]),
        "Couldn't remove the browser and notes tools: boom"
    );
}

#[test]
fn an_agent_succeeds_only_when_both_servers_do() {
    let err = |message: &str| Err(message.to_owned());
    assert_eq!(
        merge_agent_results(
            vec![Ok("Claude Code"), Ok("Codex")],
            vec![Ok("Claude Code"), err("notes")]
        ),
        vec![Ok("Claude Code"), err("notes")]
    );
    assert_eq!(
        merge_agent_results(vec![err("browser")], vec![err("notes")]),
        vec![err("browser")]
    );
}

#[test]
fn an_agent_is_connected_only_with_both_servers() {
    let status = |claude, codex| AgentStatus { claude, codex };
    assert_eq!(
        merge_agent_status(
            status(Some(true), Some(true)),
            status(Some(true), Some(false))
        ),
        status(Some(true), Some(false))
    );
    assert_eq!(
        merge_agent_status(status(None, Some(false)), status(None, Some(true))),
        status(None, Some(false))
    );
}

#[test]
fn navigation_waits_for_a_page() {
    for (has_page, status, plan) in [
        (true, BrowserStatus::Live, NavigationPlan::Send),
        (false, BrowserStatus::Starting, NavigationPlan::Queue),
        (false, BrowserStatus::Live, NavigationPlan::Queue),
        (false, BrowserStatus::Idle, NavigationPlan::QueueAndStart),
        (
            false,
            BrowserStatus::Error("boom".to_owned()),
            NavigationPlan::QueueAndStart,
        ),
    ] {
        assert_eq!(navigation_plan(has_page, &status), plan, "{status:?}");
    }
}

#[test]
fn only_device_pixel_sized_frames_are_stray() {
    let viewport = |scale| {
        Some(Viewport {
            width: 797,
            height: 975,
            scale,
        })
    };
    assert!(is_stray_scaled_frame(&meta(1594., 1950.), viewport(2.)));
    assert!(!is_stray_scaled_frame(&meta(797., 975.), viewport(2.)));
    assert!(!is_stray_scaled_frame(&meta(797., 975.), viewport(1.)));
    assert!(!is_stray_scaled_frame(&meta(390., 844.), viewport(2.)));
    assert!(!is_stray_scaled_frame(&meta(1594., 975.), viewport(2.)));
    assert!(!is_stray_scaled_frame(&meta(1594., 1950.), None));
}

#[test]
fn decodes_a_base64_jpeg_frame() {
    let image = image::RgbImage::from_pixel(4, 2, image::Rgb([200, 30, 30]));
    let mut jpeg = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    let frame = decode_frame(&STANDARD.encode(&jpeg), image::ImageFormat::Jpeg).unwrap();
    assert_eq!(frame.size, Vector2I::new(4, 2));
    assert!(decode_frame("!!!", image::ImageFormat::Jpeg).is_err());
    assert!(decode_frame(&STANDARD.encode(b"not a jpeg"), image::ImageFormat::Jpeg).is_err());
}
