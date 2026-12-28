//! YouTube Live: Google OAuth for desktop apps (PKCE + loopback redirect on
//! 127.0.0.1) and the Live Streaming API. References, read 2026-12-28:
//! https://developers.google.com/identity/protocols/oauth2/native-app
//! https://developers.google.com/youtube/v3/live/docs/liveStreams
//! https://developers.google.com/youtube/v3/live/docs/liveBroadcasts
//! https://developers.google.com/youtube/v3/docs/channels/list
use super::{
    Client, Ctx, Event, Identity, Ingest, PendingAuth,
    http::{Request, Response, form_encode},
    oauth::{Callback, Loopback, Tokens, now_unix, pkce_challenge, random_token, rfc3339},
    store::Broadcast,
    vault::Secret,
};
use serde_json::json;
use std::time::Duration;

pub const SCOPE: &str = "https://www.googleapis.com/auth/youtube";
/// Title of the reusable stream Motive creates and looks for.
pub const STREAM_TITLE: &str = "Motive";
const AUTHORIZATION_TIMEOUT: Duration = Duration::from_secs(300);

pub fn connect(ctx: &Ctx, client: &Client) -> anyhow::Result<(Identity, Tokens)> {
    // Google's desktop rule: any free port on the loopback IP literal, no path.
    let loopback = Loopback::bind(0, "/", false)?;
    let redirect_uri = format!("http://127.0.0.1:{}", loopback.port);
    let verifier = random_token(64);
    let state = random_token(32);
    let browser_url = format!(
        "{}/o/oauth2/v2/auth?{}",
        client.endpoints.auth,
        form_encode(&[
            ("client_id", &client.client_id),
            ("redirect_uri", &redirect_uri),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("code_challenge", &pkce_challenge(&verifier)),
            ("code_challenge_method", "S256"),
            ("state", &state),
        ])
    );
    ctx.emit(Event::Pending(PendingAuth {
        user_code: None,
        browser_url,
        expires_at: now_unix() + AUTHORIZATION_TIMEOUT.as_secs(),
    }));
    let code = match loopback.wait(
        &state,
        ctx.authorization_timeout.unwrap_or(AUTHORIZATION_TIMEOUT),
        &ctx.cancel,
    )? {
        Callback::Code(code) => code,
        Callback::Denied(_) => anyhow::bail!("AUTHORIZATION_NOT_COMPLETED"),
    };
    drop(loopback);
    let secret = client.secret();
    let mut fields = vec![
        ("client_id", client.client_id.as_str()),
        ("code", code.expose_str()),
        ("code_verifier", verifier.as_str()),
        ("grant_type", "authorization_code"),
        ("redirect_uri", redirect_uri.as_str()),
    ];
    // Google lists client_secret as optional for desktop clients and says it
    // "is obviously not treated as a secret"; it is sent only when the owner stored one.
    if let Some(secret) = secret {
        fields.push(("client_secret", secret));
    }
    let reply = ctx.http.send(Request::form(
        format!("{}/token", client.endpoints.token),
        &fields,
    ))?;
    anyhow::ensure!(reply.ok(), "TOKEN_EXCHANGE_REFUSED");
    let tokens = Tokens::from_reply(&reply.json(), now_unix())?;
    // Without a refresh token the connection would die within the hour.
    anyhow::ensure!(tokens.refresh.is_some(), "TOKEN_RESPONSE_INVALID");
    anyhow::ensure!(
        tokens.scopes.is_empty() || tokens.scopes.iter().any(|s| s == SCOPE),
        "SCOPE_NOT_GRANTED"
    );
    let identity = identify(ctx, client, &tokens)?;
    Ok((identity, tokens))
}

fn api_failure(reply: &Response, fallback: &'static str) -> anyhow::Error {
    if reply.status == 401 {
        return anyhow::anyhow!("TOKEN_REJECTED");
    }
    // Documented `error.errors[].reason` values the owner can act on.
    let body = reply.json();
    let reason = body["error"]["errors"][0]["reason"].as_str().unwrap_or("");
    anyhow::anyhow!(match reason {
        "liveStreamingNotEnabled" => "YOUTUBE_LIVE_NOT_ENABLED",
        "insufficientLivePermissions" | "livePermissionBlocked" => "YOUTUBE_LIVE_NOT_PERMITTED",
        "quotaExceeded" | "dailyLimitExceeded" => "YOUTUBE_QUOTA_EXCEEDED",
        "invalidScheduledStartTime" => "YOUTUBE_INVALID_START_TIME",
        "invalidTitle" | "titleRequired" => "INVALID_BROADCAST_TITLE",
        "userBroadcastsExceedLimit" => "YOUTUBE_BROADCAST_LIMIT",
        _ => fallback,
    })
}

fn identify(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<Identity> {
    let reply = ctx.http.send(
        Request::get(format!(
            "{}/youtube/v3/channels?part=snippet&mine=true",
            client.endpoints.api
        ))
        .bearer(tokens.access.expose_str()),
    )?;
    if !reply.ok() {
        return Err(api_failure(&reply, "YOUTUBE_UNAVAILABLE"));
    }
    let body = reply.json();
    let channel = &body["items"][0];
    let (Some(id), Some(title)) = (channel["id"].as_str(), channel["snippet"]["title"].as_str())
    else {
        // A Google account with no YouTube channel has nothing to stream to.
        anyhow::bail!("YOUTUBE_CHANNEL_MISSING");
    };
    Ok(Identity {
        account_id: id.to_owned(),
        login: channel["snippet"]["customUrl"]
            .as_str()
            .unwrap_or(title)
            .to_owned(),
        display_name: title.to_owned(),
        scopes: if tokens.scopes.is_empty() {
            vec![SCOPE.to_owned()]
        } else {
            tokens.scopes.clone()
        },
    })
}

/// Google keeps the refresh token; only the access token is replaced.
pub fn refresh(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<Tokens> {
    let refresh = tokens
        .refresh
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("TOKEN_REVOKED"))?;
    let secret = client.secret();
    let mut fields = vec![
        ("client_id", client.client_id.as_str()),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh.expose_str()),
    ];
    if let Some(secret) = secret {
        fields.push(("client_secret", secret));
    }
    let reply = ctx.http.send(Request::form(
        format!("{}/token", client.endpoints.token),
        &fields,
    ))?;
    if reply.status == 400 || reply.status == 401 {
        // `invalid_grant`: revoked, unused for six months, or the seven-day
        // limit of a consent screen left in "Testing".
        anyhow::bail!("TOKEN_REVOKED");
    }
    anyhow::ensure!(reply.ok(), "YOUTUBE_UNAVAILABLE");
    let mut next = Tokens::from_reply(&reply.json(), now_unix())?;
    if next.refresh.is_none() {
        next.refresh = Some(Secret::from_string(refresh.expose_str().to_owned()));
    }
    if next.scopes.is_empty() {
        next.scopes = tokens.scopes.clone();
    }
    Ok(next)
}

/// Finds Motive's reusable stream or creates it, and returns its RTMPS ingest.
pub fn ingest(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<Ingest> {
    let api = &client.endpoints.api;
    let reply = ctx.http.send(
        Request::get(format!(
            "{api}/youtube/v3/liveStreams?part=id,snippet,cdn,contentDetails&mine=true&maxResults=50"
        ))
        .bearer(tokens.access.expose_str()),
    )?;
    if !reply.ok() {
        return Err(api_failure(&reply, "YOUTUBE_UNAVAILABLE"));
    }
    let listed = reply.json();
    let existing = listed["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| {
            item["snippet"]["title"] == STREAM_TITLE && item["cdn"]["ingestionType"] == "rtmp"
        })
        .cloned();
    let stream = match existing {
        Some(stream) => stream,
        None => {
            let reply = ctx.http.send(
                Request::json(
                    format!("{api}/youtube/v3/liveStreams?part=snippet,cdn,contentDetails"),
                    &json!({"snippet":{"title":STREAM_TITLE},
                        "cdn":{"ingestionType":"rtmp","resolution":"variable","frameRate":"variable"},
                        "contentDetails":{"isReusable":true}}),
                )
                .bearer(tokens.access.expose_str()),
            )?;
            if !reply.ok() {
                return Err(api_failure(&reply, "YOUTUBE_UNAVAILABLE"));
            }
            reply.json()
        }
    };
    let info = &stream["cdn"]["ingestionInfo"];
    let (Some(id), Some(url), Some(key)) = (
        stream["id"].as_str(),
        info["rtmpsIngestionAddress"].as_str(),
        info["streamName"].as_str().filter(|k| !k.is_empty()),
    ) else {
        anyhow::bail!("STREAM_KEY_UNAVAILABLE");
    };
    Ok(Ingest {
        url: url.to_owned(),
        key: Secret::from_string(key.to_owned()),
        stream_id: Some(id.to_owned()),
    })
}

pub fn valid_privacy(privacy: &str) -> bool {
    ["private", "unlisted", "public"].contains(&privacy)
}

/// Creates a broadcast that starts and ends with the encoder, bound to
/// Motive's stream. Nothing is transmitted by this call.
pub fn prepare_broadcast(
    ctx: &Ctx,
    client: &Client,
    tokens: &Tokens,
    stream_id: &str,
    title: &str,
    privacy: &str,
    made_for_kids: bool,
) -> anyhow::Result<Broadcast> {
    let api = &client.endpoints.api;
    let now = now_unix();
    let reply = ctx.http.send(
        Request::json(
            format!("{api}/youtube/v3/liveBroadcasts?part=snippet,status,contentDetails"),
            &json!({"snippet":{"title":title,"scheduledStartTime":rfc3339(now)},
                "status":{"privacyStatus":privacy,"selfDeclaredMadeForKids":made_for_kids},
                "contentDetails":{"enableAutoStart":true,"enableAutoStop":true,
                    "monitorStream":{"enableMonitorStream":false}}}),
        )
        .bearer(tokens.access.expose_str()),
    )?;
    if !reply.ok() {
        return Err(api_failure(&reply, "YOUTUBE_UNAVAILABLE"));
    }
    let created = reply.json();
    let id = created["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 128)
        .ok_or_else(|| anyhow::anyhow!("YOUTUBE_UNAVAILABLE"))?
        .to_owned();
    // `bind` takes query parameters and an empty body.
    let mut bind = Request::get(format!(
        "{api}/youtube/v3/liveBroadcasts/bind?{}",
        form_encode(&[
            ("id", &id),
            ("streamId", stream_id),
            ("part", "id,contentDetails")
        ])
    ))
    .bearer(tokens.access.expose_str());
    bind.method = "POST";
    let reply = ctx.http.send(bind)?;
    if !reply.ok() {
        return Err(api_failure(&reply, "YOUTUBE_BIND_FAILED"));
    }
    Ok(Broadcast {
        id,
        title: title.to_owned(),
        privacy: privacy.to_owned(),
        made_for_kids,
        created_at: now,
    })
}

pub fn revoke(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<()> {
    // Revoking the refresh token also invalidates its access tokens. The token
    // goes in the form body (RFC 7009), not in the URL Google's sample shows.
    let token = tokens.refresh.as_ref().unwrap_or(&tokens.access);
    let reply = ctx.http.send(Request::form(
        format!("{}/revoke", client.endpoints.token),
        &[("token", token.expose_str())],
    ))?;
    anyhow::ensure!(reply.ok() || reply.status == 400, "REVOKE_FAILED");
    Ok(())
}
