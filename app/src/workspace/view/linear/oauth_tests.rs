use super::*;

#[test]
fn pkce_challenge_matches_rfc_7636_appendix_b() {
    let pkce = Pkce::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_string());
    assert_eq!(
        pkce.challenge,
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[test]
fn generated_verifier_is_valid_and_random() {
    let first = Pkce::generate();
    let second = Pkce::generate();
    assert_eq!(first.verifier.len(), VERIFIER_LEN);
    assert!(
        first
            .verifier
            .bytes()
            .all(|byte| UNRESERVED.contains(&byte))
    );
    assert_ne!(first.verifier, second.verifier);
    assert_eq!(
        Pkce::from_verifier(first.verifier.clone()).challenge,
        first.challenge
    );
    assert_ne!(random_state(), random_state());
}

#[test]
fn authorize_url_carries_every_parameter() {
    let url = Url::parse(&authorize_url("client 1&x", "st@te", "chal")).unwrap();
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("mcp.linear.app"));
    assert_eq!(url.path(), "/authorize");
    let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let expected = [
        ("client_id", "client 1&x"),
        ("redirect_uri", "http://127.0.0.1:53682/callback"),
        ("response_type", "code"),
        ("scope", "read"),
        ("state", "st@te"),
        ("code_challenge", "chal"),
        ("code_challenge_method", "S256"),
        ("resource", "https://mcp.linear.app/mcp"),
    ];
    assert_eq!(
        pairs,
        expected
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn redirect_uri_uses_the_callback_port_and_path() {
    let url = Url::parse(REDIRECT_URI).unwrap();
    assert_eq!(url.port(), Some(CALLBACK_PORT));
    assert_eq!(url.path(), CALLBACK_PATH);
}

#[test]
fn callback_with_matching_state_yields_the_code() {
    assert_eq!(
        parse_callback("/callback?code=abc123&state=s1", "s1"),
        Some(Ok("abc123".to_string()))
    );
}

#[test]
fn callback_with_wrong_or_missing_state_is_rejected() {
    assert_eq!(
        parse_callback("/callback?code=abc&state=other", "s1"),
        Some(Err(CallbackError::StateMismatch))
    );
    assert_eq!(
        parse_callback("/callback?code=abc", "s1"),
        Some(Err(CallbackError::StateMismatch))
    );
    // An error from a forged response is not trusted either.
    assert_eq!(
        parse_callback("/callback?error=access_denied&state=other", "s1"),
        Some(Err(CallbackError::StateMismatch))
    );
}

#[test]
fn callback_error_param_is_reported() {
    assert_eq!(
        parse_callback(
            "/callback?error=access_denied&error_description=User+denied+access&state=s1",
            "s1"
        ),
        Some(Err(CallbackError::Denied("User denied access".to_string())))
    );
    assert_eq!(
        parse_callback("/callback?error=access_denied&state=s1", "s1"),
        Some(Err(CallbackError::Denied("access_denied".to_string())))
    );
}

#[test]
fn callback_without_code_is_rejected() {
    assert_eq!(
        parse_callback("/callback?state=s1", "s1"),
        Some(Err(CallbackError::MissingCode))
    );
    assert_eq!(
        parse_callback("/callback?code=&state=s1", "s1"),
        Some(Err(CallbackError::MissingCode))
    );
}

#[test]
fn other_paths_are_not_the_callback() {
    assert_eq!(parse_callback("/favicon.ico", "s1"), None);
    assert_eq!(parse_callback("/callback/extra?state=s1", "s1"), None);
}

#[test]
fn request_target_reads_get_request_lines_only() {
    assert_eq!(
        request_target("GET /callback?code=1&state=2 HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        Some("/callback?code=1&state=2")
    );
    assert_eq!(request_target("POST /callback HTTP/1.1\r\n\r\n"), None);
    assert_eq!(request_target("garbage"), None);
    assert_eq!(request_target(""), None);
}

#[test]
fn html_is_escaped() {
    assert_eq!(
        html_escape("<script>\"a\" & 'b'</script>"),
        "&lt;script&gt;&quot;a&quot; &amp; &#39;b&#39;&lt;/script&gt;"
    );
}

#[test]
fn token_response_is_parsed_with_expiry() {
    let tokens = parse_token_response(
        r#"{"access_token":"at","token_type":"Bearer","expires_in":86399,"scope":"read","refresh_token":"rt"}"#,
        1_000,
    )
    .unwrap();
    assert_eq!(tokens.access_token, "at");
    assert_eq!(tokens.refresh_token.as_deref(), Some("rt"));
    assert_eq!(tokens.expires_at, 87_399);
    assert!(!tokens.expires_soon(1_000));
    assert!(tokens.expires_soon(87_340));
}

#[test]
fn token_response_without_refresh_or_expiry_uses_defaults() {
    let tokens = parse_token_response(r#"{"access_token":"at"}"#, 0).unwrap();
    assert_eq!(tokens.refresh_token, None);
    assert_eq!(tokens.expires_at, DEFAULT_EXPIRES_IN_SECS);
}

#[test]
fn malformed_token_responses_are_errors() {
    assert!(parse_token_response("not json", 0).is_err());
    assert!(parse_token_response(r#"{"access_token":""}"#, 0).is_err());
}

#[test]
fn token_debug_output_is_redacted() {
    let tokens = TokenSet {
        access_token: "secret-access".to_string(),
        refresh_token: Some("secret-refresh".to_string()),
        expires_at: 5,
    };
    let debug = format!("{tokens:?}");
    assert!(!debug.contains("secret"));
}

#[test]
fn oauth_errors_are_classified_by_code() {
    assert!(matches!(
        error_from_response(401, r#"{"error":"invalid_client"}"#),
        OAuthError::InvalidClient
    ));
    assert!(matches!(
        error_from_response(400, r#"{"error":"invalid_grant","error_description":"x"}"#),
        OAuthError::InvalidGrant
    ));
    assert!(matches!(
        error_from_response(503, "<html>"),
        OAuthError::Status(503)
    ));
}

#[test]
fn registration_request_is_a_public_loopback_client() {
    let request = registration_request();
    assert_eq!(request["client_name"], "Lazy Terminal");
    assert_eq!(request["token_endpoint_auth_method"], "none");
    assert_eq!(
        request["grant_types"],
        serde_json::json!(["authorization_code", "refresh_token"])
    );
    let uris = request["redirect_uris"].as_array().unwrap();
    assert_eq!(uris[0], REDIRECT_URI);
    assert!(
        uris.iter()
            .any(|uri| uri == "http://localhost:53682/callback")
    );
    assert!(request.get("client_secret").is_none());
}

#[test]
fn registration_response_yields_the_client_id() {
    let registration = parse_registration_response(
        r#"{"client_id":"abc123","client_id_issued_at":1,"redirect_uris":
            ["http://127.0.0.1:53682/callback","http://localhost:53682/callback"],
            "token_endpoint_auth_method":"none"}"#,
    )
    .unwrap();
    assert_eq!(registration.client_id, "abc123");
    assert!(registration.is_current());
    // Servers may leave the echoed metadata out.
    assert!(parse_registration_response(r#"{"client_id":"abc"}"#).is_ok());
}

#[test]
fn bad_registration_responses_are_errors() {
    assert!(parse_registration_response(r#"{"client_id":""}"#).is_err());
    assert!(parse_registration_response("nope").is_err());
    assert!(
        parse_registration_response(
            r#"{"client_id":"a","redirect_uris":["https://elsewhere.test/cb"]}"#
        )
        .is_err()
    );
    let stale = ClientRegistration {
        client_id: "a".to_string(),
        redirect_uri: "http://localhost:1/callback".to_string(),
    };
    assert!(!stale.is_current());
}

#[test]
fn callback_from_another_issuer_is_rejected() {
    assert_eq!(
        parse_callback(
            "/callback?code=c&state=s1&iss=https%3A%2F%2Fevil.test",
            "s1"
        ),
        Some(Err(CallbackError::IssuerMismatch))
    );
    assert_eq!(
        parse_callback(
            "/callback?code=c&state=s1&iss=https%3A%2F%2Fmcp.linear.app",
            "s1"
        ),
        Some(Ok("c".to_string()))
    );
}

#[test]
fn listener_answers_the_callback_on_loopback() {
    // Binds the real port, so skip quietly if something else on this machine already holds it.
    let Ok(listener) = CallbackListener::bind() else {
        return;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let waiter =
        std::thread::spawn(move || listener.wait_for_code("s1", Duration::from_secs(10), &cancel));
    let send = |target: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", CALLBACK_PORT)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    assert!(send("/favicon.ico").starts_with("HTTP/1.1 404"));
    let response = send("/callback?code=c0de&state=s1");
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(response.contains("You can close this tab"));
    assert_eq!(waiter.join().unwrap().unwrap(), "c0de");
}

#[test]
fn listener_stops_when_cancelled() {
    let Ok(listener) = CallbackListener::bind() else {
        return;
    };
    let cancel = Arc::new(AtomicBool::new(true));
    assert!(matches!(
        listener.wait_for_code("s1", Duration::from_secs(10), &cancel),
        Err(OAuthError::Cancelled)
    ));
}
