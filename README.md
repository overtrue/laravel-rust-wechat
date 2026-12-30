# WeChat for Rust

[![CI](https://github.com/overtrue/laravel-rust-wechat/actions/workflows/ci.yml/badge.svg)](https://github.com/overtrue/laravel-rust-wechat/actions/workflows/ci.yml)

[overtrue/laravel-wechat](https://github.com/overtrue/laravel-wechat) 的 Rust 实现。0.1 支持公众号客服文本、模板消息、小程序登录和订阅消息。公众号和小程序可以各自配置多个账号。暂不支持接收微信回调、网页 OAuth、支付、企业微信和开放平台。

| Crate | 用途 |
| --- | --- |
| [overtrue-wechat](https://crates.io/crates/overtrue-wechat) | 独立的 Tokio 异步客户端 |
| [overtrue-laravel-wechat](https://crates.io/crates/overtrue-laravel-wechat) | Laravel for Rust 0.7.0 服务提供者、环境配置和依赖注入，重新导出核心 API |

需要 Rust 1.99 或以上版本。示例使用 crates.io，亦可将任一包的版本号换成 `{ git = "https://github.com/overtrue/laravel-rust-wechat" }`。

## 在 Rust 中使用

```toml
[dependencies]
overtrue-wechat = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

下面的代码会向微信发出真实请求。请从服务端环境读取凭据，使用对应账号下的用户 OpenID 和已审核模板，并按模板定义替换字段。

```rust
use overtrue_wechat::{Template, WeChat};
use std::{env, time::Duration};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut wechat = WeChat::new(Duration::from_secs(5))?;
    wechat.add_official_account(
        "default",
        &env::var("WECHAT_OFFICIAL_ACCOUNT_APPID")?,
        &env::var("WECHAT_OFFICIAL_ACCOUNT_SECRET")?,
    )?;
    let account = wechat.official_account("default")?;
    let notice = Template::new(env::var("ORDER_TEMPLATE_ID")?)
        .field("character_string1", "A123")
        .field("thing2", "包裹已发出");
    let msgid = account.send_template(
        &env::var("CUSTOMER_OPENID")?,
        &notice,
        Some("https://example.org/orders/A123"),
    ).await?;
    println!("微信已受理消息 {msgid}");
    Ok(())
}
```

公众号客服消息用 `account.send_text(openid, "您好").await?`，收件人须满足微信的互动条件。小程序用 `wechat.add_mini_app("shop", app_id, secret)?` 注册，再调用 `wechat.mini_app("shop")?` 取出。

## 在 Laravel for Rust 中使用

```toml
[dependencies]
laravel-rust = { version = "=0.7.0", default-features = false }
overtrue-laravel-wechat = "0.1"
```

在应用的 `src/app.rs` 注册服务提供者。

```rust
use laravel::Application;
use overtrue_laravel_wechat::OvertrueWeChatServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(OvertrueWeChatServiceProvider);
    })
```

默认账号沿用 PHP 包的环境变量。下面的配置启用一个公众号和两个小程序。只需保留使用的账号，填入对应的 AppID 和 AppSecret。

```dotenv
WECHAT_TIMEOUT=5
WECHAT_OFFICIAL_ACCOUNT_APPID=
WECHAT_OFFICIAL_ACCOUNT_SECRET=
WECHAT_MINI_APP_APPID=
WECHAT_MINI_APP_SECRET=
WECHAT_MINI_APP_NAMES=shop
WECHAT_MINI_APP_SHOP_APPID=
WECHAT_MINI_APP_SHOP_SECRET=
```

- 两种账号的默认名称都是 `default`。默认凭据都留空时，该类型没有默认账号。凭据不完整时构建客户端会失败。
- 额外账号用 `WECHAT_OFFICIAL_ACCOUNT_NAMES` 或 `WECHAT_MINI_APP_NAMES` 指定，多个名称用逗号分隔。例如 `shop,news` 对应大写后缀 `SHOP_APPID`、`SHOP_SECRET`、`NEWS_APPID`、`NEWS_SECRET`。代码按原名精确查找，找不到会返回 `Error::UnknownAccount`。
- 服务提供者把 `WeChatConfig` 放入应用配置，并注册 `WeChat` 单例。处理函数用 `Inject<WeChat>` 取得客户端。

小程序登录时把前端 `wx.login` 取得的临时凭证传给 `code_to_session`。在服务端依据登录结果建立自己的用户会话。不要把 `session_key` 发回前端。以下两个函数分别展示登录和发送订阅消息，后者需要用户事先订阅对应模板。

```rust
use laravel::container::Inject;
use overtrue_laravel_wechat::{Session, Template, WeChat};

async fn exchange(wechat: Inject<WeChat>, code: &str) -> laravel::Result<Session> {
    Ok(wechat.mini_app("shop")?.code_to_session(code).await?)
}

async fn notify(
    wechat: Inject<WeChat>, openid: &str, template_id: &str,
) -> laravel::Result<()> {
    let notice = Template::new(template_id).field("thing1", "包裹已发出");
    wechat.mini_app("shop")?
        .send_subscription(openid, &notice, Some("pages/order/index?id=A123"))
        .await?;
    Ok(())
}
```

`Session` 提供 `openid`、可选的 `unionid` 和 `session_key()`。公众号的跳转网址和小程序的页面路径都可传 `None` 省略。模板字段自动包装为 `{"value":"..."}`。

## 缓存和失败处理

- 每个账号用 [stable_token](https://github.com/w7corp/easywechat/blob/6.x/src/OfficialAccount/AccessToken.php) 获取令牌，按返回的有效期提前 10% 刷新，最多提前 60 秒。客户端及其克隆共享进程内缓存。同一账号并发取令牌时只允许一个请求刷新。独立进程之间没有共享缓存。
- 仅当消息接口明确返回令牌错误 `40001`、`40014` 或 `42001` 时，客户端才换令牌重发一次。登录凭证只兑换一次。每个 HTTP 请求单独计时，默认 Laravel 超时为 5 秒。
- `Error::Rejected(code)` 保留微信错误码。`Error::Http(status)` 表示 HTTP 失败。超时、连接中断或响应损坏时，消息可能已被受理，请先核实再补发。受理成功不保证最终送达。
- 错误中省略请求 URL、响应正文和微信原始错误描述。请同时避免在代理及应用日志中记录请求参数、临时凭证、密钥和用户标识。

## 开发

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

测试使用本地 HTTP 模拟服务和 Laravel 测试应用，无需微信凭据。接口参考 EasyWeChat 的[小程序登录](https://github.com/w7corp/easywechat/blob/6.x/src/MiniApp/Utils.php)、[客服消息](https://github.com/w7corp/easywechat/blob/5.x/src/OfficialAccount/CustomerService/Client.php)、[模板消息](https://github.com/w7corp/easywechat/blob/5.x/src/OfficialAccount/TemplateMessage/Client.php)及[订阅消息](https://github.com/w7corp/easywechat/blob/5.x/src/MiniProgram/SubscribeMessage/Client.php)。

[MIT](https://github.com/overtrue/laravel-rust-wechat/blob/main/LICENSE)
