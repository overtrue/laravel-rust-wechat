use laravel::config::Env;
use laravel::container::Inject;
use laravel::foundation::Application;
use laravel::testing::MakesHttpRequests;
use overtrue_laravel_wechat::*;

fn create() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("WECHAT_TIMEOUT", "3"),
            ("WECHAT_OFFICIAL_ACCOUNT_APPID", "main"),
            ("WECHAT_OFFICIAL_ACCOUNT_SECRET", "fake"),
            ("WECHAT_OFFICIAL_ACCOUNT_NAMES", "shop, news"),
            ("WECHAT_OFFICIAL_ACCOUNT_SHOP_APPID", "store"),
            ("WECHAT_OFFICIAL_ACCOUNT_SHOP_SECRET", "fake"),
            ("WECHAT_OFFICIAL_ACCOUNT_NEWS_APPID", "daily"),
            ("WECHAT_OFFICIAL_ACCOUNT_NEWS_SECRET", "fake"),
            ("WECHAT_MINI_APP_NAMES", "shop"),
            ("WECHAT_MINI_APP_SHOP_APPID", "cart"),
            ("WECHAT_MINI_APP_SHOP_SECRET", "fake"),
        ])
        .with_providers(|providers| {
            providers.add(OvertrueWeChatServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/accounts", async |wechat: Inject<WeChat>| {
                    format!(
                        "{}/{}",
                        wechat.official_account("shop").unwrap().app_id(),
                        wechat.mini_app("shop").unwrap().app_id()
                    )
                });
            });
        })
        .create()
}

#[laravel::test(app = create)]
async fn config_and_route_injection(app: Application) {
    assert_eq!(app.config().section::<WeChatConfig>().timeout, 3);
    let wechat = app.resolve::<WeChat>().await;
    assert_eq!(wechat.official_account("default").unwrap().app_id(), "main");
    assert_eq!(wechat.official_account("news").unwrap().app_id(), "daily");
    assert!(matches!(
        wechat.mini_app("default"),
        Err(Error::UnknownAccount)
    ));
    app.get("/accounts")
        .await
        .assert_ok()
        .assert_see("store/cart");
}

#[test]
fn empty_and_incomplete_configuration() {
    let empty = WeChatConfig::from_env(&Env::default());
    assert_eq!(empty.timeout, 5);
    assert!(empty.build().is_ok());
    for env in [
        Env::from_iter([("WECHAT_TIMEOUT", "0")]),
        Env::from_iter([("WECHAT_MINI_APP_APPID", "main")]),
        Env::from_iter([("WECHAT_OFFICIAL_ACCOUNT_NAMES", "missing")]),
        Env::from_iter([("WECHAT_OFFICIAL_ACCOUNT_SECRET", "fake")]),
    ] {
        assert!(WeChatConfig::from_env(&env).build().is_err());
    }
}
