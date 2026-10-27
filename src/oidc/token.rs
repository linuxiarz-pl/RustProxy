use anyhow::{bail, ensure, Context as _, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::signature;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub(super) struct Claims {
    pub subject: String,
    pub username: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub groups: Vec<String>,
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .context("missing or invalid OIDC claim")
}

fn key_bytes(value: &Value, key: &str) -> Result<Vec<u8>> {
    let encoded = field(value, key)?;
    ensure!(encoded.len() < 2048, "OIDC JWK component too large");
    Ok(URL_SAFE_NO_PAD.decode(encoded)?)
}

fn validate_signature(key: &Value, alg: &str, signed: &[u8], signature_bytes: &[u8]) -> Result<()> {
    ensure!(
        key.get("use")
            .and_then(Value::as_str)
            .is_none_or(|usage| usage == "sig"),
        "OIDC JWK is not a signing key"
    );
    ensure!(
        key.get("alg")
            .and_then(Value::as_str)
            .is_none_or(|declared| declared == alg),
        "OIDC JWK algorithm mismatch"
    );
    match alg {
        "RS256" => {
            ensure!(field(key, "kty")? == "RSA", "OIDC key type mismatch");
            let n = key_bytes(key, "n")?;
            let e = key_bytes(key, "e")?;
            signature::RsaPublicKeyComponents { n: &n, e: &e }
                .verify(
                    &signature::RSA_PKCS1_2048_8192_SHA256,
                    signed,
                    signature_bytes,
                )
                .map_err(|_| anyhow::anyhow!("invalid OIDC signature"))?;
        }
        "ES256" => {
            ensure!(
                field(key, "kty")? == "EC" && field(key, "crv")? == "P-256",
                "OIDC key type mismatch"
            );
            let x = key_bytes(key, "x")?;
            let y = key_bytes(key, "y")?;
            ensure!(
                x.len() == 32 && y.len() == 32,
                "invalid OIDC curve coordinates"
            );
            let mut public = Vec::with_capacity(65);
            public.push(4);
            public.extend_from_slice(&x);
            public.extend_from_slice(&y);
            signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, public)
                .verify(signed, signature_bytes)
                .map_err(|_| anyhow::anyhow!("invalid OIDC signature"))?;
        }
        _ => bail!("unsupported OIDC signing algorithm"),
    }
    Ok(())
}

pub(super) fn verify_id_token(
    jwt: &str,
    jwks: &Value,
    expected_issuer: &str,
    client_id: &str,
    expected_nonce: &str,
) -> Result<Claims> {
    ensure!(jwt.len() <= 16384, "OIDC ID token too large");
    let mut parts = jwt.split('.');
    let head = parts.next().context("missing JWT header")?;
    let payload = parts.next().context("missing JWT payload")?;
    let signature = parts.next().context("missing JWT signature")?;
    ensure!(parts.next().is_none(), "invalid JWT encoding");
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(head)?)?;
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload)?)?;
    let alg = field(&header, "alg")?;
    ensure!(
        matches!(alg, "RS256" | "ES256"),
        "OIDC JWT algorithm not allowed"
    );
    let kid = header.get("kid").and_then(Value::as_str);
    let keys = jwks
        .get("keys")
        .and_then(Value::as_array)
        .context("invalid OIDC JWKS")?;
    ensure!(keys.len() <= 32, "too many OIDC signing keys");
    let candidates: Vec<_> = keys
        .iter()
        .filter(|key| {
            kid.map_or(true, |id| {
                key.get("kid").and_then(Value::as_str) == Some(id)
            }) && key
                .get("alg")
                .and_then(Value::as_str)
                .is_none_or(|configured| configured == alg)
                && key
                    .get("use")
                    .and_then(Value::as_str)
                    .is_none_or(|configured| configured == "sig")
        })
        .collect();
    ensure!(
        candidates.len() == 1,
        "OIDC signing key missing or ambiguous"
    );
    let signed = format!("{head}.{payload}");
    validate_signature(
        candidates[0],
        alg,
        signed.as_bytes(),
        &URL_SAFE_NO_PAD.decode(signature)?,
    )?;
    ensure!(
        field(&claims, "iss")? == expected_issuer,
        "OIDC issuer mismatch"
    );
    let audience = claims.get("aud").context("missing OIDC audience")?;
    let audiences: Vec<&str> = match audience {
        Value::String(value) => vec![value],
        Value::Array(values) => values
            .iter()
            .map(|value| value.as_str().context("invalid OIDC audience"))
            .collect::<Result<_>>()?,
        _ => bail!("invalid OIDC audience"),
    };
    ensure!(audiences.contains(&client_id), "OIDC audience mismatch");
    if audiences.len() > 1 {
        ensure!(
            field(&claims, "azp")? == client_id,
            "OIDC authorized party mismatch"
        );
    } else if let Some(azp) = claims.get("azp").and_then(Value::as_str) {
        ensure!(azp == client_id, "OIDC authorized party mismatch");
    }
    ensure!(
        field(&claims, "nonce")? == expected_nonce,
        "OIDC nonce mismatch"
    );
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let exp = claims
        .get("exp")
        .and_then(Value::as_u64)
        .context("missing OIDC expiration")?;
    ensure!(exp > now, "OIDC ID token expired");
    let issued = claims
        .get("iat")
        .and_then(Value::as_u64)
        .context("missing OIDC issuance time")?;
    ensure!(
        issued <= now.saturating_add(60),
        "OIDC token issued in the future"
    );
    if let Some(nbf) = claims.get("nbf") {
        ensure!(
            nbf.as_u64()
                .is_some_and(|start| start <= now.saturating_add(60)),
            "OIDC token is not yet valid"
        );
    }
    let subject = field(&claims, "sub")?.to_string();
    ensure!(
        !subject.is_empty() && subject.len() <= 256,
        "invalid OIDC subject"
    );
    let username = claims
        .get("preferred_username")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty() && name.len() <= 256)
        .unwrap_or(&subject)
        .to_string();
    let optional = |key| {
        claims
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty() && value.len() <= 256)
            .map(str::to_string)
    };
    let groups = claims
        .get("groups")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .take(32)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let email = if claims.get("email_verified").and_then(Value::as_bool) == Some(false) {
        None
    } else {
        optional("email")
    };
    Ok(Claims {
        subject,
        username,
        email,
        name: optional("name"),
        groups,
    })
}

pub(super) fn merge_userinfo(claims: &mut Claims, value: &Value) -> Result<()> {
    ensure!(
        field(value, "sub")? == claims.subject,
        "OIDC UserInfo subject mismatch"
    );
    if claims.username == claims.subject {
        if let Some(username) = value
            .get("preferred_username")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty() && name.len() <= 256)
        {
            claims.username = username.to_string();
        }
    }
    if claims.name.is_none() {
        claims.name = value
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty() && name.len() <= 256)
            .map(str::to_string);
    }
    if claims.email.is_none() && value.get("email_verified").and_then(Value::as_bool) != Some(false)
    {
        claims.email = value
            .get("email")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty() && name.len() <= 256)
            .map(str::to_string);
    }
    if claims.groups.is_empty() {
        if let Some(groups) = value.get("groups").and_then(Value::as_array) {
            claims.groups = groups
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !name.is_empty() && name.len() <= 128)
                .take(32)
                .map(str::to_string)
                .collect();
        }
    }
    Ok(())
}
