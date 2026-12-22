//! `serve` behind a reverse proxy: the public address and the trusted proxies, from the settings
//! file and from the command line, seen from the outside of the running binary.

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};

#[path = "support/serve.rs"]
mod serve_support;
use serve_support::*;
#[path = "support/webhook.rs"]
mod webhook_support;

const FORWARDED_FOR: &str = "x-forwarded-for";

// Given a server that trusts the proxy it is reached through, and one more in front of it
// When requests come with the headers proxies write, in their usual forms
// Then each client has its own budget, found from the right past the trusted addresses; what a
//   client wrote before the proxies changes nothing
#[tokio::test]
async fn clients_behind_a_trusted_proxy_are_counted_apart() {
    let (_root, home) = home();
    let server = serve(
        &home,
        &[
            "--trusted-proxy",
            "127.0.0.1",
            "--trusted-proxy",
            "10.9.0.0/16",
        ],
    );
    let first = [(FORWARDED_FOR, "203.0.113.7")];
    server.exhaust(&first).await;
    assert_eq!(
        server.public(&[(FORWARDED_FOR, "203.0.113.8")]).await,
        StatusCode::OK
    );
    for same in [
        "198.51.100.1, 203.0.113.7",
        "203.0.113.7, 10.9.0.4",
        "nonsense, 203.0.113.7:51234, 10.9.0.4",
        "::ffff:203.0.113.7",
    ] {
        assert_eq!(
            server.public(&[(FORWARDED_FOR, same)]).await,
            StatusCode::TOO_MANY_REQUESTS,
            "{same}"
        );
    }
    // Several lines are one list.
    assert_eq!(
        server
            .public(&[(FORWARDED_FOR, "203.0.113.7"), (FORWARDED_FOR, "10.9.0.4")])
            .await,
        StatusCode::TOO_MANY_REQUESTS
    );
    let v6 = [(FORWARDED_FOR, "2001:db8::7")];
    server.exhaust(&v6).await;
    assert_eq!(
        server
            .public(&[(FORWARDED_FOR, "[2001:db8::7]:4711")])
            .await,
        StatusCode::TOO_MANY_REQUESTS
    );
    // What a client wrote before the proxy's own address is not even read, text or not, in one line
    // or in several.
    let mut raw = b"\xff\xfe, 203.0.113.7".to_vec();
    assert_eq!(
        server.public_raw(&[&raw]).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    raw = b"\xff\xfe".to_vec();
    assert_eq!(
        server.public_raw(&[&raw, b"203.0.113.7, 10.9.0.4"]).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

// Given a trusted proxy whose own piece of the header cannot be read, or that writes none
// When such requests come, with a `Forwarded` header that names someone
// Then they are counted at the proxy's address: `Forwarded` is never read, alone or beside the other
#[tokio::test]
async fn an_unreadable_address_is_counted_at_the_proxy() {
    let (_root, home) = home();
    let server = serve(&home, &["--trusted-proxy", "127.0.0.1"]);
    server.exhaust(&[]).await;
    for headers in [
        &[(FORWARDED_FOR, "unknown")][..],
        &[(FORWARDED_FOR, "203.0.113.9,")],
        &[(FORWARDED_FOR, "203.0.113.9, _hidden")],
        &[("forwarded", "for=203.0.113.9;proto=https")],
        &[(FORWARDED_FOR, ""), ("forwarded", "for=203.0.113.9")],
    ] {
        assert_eq!(
            server.public(headers).await,
            StatusCode::TOO_MANY_REQUESTS,
            "{headers:?}"
        );
    }
    let real = [(FORWARDED_FOR, "203.0.113.7")];
    server.exhaust(&real).await;
    let both = [real[0], ("forwarded", "for=203.0.113.9")];
    assert_eq!(server.public(&both).await, StatusCode::TOO_MANY_REQUESTS);
}

// Given a server that trusts no proxy, then one that trusts another address
// When a client sends forwarded headers itself
// Then they are ignored: its budget is the one of its own address, and its cookie is as before
#[tokio::test]
async fn forwarded_headers_from_anyone_else_are_ignored() {
    for flags in [&[][..], &["--trusted-proxy", "192.0.2.1"]] {
        let (_root, home) = home();
        let server = serve(&home, flags);
        let origin = server.base.clone();
        let paired = server
            .exchange(&[("origin", &origin), ("x-forwarded-proto", "https")])
            .await;
        assert_eq!(paired.status(), StatusCode::NO_CONTENT);
        assert!(!set_cookie(&paired).contains("Secure"));
        for n in 0..BUDGET {
            let client = format!("203.0.113.{n}");
            assert_eq!(
                server.public(&[(FORWARDED_FOR, &client)]).await,
                StatusCode::OK
            );
        }
        assert_eq!(server.public(&[]).await, StatusCode::TOO_MANY_REQUESTS);
    }
}

// Given a trusted proxy and no public address
// When a browser is paired over HTTPS, then over HTTP, as the proxy says
// Then the cookie is `Secure` in the first case only
#[tokio::test]
async fn the_scheme_a_trusted_proxy_gives_marks_the_cookie() {
    let (_root, home) = home();
    let server = serve(&home, &["--trusted-proxy", "127.0.0.1"]);
    for (headers, secure) in [
        (&[("x-forwarded-proto", "https")][..], true),
        (&[("x-forwarded-proto", "http")], false),
        (&[("x-forwarded-proto", "https, http")], false),
        (&[("x-forwarded-proto", "http, https")], true),
        (
            &[
                ("x-forwarded-proto", "https"),
                ("x-forwarded-proto", "http"),
            ],
            false,
        ),
        (&[("forwarded", "for=203.0.113.7;proto=https")], false),
        (&[], false),
    ] {
        let paired = server.exchange(headers).await;
        assert_eq!(paired.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            set_cookie(&paired).contains("; Secure"),
            secure,
            "{headers:?}"
        );
    }
}

// Given a trusted proxy whose word is taken for the browser's address and scheme
// When it also says who is signed in, by the usual headers
// Then nobody is without a session, and the very same request passes with one
#[tokio::test]
async fn no_header_signs_anyone_in() {
    let (_root, home) = home();
    let server = serve(&home, &["--trusted-proxy", "127.0.0.1"]);
    let mut said = vec![
        ("remote-user", "owner"),
        ("x-forwarded-user", "owner"),
        ("x-auth-request-email", "owner@example.test"),
        ("x-forwarded-proto", "https"),
        (FORWARDED_FOR, "203.0.113.7"),
    ];
    let paired = server.exchange(&said).await;
    let cookie = set_cookie(&paired);
    assert!(
        cookie.contains("; Secure"),
        "the proxy is believed: {cookie}"
    );
    let cookie = cookie.split_once("; ").unwrap().0.to_owned();
    let session = async |headers: &[(&str, &str)]| {
        let answer = server.send(Method::GET, "/api/v1/session", headers, None);
        answer.await.status()
    };
    assert_eq!(session(&said).await, StatusCode::UNAUTHORIZED);
    said.push(("cookie", &cookie));
    assert_eq!(session(&said).await, StatusCode::OK);
    let devices = server.devices(&cookie).await;
    assert_eq!(devices.as_array().unwrap().len(), 1);
    assert_eq!(devices[0]["opened_from"], "203.0.113.7");
}

// Given a public address in the settings file
// When browsers come from it, from the listen address, and without any origin
// Then only the first may change something; the others are told which setting to look at and the
//   address they came from
#[tokio::test]
async fn a_refused_origin_names_the_setting_and_the_address_received() {
    let (_root, home) = home();
    settings(&home, &json!({"public_access": {"public_origin": PUBLIC}}));
    let server = serve(&home, &[]);
    let local = server.base.clone();
    let paired = server.exchange(&[("origin", PUBLIC)]).await;
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    let cookie = set_cookie(&paired);
    assert!(cookie.contains("; Secure"), "{cookie}");
    let cookie = cookie.split_once("; ").unwrap().0.to_owned();

    let message = |response: Response| async {
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["code"], "origin");
        assert_eq!(body["errors"][0]["code"], "origin");
        body["errors"][0]["message"].as_str().unwrap().to_owned()
    };
    let refused = message(server.exchange(&[("origin", &local)]).await).await;
    assert!(refused.contains(&local), "{refused}");
    for setting in ["public_access.public_origin", "--public-origin"] {
        assert!(refused.contains(setting), "{refused}");
    }
    let headers = [("cookie", cookie.as_str()), ("x-assistant-request", "1")];
    let absent = message(
        server
            .send(Method::POST, "/api/v1/logout", &headers, None)
            .await,
    )
    .await;
    assert!(absent.contains("no Origin"), "{absent}");
    assert!(absent.contains("--public-origin"), "{absent}");
    // Still signed in.
    assert_eq!(server.access(&cookie).await["public_origin"], PUBLIC);
}

// Given the settings file, the command line, both or neither
// When the server starts
// Then it prints what it uses, the command line winning for each setting on its own, and warns
//   about a public address without a trusted proxy
#[test]
fn serve_prints_the_public_address_and_the_trusted_proxies() {
    let (_root, home) = home();
    let plain = serve(&home, &[]).printed.join("\n");
    for absent in ["public address", "trusted prox", "warning"] {
        assert!(!plain.contains(absent), "{plain}");
    }

    settings(
        &home,
        &json!({"public_access": {"public_origin": PUBLIC, "trusted_proxies": ["10.9.0.0/16"]}}),
    );
    let server = serve(&home, &[]);
    let printed = server.printed.join("\n");
    assert!(
        printed.contains("public address: https://assistant.example (config/assistant.json)"),
        "{printed}"
    );
    assert!(
        printed.contains("trusted proxies: 10.9.0.0/16 (config/assistant.json)"),
        "{printed}"
    );
    assert!(!printed.contains("warning"), "{printed}");
    assert!(
        printed.ends_with("pair --url https://assistant.example"),
        "{printed}"
    );
    drop(server);

    let printed = serve(&home, &["--public-origin", "https://Other.Example:443/"])
        .printed
        .join("\n");
    assert!(
        printed.contains("public address: https://other.example (--public-origin)"),
        "{printed}"
    );
    assert!(
        printed.contains("trusted proxies: 10.9.0.0/16 (config/assistant.json)"),
        "{printed}"
    );

    settings(&home, &json!({"public_access": {"public_origin": PUBLIC}}));
    let printed = serve(&home, &[]).printed.join("\n");
    assert!(
        printed.contains("warning: a public address is set without a trusted proxy"),
        "{printed}"
    );
    assert!(printed.contains("--trusted-proxy"), "{printed}");
}

// Given wrong values, on the command line then in the settings file
// When the server starts
// Then it refuses and names the setting; the option on the command line repairs a wrong file
#[test]
fn wrong_values_are_refused_and_repaired_from_the_command_line() {
    let (_root, home) = home();
    for origin in [
        "assistant.example",
        "ftp://assistant.example",
        "https://assistant.example/app",
        "https://assistant.example?x=1",
        "https://assistant.example#x",
        "https://owner:secret@assistant.example",
        "https://*.example",
        "https:assistant.example",
        "https://",
        "",
    ] {
        let said = refused(&home, &["--public-origin", origin]);
        assert!(said.contains("--public-origin"), "{origin}: {said}");
        assert!(!said.contains("listening"), "{said}");
    }
    for proxy in [
        "0.0.0.0/0",
        "::/0",
        "10.0.0.0/0",
        "::ffff:0.0.0.0/96",
        "10.0.0.0/33",
        "10.0.0.0/",
        "10.0.0.0/+8",
        "proxy.example",
        "",
    ] {
        let said = refused(&home, &["--trusted-proxy", proxy]);
        assert!(said.contains("--trusted-proxy"), "{proxy}: {said}");
    }
    for (value, name, flag) in [
        (
            json!({"public_origin": "https://assistant.example/app"}),
            "public_access.public_origin",
            ["--public-origin", "http://127.0.0.1:8711"],
        ),
        (
            json!({"public_origin": 7}),
            "public_access.public_origin",
            ["--public-origin", "http://127.0.0.1:8711"],
        ),
        (
            json!({"trusted_proxies": ["10.9.0.1", "0.0.0.0/0"]}),
            "public_access.trusted_proxies",
            ["--trusted-proxy", "127.0.0.1"],
        ),
    ] {
        settings(&home, &json!({"public_access": value}));
        let said = refused(&home, &[]);
        assert!(said.contains("config/assistant.json"), "{said}");
        assert!(said.contains(name), "{said}");
        assert!(said.contains(flag[0]), "{said}");
        serve(&home, &flag);
    }
}

// Given a home reached at its listen address
// When the owner reads the setting, saves an address and proxies, then restarts
// Then the file holds them normalised with the other keys kept, nothing changes until the
//   restart, and both apply after it
#[tokio::test]
async fn the_page_sets_the_address_and_the_proxies_for_the_next_start() {
    let (_root, home) = home();
    settings(&home, &json!({"timezone": "Asia/Tokyo"}));
    let server = serve(&home, &[]);
    let origin = server.base.clone();
    let cookie = server.pair(&origin).await;
    let port = origin.rsplit(':').next().unwrap().to_owned();
    let read = server.access(&cookie).await;
    assert_eq!(
        read,
        json!({
            "revision": read["revision"], "public_origin": null, "trusted_proxies": [],
            "problem": null, "running": {"public_origin": null, "trusted_proxies": []},
            "from_command": [], "listen": format!("127.0.0.1:{port}"),
            "direct_origins": [origin, format!("http://localhost:{port}")],
            "restart_needed": false, "applies": "restart",
        })
    );
    let body = json!({
        "revision": read["revision"], "public_origin": "https://Assistant.example/",
        "trusted_proxies": ["127.0.0.1", "10.9.8.7/16", "2001:db8::1/32"],
    });
    let saved = server.save(&cookie, &origin, &body).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved: Value = saved.json().await.unwrap();
    assert_eq!(saved["public_origin"], PUBLIC);
    assert_eq!(
        saved["trusted_proxies"],
        json!(["127.0.0.1", "10.9.0.0/16", "2001:db8::/32"])
    );
    assert_eq!(saved["restart_needed"], true);
    assert_eq!(saved["running"]["public_origin"], Value::Null);
    assert_eq!(
        stored(&home),
        json!({"timezone": "Asia/Tokyo", "public_access": {
            "public_origin": PUBLIC, "trusted_proxies": ["127.0.0.1", "10.9.0.0/16", "2001:db8::/32"],
        }})
    );
    // The same revision again is a stale form.
    let stale = server.save(&cookie, &origin, &body).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(
        stale.json::<Value>().await.unwrap()["code"],
        "settings_changed"
    );
    drop(server);

    let server = serve(&home, &[]);
    let now = server.access(&cookie).await;
    assert_eq!(now["running"]["public_origin"], PUBLIC);
    assert_eq!(now["restart_needed"], false);
    // Cleared, the key leaves the file: a release that does not know it can start again.
    let cleared =
        json!({"revision": now["revision"], "public_origin": null, "trusted_proxies": []});
    let cleared = server.save(&cookie, PUBLIC, &cleared).await;
    assert_eq!(cleared.status(), StatusCode::OK);
    assert_eq!(stored(&home), json!({"timezone": "Asia/Tokyo"}));
}

// Given wrong values from the page
// When they are saved
// Then each is named at its place and the file is not written
#[tokio::test]
async fn the_page_is_told_which_value_is_wrong() {
    let (_root, home) = home();
    let server = serve(&home, &[]);
    let origin = server.base.clone();
    let cookie = server.pair(&origin).await;
    let revision = server.access(&cookie).await["revision"].clone();
    let body = json!({
        "revision": revision, "public_origin": "https://assistant.example/app",
        "trusted_proxies": ["127.0.0.1", "0.0.0.0/0", "proxy"],
    });
    let refused = server.save(&cookie, &origin, &body).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let refused: Value = refused.json().await.unwrap();
    let paths: Vec<_> = refused["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        ["/public_origin", "/trusted_proxies/1", "/trusted_proxies/2"]
    );
    assert!(!home.join("config/assistant.json").exists());
    // The bearer reads nothing of it.
    let bearer = format!("Bearer {TOKEN}");
    let bearer = server
        .send(Method::GET, ACCESS, &[("authorization", &bearer)], None)
        .await;
    assert_eq!(bearer.status(), StatusCode::FORBIDDEN);
}

// Given a wrong value in the file and the options that repair it on the command line
// When the owner opens the setting and saves
// Then the page says what is wrong and which settings the command line holds, and the save works
#[tokio::test]
async fn the_page_repairs_a_wrong_file_while_the_command_line_holds() {
    let (_root, home) = home();
    settings(
        &home,
        &json!({"public_access": {"public_origin": "nonsense"}}),
    );
    let server = serve(&home, &["--public-origin", PUBLIC]);
    let cookie = server.pair(PUBLIC).await;
    let read = server.access(&cookie).await;
    assert!(
        read["problem"]
            .as_str()
            .unwrap()
            .contains("public_access.public_origin"),
        "{read}"
    );
    assert_eq!(read["from_command"], json!(["public_origin"]));
    assert_eq!(read["running"]["public_origin"], PUBLIC);
    let body = json!({
        "revision": read["revision"], "public_origin": "https://later.example",
        "trusted_proxies": [],
    });
    let saved = server.save(&cookie, PUBLIC, &body).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved: Value = saved.json().await.unwrap();
    assert_eq!(saved["problem"], Value::Null);
    // The command line still wins: a restart would change nothing.
    assert_eq!(saved["restart_needed"], false);
}

// Given an approved webhook source on a loopback listener: without a public address, with one from
//   the file, with one from the command line
// When an event is sent to the listen address, under the public name, and as a proxy forwards it
// Then it is admitted without a public address only; with one the route does not exist
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_public_address_closes_the_webhook_whatever_way_an_event_comes() {
    let from_file = json!({"public_access": {"public_origin": PUBLIC}});
    for (file, flags, open) in [
        (None, &["--trusted-proxy", "127.0.0.1"][..], true),
        (Some(&from_file), &["--trusted-proxy", "127.0.0.1"], false),
        (None, &["--public-origin", PUBLIC], false),
    ] {
        let (_root, home) = home();
        if let Some(file) = file {
            settings(&home, file);
        }
        std::fs::create_dir_all(home.join("data")).unwrap();
        let engine = assistant_engine::Engine::open(home.join("data/engine.db")).unwrap();
        engine.set_personas(["coordinator", "budget", "ops", "shopper"]);
        webhook_support::provision_and_approve(&engine, "relance", webhook_support::SOURCE_TOKEN)
            .await;
        engine.close();
        let server = serve(&home, flags);
        let own = server.base.trim_start_matches("http://").to_owned();
        let bearer = format!("Bearer {}", webhook_support::SOURCE_TOKEN);
        for (at, extra) in [
            &[("host", own.as_str())][..],
            &[("host", "assistant.example")],
            &[
                ("host", "assistant.example"),
                (FORWARDED_FOR, "203.0.113.7"),
                ("x-forwarded-proto", "https"),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            let headers = [&[("authorization", bearer.as_str())], extra].concat();
            let event: Value =
                serde_json::from_str(&webhook_support::event(&format!("e-{at}"))).unwrap();
            let sent = server
                .send(Method::POST, "/api/v1/events", &headers, Some(&event))
                .await;
            let expected = if open {
                StatusCode::ACCEPTED
            } else {
                StatusCode::NOT_FOUND
            };
            assert_eq!(sent.status(), expected, "{flags:?} {extra:?}");
        }
        let cookie = server.pair(if open { &server.base } else { PUBLIC }).await;
        let status = server
            .send(
                Method::GET,
                "/api/v1/sources/webhook",
                &[("cookie", &cookie)],
                None,
            )
            .await;
        let status: Value = status.json().await.unwrap();
        assert_eq!(status["listener_eligible"], open);
        assert_eq!(status["webhook"]["events"], if open { 3 } else { 0 });
    }
}

// Given browsers opened through a trusted proxy by a link and by the password, and one session an
//   older release opened
// When they are used from other addresses, at once then once their last use is old enough to be
//   written again
// Then the list gives the address each was opened from and the one last seen, written with the
//   date; nothing for the older one, and nothing is left of a browser disconnected
#[tokio::test]
async fn the_list_of_devices_gives_the_clients_addresses() {
    let (_root, home) = home();
    let server = serve(
        &home,
        &["--public-origin", PUBLIC, "--trusted-proxy", "127.0.0.1"],
    );
    let at = |address: &'static str| {
        [
            ("host", "assistant.example"),
            ("origin", PUBLIC),
            ("x-assistant-request", "1"),
            ("x-forwarded-proto", "https"),
            (FORWARDED_FOR, address),
        ]
    };
    let owner = set_cookie(&server.exchange(&at("203.0.113.7")).await);
    let owner = owner.split_once("; ").unwrap().0.to_owned();
    let account = json!({"email": "owner@example.test", "password": "four words of mine"});
    let on = [&at("203.0.113.7")[..], &[("cookie", &owner)]].concat();
    let on = server
        .send(
            Method::PUT,
            "/api/v1/admin/sign-in/password",
            &on,
            Some(&account),
        )
        .await;
    assert_eq!(on.status(), StatusCode::OK);
    let phone = server
        .send(
            Method::POST,
            "/api/v1/sign-in/password",
            &at("::ffff:198.51.100.9"),
            Some(&account),
        )
        .await;
    assert_eq!(phone.status(), StatusCode::NO_CONTENT);
    let phone = set_cookie(&phone);
    let phone = phone.split_once("; ").unwrap().0;

    let database = || rusqlite::Connection::open(home.join("data/browser.db")).unwrap();
    database()
        .execute(
            "INSERT INTO browser_sessions VALUES ('0110', 1, 4102444800000)",
            [],
        )
        .unwrap();
    let addresses = async || {
        let devices = server.devices(&owner).await;
        let pair = |way: Value| {
            let listed = devices.as_array().unwrap();
            let device = listed.iter().find(|d| d["opened_with"] == way).unwrap();
            (device["opened_from"].clone(), device["last_from"].clone())
        };
        (
            pair(json!("terminal_link")),
            pair(json!("password")),
            pair(Value::Null),
        )
    };
    let use_phone = async |address: &'static str| {
        let headers = [&at(address)[..], &[("cookie", phone)]].concat();
        let used = server.send(Method::GET, "/api/v1/session", &headers, None);
        assert_eq!(used.await.status(), StatusCode::OK);
    };
    use_phone("2001:db8::5").await;
    let nothing = (Value::Null, Value::Null);
    let first = (json!("203.0.113.7"), json!("203.0.113.7"));
    let same = (json!("198.51.100.9"), json!("198.51.100.9"));
    assert_eq!(addresses().await, (first.clone(), same, nothing.clone()));
    database()
        .execute(
            "UPDATE browser_devices SET last_used_at = last_used_at - 600000
             WHERE hash IN (SELECT hash FROM browser_openings WHERE way = 'password')",
            [],
        )
        .unwrap();
    use_phone("2001:db8::5").await;
    let moved = (json!("198.51.100.9"), json!("2001:db8::5"));
    assert_eq!(addresses().await, (first, moved, nothing));

    let others = server
        .send(
            Method::POST,
            "/api/v1/admin/devices/disconnect-others",
            &[&at("203.0.113.7")[..], &[("cookie", &owner)]].concat(),
            None,
        )
        .await;
    assert_eq!(others.status(), StatusCode::OK);
    let left: i64 = database()
        .query_row("SELECT count(*) FROM browser_openings", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 1);
}

// Given a public HTTPS address, with a trusted proxy or none declared, and the password on
// When a request comes under the public name: through the proxy over HTTPS, over HTTP or without
//   saying, and from an address that is not the proxy's
// Then with a declared proxy only the first is offered the password, may use it, set it or give it
//   to turn it off; without one the public name is enough, as before
#[tokio::test]
async fn a_declared_proxy_must_say_https_for_the_password() {
    let account = json!({"email": "owner@example.test", "password": "four words of mine"});
    let change =
        json!({"password": "four words of mine", "current_password": "four words of mine"});
    let https = [("x-forwarded-proto", "https")];
    let http = [("x-forwarded-proto", "http")];
    for (proxy, first, cases) in [
        (
            Some("127.0.0.1"),
            &https[..],
            &[(&https[..], true), (&http, false), (&[], false)][..],
        ),
        (Some("192.0.2.1"), &[], &[(&https, false), (&[], false)]),
        (None, &[], &[(&https, true), (&http, true), (&[], true)]),
    ] {
        let (_root, home) = home();
        let mut flags = vec!["--public-origin", PUBLIC];
        flags.extend(proxy.iter().flat_map(|proxy| ["--trusted-proxy", proxy]));
        let server = serve(&home, &flags);
        let cookie = server.pair(PUBLIC).await;
        let page = [
            ("host", "assistant.example"),
            ("origin", PUBLIC),
            ("x-assistant-request", "1"),
            ("cookie", &cookie),
        ];
        const ACCOUNT: &str = "/api/v1/admin/sign-in/password";
        let on = [&page[..], first].concat();
        let on = server.send(Method::PUT, ACCOUNT, &on, Some(&account)).await;
        assert_eq!(on.status().is_success(), cases[0].1, "{proxy:?}");
        for (said, allowed) in cases {
            let label = format!("{proxy:?} {said:?}");
            let headers = [&page[..], said].concat();
            let read = async |path| {
                let answer = server.send(Method::GET, path, &headers, None).await;
                answer.json::<Value>().await.unwrap()
            };
            let state = read("/api/v1/admin/sign-in").await;
            assert_eq!(state["password"]["allowed_here"], *allowed, "{label}");
            let ways = read("/api/v1/sign-in").await;
            assert_eq!(
                ways["ways"].as_array().unwrap().len() == 2,
                *allowed,
                "{label}"
            );
            let signed = server
                .send(
                    Method::POST,
                    "/api/v1/sign-in/password",
                    &headers,
                    Some(&account),
                )
                .await;
            let changed = server
                .send(Method::PUT, ACCOUNT, &headers, Some(&change))
                .await;
            if *allowed {
                assert_eq!(signed.status(), StatusCode::NO_CONTENT, "{label}");
                assert_eq!(changed.status(), StatusCode::OK, "{label}");
            } else {
                assert_eq!(signed.status(), StatusCode::NOT_FOUND, "{label}");
                assert_eq!(changed.status(), StatusCode::CONFLICT, "{label}");
                let off = json!({"current_password": "four words of mine"});
                let off = server
                    .send(
                        Method::POST,
                        &format!("{ACCOUNT}/off"),
                        &headers,
                        Some(&off),
                    )
                    .await;
                assert_eq!(off.status(), StatusCode::CONFLICT, "{label}");
            }
        }
    }
}
