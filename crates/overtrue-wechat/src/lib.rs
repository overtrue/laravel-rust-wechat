//! Async clients for WeChat Official Accounts and Mini Programs.
//! Reuse a [WeChat] instance so requests share the connection pool and token caches.

mod client;
#[cfg(test)]
mod tests;

use client::{Client, Transport};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, fmt, sync::Arc, time::Duration};

/// Errors deliberately omit URLs, raw API messages and request data.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("invalid or missing {0}")]
    Invalid(&'static str),
    #[error("duplicate WeChat account name")]
    DuplicateAccount,
    #[error("unknown WeChat account")]
    UnknownAccount,
    #[error("WeChat request timed out")]
    Timeout,
    #[error("WeChat transport failed")]
    Transport,
    #[error("WeChat HTTP status {0}")]
    Http(u16),
    #[error("invalid WeChat response")]
    InvalidResponse,
    #[error("WeChat rejected the request (errcode {0})")]
    Rejected(i64),
}

fn required(field: &'static str, value: &str) -> Result<(), Error> {
    if value.trim().is_empty() {
        Err(Error::Invalid(field))
    } else {
        Ok(())
    }
}

/// Named accounts. The two account types have independent namespaces.
#[derive(Clone)]
pub struct WeChat {
    transport: Transport,
    official_accounts: HashMap<String, OfficialAccount>,
    mini_apps: HashMap<String, MiniApp>,
}

impl WeChat {
    /// Set a timeout for each HTTP exchange, including reading the response.
    pub fn new(timeout: Duration) -> Result<Self, Error> {
        Ok(Self {
            transport: Transport::new(timeout)?,
            official_accounts: HashMap::new(),
            mini_apps: HashMap::new(),
        })
    }

    pub fn add_official_account(
        &mut self,
        name: &str,
        app_id: &str,
        secret: &str,
    ) -> Result<(), Error> {
        if self.official_accounts.contains_key(name) {
            return Err(Error::DuplicateAccount);
        }
        let client = self.client(name, app_id, secret)?;
        self.official_accounts
            .insert(name.into(), OfficialAccount(client));
        Ok(())
    }

    pub fn add_mini_app(&mut self, name: &str, app_id: &str, secret: &str) -> Result<(), Error> {
        if self.mini_apps.contains_key(name) {
            return Err(Error::DuplicateAccount);
        }
        let client = self.client(name, app_id, secret)?;
        self.mini_apps.insert(name.into(), MiniApp(client));
        Ok(())
    }

    fn client(&self, name: &str, app_id: &str, secret: &str) -> Result<Arc<Client>, Error> {
        required("account name", name)?;
        required("app_id", app_id)?;
        required("secret", secret)?;
        Ok(Arc::new(Client::new(
            self.transport.clone(),
            app_id,
            secret,
        )))
    }

    pub fn official_account(&self, name: &str) -> Result<&OfficialAccount, Error> {
        self.official_accounts
            .get(name)
            .ok_or(Error::UnknownAccount)
    }

    pub fn mini_app(&self, name: &str) -> Result<&MiniApp, Error> {
        self.mini_apps.get(name).ok_or(Error::UnknownAccount)
    }
}

/// Template fields are wrapped as `{"value": "..."}` in WeChat's JSON format.
pub struct Template {
    id: String,
    fields: serde_json::Map<String, Value>,
}

impl Template {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            fields: Default::default(),
        }
    }

    #[must_use]
    pub fn field(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.fields
            .insert(name.into(), json!({"value": value.into()}));
        self
    }

    fn payload(&self, openid: &str, key: &'static str, link: Option<&str>) -> Result<Value, Error> {
        required("openid", openid)?;
        required("template_id", &self.id)?;
        if self.fields.is_empty() || self.fields.keys().any(|name| name.trim().is_empty()) {
            return Err(Error::Invalid("data"));
        }
        let mut payload = json!({"touser": openid, "template_id": self.id, "data": self.fields});
        if let Some(link) = link {
            required(key, link)?;
            payload[key] = link.into();
        }
        Ok(payload)
    }
}

#[derive(Clone)]
pub struct OfficialAccount(Arc<Client>);

impl OfficialAccount {
    pub fn app_id(&self) -> &str {
        &self.0.app_id
    }

    /// Send a customer service text to a user who has interacted with this account.
    pub async fn send_text(&self, openid: &str, content: &str) -> Result<(), Error> {
        required("openid", openid)?;
        required("content", content)?;
        let payload = json!({"touser": openid, "msgtype": "text", "text": {"content": content}});
        self.0.send("cgi-bin/message/custom/send", payload).await?;
        Ok(())
    }

    /// Send a template notification and return the accepted message ID.
    pub async fn send_template(
        &self,
        openid: &str,
        template: &Template,
        url: Option<&str>,
    ) -> Result<u64, Error> {
        let payload = template.payload(openid, "url", url)?;
        let reply = self
            .0
            .send("cgi-bin/message/template/send", payload)
            .await?;
        reply["msgid"].as_u64().ok_or(Error::InvalidResponse)
    }
}

#[derive(Clone)]
pub struct MiniApp(Arc<Client>);

impl MiniApp {
    pub fn app_id(&self) -> &str {
        &self.0.app_id
    }

    /// Exchange a single-use wx.login code. This never fetches an access token or retries.
    pub async fn code_to_session(&self, code: &str) -> Result<Session, Error> {
        required("js_code", code)?;
        self.0.login(code).await
    }

    /// Send a subscription message, optionally linking to a Mini Program page.
    pub async fn send_subscription(
        &self,
        openid: &str,
        template: &Template,
        page: Option<&str>,
    ) -> Result<(), Error> {
        let payload = template.payload(openid, "page", page)?;
        self.0
            .send("cgi-bin/message/subscribe/send", payload)
            .await?;
        Ok(())
    }
}

/// Returned by code_to_session. Keep the session key on the server.
#[derive(Deserialize)]
pub struct Session {
    pub openid: String,
    pub unionid: Option<String>,
    session_key: String,
}

impl Session {
    pub fn session_key(&self) -> &str {
        &self.session_key
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}
