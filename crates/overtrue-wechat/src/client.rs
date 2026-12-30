use crate::{Error, Session};
use reqwest::{RequestBuilder, redirect, retry};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};

#[derive(Clone)]
pub(crate) struct Transport {
    http: reqwest::Client,
    pub(crate) origin: String,
}

impl Transport {
    pub(crate) fn new(timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
            return Err(Error::Invalid("timeout"));
        }
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .build()
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            http,
            origin: "https://api.weixin.qq.com".into(),
        })
    }
}

struct Token {
    value: String,
    expires: Instant,
}

#[derive(Default)]
enum Cache {
    #[default]
    Empty,
    Rejected,
    Ready(Arc<Token>),
}

pub(crate) struct Client {
    transport: Transport,
    pub(crate) app_id: String,
    secret: String,
    token: Mutex<Cache>,
}

impl Client {
    pub(crate) fn new(transport: Transport, app_id: &str, secret: &str) -> Self {
        Self {
            transport,
            app_id: app_id.into(),
            secret: secret.into(),
            token: Mutex::default(),
        }
    }

    pub(crate) async fn login(&self, code: &str) -> Result<Session, Error> {
        let request = self
            .transport
            .http
            .get(format!("{}/sns/jscode2session", self.transport.origin))
            .query(&[
                ("appid", self.app_id.as_str()),
                ("secret", self.secret.as_str()),
                ("js_code", code),
                ("grant_type", "authorization_code"),
            ]);
        let session: Session =
            serde_json::from_value(execute(request).await?).map_err(|_| Error::InvalidResponse)?;
        if session.openid.trim().is_empty() || session.session_key.trim().is_empty() {
            return Err(Error::InvalidResponse);
        }
        Ok(session)
    }

    // Hold the per-account lock only while fetching a token, never during message sends.
    async fn token(&self) -> Result<Arc<Token>, Error> {
        let mut cached = self.token.lock().await;
        let now = Instant::now();
        if let Cache::Ready(token) = &*cached
            && token.expires > now
        {
            return Ok(token.clone());
        }
        let request = self
            .transport
            .http
            .post(format!("{}/cgi-bin/stable_token", self.transport.origin))
            .json(&json!({
                "grant_type": "client_credential", "appid": self.app_id,
                "secret": self.secret, "force_refresh": matches!(*cached, Cache::Rejected),
            }));
        let reply = execute(request).await?;
        let value = reply["access_token"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or(Error::InvalidResponse)?;
        let ttl = reply["expires_in"]
            .as_u64()
            .filter(|&s| s > 0)
            .ok_or(Error::InvalidResponse)?;
        let lifetime = Duration::from_secs(ttl - (ttl / 10).min(60));
        let expires = now.checked_add(lifetime).ok_or(Error::InvalidResponse)?;
        if expires <= Instant::now() {
            return Err(Error::InvalidResponse);
        }
        let token = Arc::new(Token {
            value: value.into(),
            expires,
        });
        *cached = Cache::Ready(token.clone());
        Ok(token)
    }

    pub(crate) async fn send(&self, path: &str, payload: Value) -> Result<Value, Error> {
        let mut retry = false;
        loop {
            let token = self.token().await?;
            let request = self
                .transport
                .http
                .post(format!("{}/{path}", self.transport.origin))
                .query(&[("access_token", &token.value)])
                .json(&payload);
            match execute(request).await {
                Err(error @ Error::Rejected(40001 | 40014 | 42001)) => {
                    // A late failure for an old token must not evict its replacement.
                    let mut cached = self.token.lock().await;
                    if let Cache::Ready(current) = &*cached
                        && Arc::ptr_eq(current, &token)
                    {
                        *cached = Cache::Rejected;
                    }
                    if retry {
                        return Err(error);
                    }
                    retry = true;
                }
                Ok(reply) if reply.get("errcode").is_none() => return Err(Error::InvalidResponse),
                other => return other,
            }
        }
    }
}

async fn execute(request: RequestBuilder) -> Result<Value, Error> {
    let response = request.send().await.map_err(transport_error)?;
    if !response.status().is_success() {
        return Err(Error::Http(response.status().as_u16()));
    }
    let bytes = response.bytes().await.map_err(transport_error)?;
    let reply: Value = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)?;
    if let Some(code) = reply.get("errcode") {
        let code = code.as_i64().ok_or(Error::InvalidResponse)?;
        if code != 0 {
            return Err(Error::Rejected(code));
        }
    }
    Ok(reply)
}

fn transport_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Timeout
    } else {
        Error::Transport
    }
}
