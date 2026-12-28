//! Kick: OAuth 2.1 authorization code with PKCE. Kick's token endpoint
//! requires a client secret, so this works only with the owner's own app,
//! whose secret stays in this Mac's Keychain. References, read 2026-12-28:
//! https://docs.kick.com/getting-started/generating-tokens-oauth2-flow
//! https://docs.kick.com/getting-started/scopes
//! https://docs.kick.com/apis/channels and https://docs.kick.com/apis/users
use super::{
    Client, Ctx, Event, Identity, Ingest, PendingAuth,
    http::{Request, form_encode},
    oauth::{Callback, Loopback, Tokens, base64url, now_unix, pkce_challenge, random_token},
    vault::Secret,
};
use std::time::Duration;

pub const SCOPES: &str = "user:read channel:read streamkey:read";
pub const REDIRECT_PATH: &str = "/callback";
const AUTHORIZATION_TIMEOUT: Duration = Duration::from_secs(300);

/// The exact redirect URI the owner registers in Kick's developer settings.
pub fn redirect_uri(port: u16) -> String {
    format!("http://localhost:{port}{REDIRECT_PATH}")
}

pub fn connect(ctx: &Ctx, client: &Client) -> anyhow::Result<(Identity, Tokens)> {
    let secret = client
        .secret()
        .ok_or_else(|| anyhow::anyhow!("CLIENT_SECRET_REQUIRED"))?;
    // Kick matches the registered redirect URI exactly, so the port is fixed.
    let loopback = Loopback::bind(client.redirect_port, REDIRECT_PATH, true)?;
    let redirect_uri = redirect_uri(loopback.port);
    let verifier = random_token(64);
    let state = random_token(32);
    let browser_url = format!(
        "{}/oauth/authorize?{}",
        client.endpoints.auth,
        form_encode(&[
            ("client_id", &client.client_id),
            ("response_type", "code"),
            ("redirect_uri", &redirect_uri),
            ("state", &state),
            ("scope", SCOPES),
            ("code_challenge", &pkce_challenge(&verifier)),
            ("code_challenge_method", "S256"),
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
    let reply = ctx.http.send(Request::form(
        format!("{}/oauth/token", client.endpoints.token),
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &client.client_id),
            ("client_secret", secret),
            ("redirect_uri", &redirect_uri),
            ("code_verifier", &verifier),
            ("code", code.expose_str()),
        ],
    ))?;
    anyhow::ensure!(reply.ok(), "TOKEN_EXCHANGE_REFUSED");
    let tokens = Tokens::from_reply(&reply.json(), now_unix())?;
    anyhow::ensure!(
        tokens.scopes.is_empty() || tokens.scopes.iter().any(|s| s == "streamkey:read"),
        "SCOPE_NOT_GRANTED"
    );
    let identity = identify(ctx, client, &tokens)?;
    Ok((identity, tokens))
}

fn identify(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<Identity> {
    let reply = ctx.http.send(
        Request::get(format!("{}/public/v1/users", client.endpoints.api))
            .bearer(tokens.access.expose_str()),
    )?;
    match reply.status {
        401 => anyhow::bail!("TOKEN_REJECTED"),
        _ => anyhow::ensure!(reply.ok(), "KICK_UNAVAILABLE"),
    }
    let body = reply.json();
    let user = &body["data"][0];
    let (Some(id), Some(name)) = (user["user_id"].as_u64(), user["name"].as_str()) else {
        anyhow::bail!("KICK_IDENTITY_UNAVAILABLE");
    };
    Ok(Identity {
        account_id: id.to_string(),
        login: name.to_owned(),
        display_name: name.to_owned(),
        scopes: if tokens.scopes.is_empty() {
            SCOPES.split(' ').map(str::to_owned).collect()
        } else {
            tokens.scopes.clone()
        },
    })
}

pub fn refresh(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<Tokens> {
    let secret = client
        .secret()
        .ok_or_else(|| anyhow::anyhow!("CLIENT_SECRET_REQUIRED"))?;
    let refresh = tokens
        .refresh
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("TOKEN_REVOKED"))?;
    let reply = ctx.http.send(Request::form(
        format!("{}/oauth/token", client.endpoints.token),
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &client.client_id),
            ("client_secret", secret),
            ("refresh_token", refresh.expose_str()),
        ],
    ))?;
    if matches!(reply.status, 400 | 401) {
        anyhow::bail!("TOKEN_REVOKED");
    }
    anyhow::ensure!(reply.ok(), "KICK_UNAVAILABLE");
    let mut next = Tokens::from_reply(&reply.json(), now_unix())?;
    if next.refresh.is_none() {
        next.refresh = Some(Secret::from_string(refresh.expose_str().to_owned()));
    }
    if next.scopes.is_empty() {
        next.scopes = tokens.scopes.clone();
    }
    Ok(next)
}

/// With no parameters `GET /public/v1/channels` returns the authorised
/// user's channel, whose `stream` object carries `url` and `key`.
pub fn ingest(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<Ingest> {
    let reply = ctx.http.send(
        Request::get(format!("{}/public/v1/channels", client.endpoints.api))
            .bearer(tokens.access.expose_str()),
    )?;
    match reply.status {
        401 => anyhow::bail!("TOKEN_REJECTED"),
        403 => anyhow::bail!("SCOPE_NOT_GRANTED"),
        _ => anyhow::ensure!(reply.ok(), "KICK_UNAVAILABLE"),
    }
    let body = reply.json();
    let stream = &body["data"][0]["stream"];
    let (Some(url), Some(key)) = (
        stream["url"].as_str().filter(|u| !u.is_empty()),
        stream["key"].as_str().filter(|k| !k.is_empty()),
    ) else {
        anyhow::bail!("STREAM_KEY_UNAVAILABLE");
    };
    Ok(Ingest {
        url: url.to_owned(),
        key: Secret::from_string(key.to_owned()),
        stream_id: None,
    })
}

pub fn revoke(ctx: &Ctx, client: &Client, tokens: &Tokens) -> anyhow::Result<()> {
    let secret = client
        .secret()
        .ok_or_else(|| anyhow::anyhow!("CLIENT_SECRET_REQUIRED"))?;
    let token = tokens.refresh.as_ref().unwrap_or(&tokens.access);
    let hint = if tokens.refresh.is_some() {
        "refresh_token"
    } else {
        "access_token"
    };
    let reply = ctx.http.send(
        Request::form(
            format!("{}/oauth/revoke", client.endpoints.token),
            &[("token", token.expose_str()), ("token_type_hint", hint)],
        )
        .header(
            "Authorization",
            format!("Basic {}", basic(&format!("{}:{secret}", client.client_id))),
        ),
    )?;
    anyhow::ensure!(reply.ok() || reply.status == 400, "REVOKE_FAILED");
    Ok(())
}

/// Standard base64 with padding, for the Basic credentials of `/oauth/revoke`.
fn basic(text: &str) -> String {
    let mut encoded = base64url(text.as_bytes())
        .replace('-', "+")
        .replace('_', "/");
    while encoded.len() % 4 != 0 {
        encoded.push('=');
    }
    encoded
}

#[cfg(test)]
mod tests {
    #[test]
    fn basic_credentials_use_padded_standard_base64() {
        assert_eq!(
            super::basic("Aladdin:open sesame"),
            "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(super::basic("a:b?>"), "YTpiPz4=");
        assert_eq!(
            super::redirect_uri(47821),
            "http://localhost:47821/callback"
        );
    }
}
