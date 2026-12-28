//! Twitch: device code grant for a Public client (no secret), Get Stream Key
//! and the public Ingest API. References, read 2026-12-28:
//! https://dev.twitch.tv/docs/authentication/getting-tokens-oauth/#device-code-grant-flow
//! https://dev.twitch.tv/docs/authentication/refresh-tokens/
//! https://dev.twitch.tv/docs/authentication/validate-tokens/
//! https://dev.twitch.tv/docs/api/reference/#get-stream-key
//! https://dev.twitch.tv/docs/video-broadcast/reference/#get-ingest-servers
use super::{
    Client, Ctx, Event, Identity, Ingest, PendingAuth,
    http::Request,
    oauth::{Tokens, now_unix, wait},
    vault::Secret,
};
use std::time::Duration;

pub const SCOPES: &str = "channel:read:stream_key";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

pub fn connect(ctx: &Ctx, client: &Client) -> anyhow::Result<(Identity, Tokens)> {
    let auth = &client.endpoints.auth;
    let reply = ctx.http.send(Request::form(
        format!("{auth}/oauth2/device"),
        &[("client_id", &client.client_id), ("scopes", SCOPES)],
    ))?;
    // A wrong Client ID or a Confidential registration is refused here.
    anyhow::ensure!(reply.ok(), "TWITCH_DEVICE_REFUSED");
    let device = reply.json();
    let (Some(device_code), Some(user_code), Some(verification_uri)) = (
        device["device_code"].as_str(),
        device["user_code"].as_str(),
        device["verification_uri"].as_str(),
    ) else {
        anyhow::bail!("TWITCH_DEVICE_REFUSED");
    };
    anyhow::ensure!(
        client.endpoints.browser_url_allowed(verification_uri)
            && user_code.len() <= 32
            && user_code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "TWITCH_DEVICE_REFUSED"
    );
    let lifetime = device["expires_in"]
        .as_u64()
        .unwrap_or(1800)
        .clamp(30, 3600);
    let deadline = now_unix() + lifetime;
    // Production polls no faster than Twitch's interval; stand-in tests shorten it.
    let mut interval = if ctx.min_poll < Duration::from_secs(1) {
        ctx.min_poll
    } else {
        Duration::from_secs(device["interval"].as_u64().unwrap_or(5).clamp(1, 60))
    };
    ctx.emit(Event::Pending(PendingAuth {
        user_code: Some(user_code.to_owned()),
        browser_url: verification_uri.to_owned(),
        expires_at: deadline,
    }));
    let device_code = Secret::from_string(device_code.to_owned());
    let tokens = loop {
        wait(interval, &ctx.cancel)?;
        anyhow::ensure!(now_unix() < deadline, "AUTHORIZATION_EXPIRED");
        let reply = ctx.http.send(Request::form(
            format!("{auth}/oauth2/token"),
            &[
                ("client_id", &client.client_id),
                ("scopes", SCOPES),
                ("device_code", device_code.expose_str()),
                ("grant_type", DEVICE_GRANT),
            ],
        ))?;
        if reply.ok() {
            break Tokens::from_reply(&reply.json(), now_unix())?;
        }
        match reply.json()["message"].as_str().unwrap_or("") {
            "authorization_pending" => {}
            "slow_down" => interval += Duration::from_secs(5),
            // Twitch documents only "invalid device code"; denial and expiry
            // are not distinguished in its reference.
            _ => anyhow::bail!("AUTHORIZATION_NOT_COMPLETED"),
        }
    };
    let identity = identify(ctx, client, &tokens)?;
    Ok((identity, tokens))
}

/// `/validate` proves the token belongs to this Client ID and names the user.
fn identify(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<Identity> {
    let reply = ctx.http.send(
        Request::get(format!("{}/oauth2/validate", client.endpoints.auth)).header(
            "Authorization",
            format!("OAuth {}", tokens.access.expose_str()),
        ),
    )?;
    anyhow::ensure!(reply.ok(), "TOKEN_REJECTED");
    let validation = reply.json();
    let (Some(user_id), Some(login)) =
        (validation["user_id"].as_str(), validation["login"].as_str())
    else {
        anyhow::bail!("TWITCH_IDENTITY_UNAVAILABLE");
    };
    anyhow::ensure!(
        validation["client_id"] == client.client_id.as_str(),
        "TWITCH_IDENTITY_UNAVAILABLE"
    );
    let scopes: Vec<String> = validation["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    anyhow::ensure!(scopes.iter().any(|s| s == SCOPES), "SCOPE_NOT_GRANTED");
    // The display name is cosmetic; the login is enough if Get Users fails.
    let display_name = ctx
        .http
        .send(
            Request::get(format!("{}/helix/users", client.endpoints.api))
                .bearer(tokens.access.expose_str())
                .header("Client-Id", client.client_id.clone()),
        )
        .ok()
        .filter(|reply| reply.ok())
        .and_then(|reply| {
            reply.json()["data"][0]["display_name"]
                .as_str()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| login.to_owned());
    Ok(Identity {
        account_id: user_id.to_owned(),
        login: login.to_owned(),
        display_name,
        scopes,
    })
}

/// Public-client refresh tokens are single use: the reply's refresh token
/// replaces the stored one, and the caller persists it before anything else.
pub fn refresh(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<Tokens> {
    let refresh = tokens
        .refresh
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("TOKEN_REVOKED"))?;
    let reply = ctx.http.send(Request::form(
        format!("{}/oauth2/token", client.endpoints.auth),
        &[
            ("client_id", &client.client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.expose_str()),
        ],
    ))?;
    if matches!(reply.status, 400 | 401) {
        anyhow::bail!("TOKEN_REVOKED");
    }
    anyhow::ensure!(reply.ok(), "TWITCH_UNAVAILABLE");
    let mut next = Tokens::from_reply(&reply.json(), now_unix())?;
    anyhow::ensure!(next.refresh.is_some(), "TOKEN_RESPONSE_INVALID");
    if next.scopes.is_empty() {
        next.scopes = tokens.scopes.clone();
    }
    Ok(next)
}

pub fn ingest(
    ctx: &Ctx,
    client: &Client,
    account_id: &str,
    tokens: &Tokens,
) -> anyhow::Result<Ingest> {
    let reply = ctx.http.send(
        Request::get(format!(
            "{}/helix/streams/key?broadcaster_id={}",
            client.endpoints.api,
            super::http::percent_encode(account_id)
        ))
        .bearer(tokens.access.expose_str())
        .header("Client-Id", client.client_id.clone()),
    )?;
    match reply.status {
        401 => anyhow::bail!("TOKEN_REJECTED"),
        403 => anyhow::bail!("TWITCH_STREAM_KEY_FORBIDDEN"),
        _ => anyhow::ensure!(reply.ok(), "TWITCH_UNAVAILABLE"),
    }
    let key = reply.json()["data"][0]["stream_key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .map(|k| Secret::from_string(k.to_owned()))
        .ok_or_else(|| anyhow::anyhow!("STREAM_KEY_UNAVAILABLE"))?;
    // Unauthenticated by design: no token or Client-Id is sent to this host.
    let reply = ctx
        .http
        .send(Request::get(format!("{}/ingests", client.endpoints.ingest)))?;
    anyhow::ensure!(reply.ok(), "TWITCH_INGEST_UNAVAILABLE");
    // Twitch returns the list ordered for the caller; the first entry with a
    // secure template is used, as OBS's "Auto" server does.
    let url = reply.json()["ingests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["url_template_secure"].as_str())
        .find(|url| url.starts_with("rtmps://"))
        .map(|url| url.trim_end_matches("{stream_key}").to_owned())
        .ok_or_else(|| anyhow::anyhow!("TWITCH_INGEST_UNAVAILABLE"))?;
    Ok(Ingest {
        url,
        key,
        stream_id: None,
    })
}

pub fn revoke(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<()> {
    let reply = ctx.http.send(Request::form(
        format!("{}/oauth2/revoke", client.endpoints.auth),
        &[
            ("client_id", &client.client_id),
            ("token", tokens.access.expose_str()),
        ],
    ))?;
    // 400 "Invalid token" means it was already unusable.
    anyhow::ensure!(reply.ok() || reply.status == 400, "REVOKE_FAILED");
    Ok(())
}
