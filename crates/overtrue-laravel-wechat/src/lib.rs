//! WeChat service provider for Laravel Rust. Resolve the singleton with Inject<WeChat>.
use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
pub use overtrue_wechat::*;
use std::time::Duration;

#[derive(Clone)]
pub struct AccountConfig {
    pub name: String,
    pub app_id: String,
    pub secret: String,
}

#[derive(Clone)]
pub struct WeChatConfig {
    /// HTTP timeout in seconds.
    pub timeout: u64,
    pub official_accounts: Vec<AccountConfig>,
    pub mini_apps: Vec<AccountConfig>,
}

impl WeChatConfig {
    pub fn from_env(env: &Env) -> Self {
        Self {
            timeout: env.get("WECHAT_TIMEOUT").unwrap_or(5),
            official_accounts: accounts(env, "WECHAT_OFFICIAL_ACCOUNT"),
            mini_apps: accounts(env, "WECHAT_MINI_APP"),
        }
    }

    pub fn build(&self) -> Result<WeChat, Error> {
        let mut wechat = WeChat::new(Duration::from_secs(self.timeout))?;
        for account in &self.official_accounts {
            wechat.add_official_account(&account.name, &account.app_id, &account.secret)?;
        }
        for account in &self.mini_apps {
            wechat.add_mini_app(&account.name, &account.app_id, &account.secret)?;
        }
        Ok(wechat)
    }
}

fn accounts(env: &Env, prefix: &str) -> Vec<AccountConfig> {
    let read = |name: &str, key: &str| AccountConfig {
        name: name.into(),
        app_id: env.get(&format!("{key}_APPID")).unwrap_or_default(),
        secret: env.get(&format!("{key}_SECRET")).unwrap_or_default(),
    };
    let mut entries = Vec::new();
    let default = read("default", prefix);
    if !default.app_id.is_empty() || !default.secret.is_empty() {
        entries.push(default);
    }
    if let Some(names) = env.get::<String>(&format!("{prefix}_NAMES")) {
        for name in names.split(',').map(str::trim) {
            entries.push(read(
                name,
                &format!("{prefix}_{}", name.to_ascii_uppercase()),
            ));
        }
    }
    entries
}

pub struct OvertrueWeChatServiceProvider;

impl ServiceProvider for OvertrueWeChatServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(WeChatConfig::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        app.singleton(async |app| Ok(app.config().section::<WeChatConfig>().build()?));
    }
}
