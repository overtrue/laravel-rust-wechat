use super::*;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn setup(server: &MockServer) -> WeChat {
    let mut wechat = WeChat::new(Duration::from_secs(5)).unwrap();
    wechat.transport.origin = server.uri();
    wechat
        .add_official_account("default", "oa", "secret")
        .unwrap();
    wechat.add_mini_app("default", "mini", "secret").unwrap();
    wechat
}

async fn token(server: &MockServer, id: &str, value: &str, force: bool) {
    Mock::given(method("POST"))
        .and(path("/cgi-bin/stable_token"))
        .and(body_json(json!({
            "appid": id, "secret": "secret", "grant_type": "client_credential", "force_refresh": force
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_token": value, "expires_in": 7200})))
        .up_to_n_times(1)
        .expect(1)
        .mount(server).await;
}

fn message(endpoint: &str, token: &str, body: Value) -> wiremock::MockBuilder {
    Mock::given(method("POST"))
        .and(path(format!("/cgi-bin/message/{endpoint}/send")))
        .and(query_param("access_token", token))
        .and(body_json(body))
}

fn text_request(token: &str) -> wiremock::MockBuilder {
    message(
        "custom",
        token,
        json!({"touser":"user", "msgtype":"text","text":{"content":"你好"}}),
    )
}

#[tokio::test]
async fn accounts_have_independent_tokens_and_payloads() {
    let server = MockServer::start().await;
    let wechat = setup(&server);
    token(&server, "oa", "first", false).await;
    token(&server, "mini", "other", false).await;
    message("template", "first", json!({
        "touser":"user", "template_id":"order", "data":{"thing1":{"value":"已发货"}}, "url":"https://example.org"
    })).respond_with(ResponseTemplate::new(200).set_body_json(json!({"errcode":0,"msgid":1234567890123456789u64}))).expect(1).mount(&server).await;
    message("subscribe", "other", json!({
        "touser":"user", "template_id":"order", "data":{"thing1":{"value":"已发货"}}, "page":"pages/order"
    })).respond_with(ResponseTemplate::new(200).set_body_json(json!({"errcode":0}))).expect(1).mount(&server).await;
    let template = Template::new("order").field("thing1", "已发货");
    assert_eq!(
        wechat
            .official_account("default")
            .unwrap()
            .send_template("user", &template, Some("https://example.org"))
            .await
            .unwrap(),
        1234567890123456789
    );
    wechat
        .mini_app("default")
        .unwrap()
        .send_subscription("user", &template, Some("pages/order"))
        .await
        .unwrap();
}

#[tokio::test]
async fn concurrent_sends_share_refresh_even_when_old_token_rejected_twice() {
    let server = MockServer::start().await;
    let wechat = setup(&server);
    token(&server, "oa", "old", false).await;
    token(&server, "oa", "fresh", true).await;
    text_request("old")
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"errcode":42001}))
                .set_delay(Duration::from_millis(80)),
        )
        .expect(2)
        .mount(&server)
        .await;
    text_request("fresh")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"errcode":0})))
        .expect(3)
        .mount(&server)
        .await;
    let first = wechat.official_account("default").unwrap();
    let second = first.clone();
    let (a, b) = tokio::join!(
        first.send_text("user", "你好"),
        second.send_text("user", "你好")
    );
    a.unwrap();
    b.unwrap();
    first.send_text("user", "你好").await.unwrap();
}

#[tokio::test]
async fn refreshes_before_local_expiry() {
    let server = MockServer::start().await;
    let wechat = setup(&server);
    for value in ["old", "fresh"] {
        token(&server, "oa", value, false).await;
        text_request(value)
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"errcode":0})))
            .expect(1)
            .mount(&server)
            .await;
    }
    let account = wechat.official_account("default").unwrap();
    account.send_text("user", "你好").await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(7141)).await;
    tokio::time::resume();
    account.send_text("user", "你好").await.unwrap();
}

#[tokio::test]
async fn token_rejection_retries_only_once() {
    let server = MockServer::start().await;
    let wechat = setup(&server);
    for (value, force) in [("old", false), ("fresh", true)] {
        token(&server, "oa", value, force).await;
        text_request(value)
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"errcode":40014})))
            .expect(1)
            .mount(&server)
            .await;
    }
    assert_eq!(
        wechat
            .official_account("default")
            .unwrap()
            .send_text("user", "你好")
            .await,
        Err(Error::Rejected(40014))
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 4);
}

#[tokio::test]
async fn rejects_ambiguous_or_non_token_failures_without_resending() {
    let server = MockServer::start().await;
    let wechat = setup(&server);
    token(&server, "oa", "token", false).await;
    for (reply, error) in [
        (
            ResponseTemplate::new(200).set_body_json(json!({"errcode":45015,"errmsg":"secret"})),
            Error::Rejected(45015),
        ),
        (
            ResponseTemplate::new(200).set_body_json(json!({"errcode":"0"})),
            Error::InvalidResponse,
        ),
        (
            ResponseTemplate::new(200).set_body_json(json!({})),
            Error::InvalidResponse,
        ),
        (
            ResponseTemplate::new(200).set_body_string("secret"),
            Error::InvalidResponse,
        ),
        (ResponseTemplate::new(503), Error::Http(503)),
        (
            ResponseTemplate::new(302).insert_header("Location", "/redirect"),
            Error::Http(302),
        ),
    ] {
        text_request("token")
            .respond_with(reply)
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        let actual = wechat
            .official_account("default")
            .unwrap()
            .send_text("user", "你好")
            .await
            .unwrap_err();
        assert_eq!(actual, error);
        assert!(!format!("{actual:?} {actual}").contains("secret"));
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 7);
}

#[tokio::test]
async fn login_does_not_use_token_or_expose_session_in_debug() {
    let server = MockServer::start().await;
    let wechat = setup(&server);
    let app = wechat.mini_app("default").unwrap();
    for (code, reply) in [
        (
            "abc+/?",
            json!({"openid":"private","session_key":"sensitive","unionid":"private"}),
        ),
        ("bad", json!({"errcode":40029,"errmsg":"bad code"})),
        ("missing", json!({"openid":"private"})),
    ] {
        Mock::given(method("GET"))
            .and(path("/sns/jscode2session"))
            .and(query_param("appid", "mini"))
            .and(query_param("secret", "secret"))
            .and(query_param("js_code", code))
            .and(query_param("grant_type", "authorization_code"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply))
            .expect(1)
            .mount(&server)
            .await;
    }
    let session = app.code_to_session("abc+/?").await.unwrap();
    assert_eq!(session.openid, "private");
    assert_eq!(session.unionid.as_deref(), Some("private"));
    assert_eq!(session.session_key(), "sensitive");
    assert_eq!(format!("{session:?}"), "Session { .. }");
    assert_eq!(
        app.code_to_session("bad").await.unwrap_err(),
        Error::Rejected(40029)
    );
    assert_eq!(
        app.code_to_session("missing").await.unwrap_err(),
        Error::InvalidResponse
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
}

#[tokio::test]
async fn validation_and_bad_token_reply_prevent_delivery() {
    let server = MockServer::start().await;
    let mut wechat = setup(&server);
    assert_eq!(
        wechat.add_mini_app("default", "id", "secret"),
        Err(Error::DuplicateAccount)
    );
    assert_eq!(
        wechat.add_mini_app("other", " ", "secret"),
        Err(Error::Invalid("app_id"))
    );
    let app = wechat.mini_app("default").unwrap();
    assert_eq!(
        app.code_to_session(" ").await.unwrap_err(),
        Error::Invalid("js_code")
    );
    assert_eq!(
        app.send_subscription("user", &Template::new("x"), None)
            .await,
        Err(Error::Invalid("data"))
    );
    let account = wechat.official_account("default").unwrap();
    assert_eq!(
        account.send_text("", "x").await,
        Err(Error::Invalid("openid"))
    );
    assert!(server.received_requests().await.unwrap().is_empty());
    Mock::given(path("/cgi-bin/stable_token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"access_token":"invalid","expires_in":0})),
        )
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        account.send_text("user", "x").await,
        Err(Error::InvalidResponse)
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn fresh_request_must_replace_known_bad_token_after_refresh_failure() {
    let server = MockServer::start().await;
    let wechat = setup(&server);
    let account = wechat.official_account("default").unwrap();
    token(&server, "oa", "bad", false).await;
    text_request("bad")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"errcode":40001})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/cgi-bin/stable_token"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        account.send_text("user", "你好").await,
        Err(Error::Http(503))
    );
    token(&server, "oa", "fixed", true).await;
    text_request("fixed")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"errcode":0})))
        .expect(1)
        .mount(&server)
        .await;
    account.send_text("user", "你好").await.unwrap();
}

#[tokio::test]
async fn login_timeout_is_redacted_and_never_retried() {
    let server = MockServer::start().await;
    let mut wechat = WeChat::new(Duration::from_millis(250)).unwrap();
    wechat.transport.origin = server.uri();
    wechat.add_mini_app("shop", "app", "secret").unwrap();
    Mock::given(path("/sns/jscode2session"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(1)))
        .expect(1)
        .mount(&server)
        .await;
    let app = wechat.mini_app("shop").unwrap();
    let error = app.code_to_session("sensitive").await.unwrap_err();
    assert_eq!(error, Error::Timeout);
    assert!(!format!("{error:?} {error}").contains("sensitive"));
}
