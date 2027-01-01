// Short-lived, private stdin/stdout protocol. Never send provider errors to logs.
use anyhow::{Context, Result, ensure};
use openidconnect::{core::*, *};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Extra {
    #[serde(flatten)]
    fields: BTreeMap<String, Value>,
}
impl AdditionalClaims for Extra {}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Discovery {
    end_session_endpoint: Option<String>,
}
impl AdditionalProviderMetadata for Discovery {}

type Metadata = ProviderMetadata<
    Discovery,
    CoreAuthDisplay,
    CoreClientAuthMethod,
    CoreClaimName,
    CoreClaimType,
    CoreGrantType,
    CoreJweContentEncryptionAlgorithm,
    CoreJweKeyManagementAlgorithm,
    CoreJsonWebKey,
    CoreResponseMode,
    CoreResponseType,
    CoreSubjectIdentifierType,
>;
type Fields = IdTokenFields<
    Extra,
    EmptyExtraTokenFields,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJwsSigningAlgorithm,
>;
type RelyingParty = Client<
    Extra,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    StandardTokenResponse<Fields, CoreTokenType>,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

#[derive(Deserialize)]
struct Input {
    issuer: String,
    client: String,
    secret: String,
    redirect: String,
    scopes: String,
    claim: String,
    groups_required: bool,
    logout: String,
    action: Value,
}

fn secure(value: &str) -> Result<url::Url> {
    let url = url::Url::parse(value)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
    );
    Ok(url)
}

async fn run(i: Input) -> Result<Value> {
    let http = reqwest::ClientBuilder::new()
        .https_only(true)
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    exchange(i, &|request| {
        let http = http.clone();
        async move {
            http.call(request)
                .await
                .map_err(|_| std::io::Error::other("provider unavailable"))
        }
    })
    .await
}

async fn exchange<C>(i: Input, http: &C) -> Result<Value>
where
    C: for<'a> AsyncHttpClient<'a, Error = std::io::Error>,
{
    let metadata = Metadata::discover_async(IssuerUrl::new(i.issuer)?, http).await?;
    if i.action == "logout" {
        let mut url = secure(
            metadata
                .additional_metadata()
                .end_session_endpoint
                .as_deref()
                .context("logout unsupported")?,
        )?;
        url.query_pairs_mut()
            .append_pair("client_id", &i.client)
            .append_pair("post_logout_redirect_uri", &i.logout);
        return Ok(json!({"url":url.as_str()}));
    }
    secure(metadata.authorization_endpoint().as_str())?;
    secure(
        metadata
            .token_endpoint()
            .context("token endpoint")?
            .as_str(),
    )?;
    let methods = serde_json::to_value(metadata.token_endpoint_auth_methods_supported())?;
    let post = methods.as_array().is_some_and(|list| {
        !list.iter().any(|v| v == "client_secret_basic")
            && list.iter().any(|v| v == "client_secret_post")
    });
    let has_info = metadata.userinfo_endpoint().is_some();
    let mut client = RelyingParty::from_provider_metadata(
        metadata,
        ClientId::new(i.client.clone()),
        Some(ClientSecret::new(i.secret)),
    )
    .set_redirect_uri(RedirectUrl::new(i.redirect)?);
    if post {
        client = client.set_auth_type(AuthType::RequestBody);
    }
    if i.action == "start" {
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .set_pkce_challenge(challenge);
        for scope in i.scopes.split_ascii_whitespace().filter(|s| *s != "openid") {
            request = request.add_scope(Scope::new(scope.to_owned()));
        }
        let (url, state, nonce) = request.url();
        return Ok(
            json!({"url":url.as_str(),"state":state.secret(),"nonce":nonce.secret(),"verifier":verifier.secret()}),
        );
    }
    let field = |key: &str| {
        i.action[key]
            .as_str()
            .map(String::from)
            .context("missing field")
    };
    let response = client
        .exchange_code(AuthorizationCode::new(field("code")?))?
        .set_pkce_verifier(PkceCodeVerifier::new(field("verifier")?))
        .request_async(http)
        .await?;
    let verifier = client.id_token_verifier();
    let id = response.id_token().context("id token")?;
    let claims = id.claims(&verifier, &Nonce::new(field("nonce")?))?;
    ensure!(
        claims
            .authorized_party()
            .is_none_or(|azp| azp.as_str() == i.client)
    );
    ensure!(claims.audiences().len() == 1 || claims.authorized_party().is_some());
    if let Some(expected) = claims.access_token_hash() {
        let actual = AccessTokenHash::from_token(
            response.access_token(),
            id.signing_alg()?,
            id.signing_key(&verifier)?,
        )?;
        ensure!(&actual == expected);
    }
    // Only an absent claim can fall back to UserInfo. An explicitly null
    // or malformed group value must fail closed in the application.
    let mut groups = claims.additional_claims().fields.get(&i.claim).cloned();
    let mut username = claims.preferred_username().map(|n| n.as_str().to_owned());
    if i.groups_required && groups.is_none() && has_info {
        let info: UserInfoClaims<Extra, CoreGenderClaim> = client
            .user_info(
                response.access_token().clone(),
                Some(claims.subject().clone()),
            )?
            .request_async(http)
            .await?;
        ensure!(info.subject() == claims.subject());
        groups = info.additional_claims().fields.get(&i.claim).cloned();
        username = username.or_else(|| info.preferred_username().map(|n| n.as_str().to_owned()));
    }
    Ok(json!({"sub":claims.subject().as_str(),"username":username,"groups":groups}))
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let Ok(input) = serde_json::from_reader(std::io::stdin()) else {
        std::process::exit(1)
    };
    match tokio::time::timeout(Duration::from_secs(25), run(input)).await {
        Ok(Ok(result)) => println!("{result}"),
        _ => std::process::exit(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration as Span, Utc};
    fn key() -> CoreRsaPrivateSigningKey {
        let out = std::process::Command::new("openssl")
            .args(["genrsa", "-traditional", "2048"])
            .output()
            .unwrap();
        assert!(out.status.success());
        CoreRsaPrivateSigningKey::from_pem(
            &String::from_utf8(out.stdout).unwrap(),
            Some(JsonWebKeyId::new("current".into())),
        )
        .unwrap()
    }
    #[tokio::test]
    async fn discovery_pkce_signed_tokens_and_subject_binding() {
        let issuer = "https://provider.test";
        let signer = key();
        let other = key();
        for case in [
            "valid",
            "start",
            "signature",
            "issuer",
            "audience",
            "nonce",
            "expiry",
            "azp",
            "userinfo",
            "missing",
            "offline",
        ] {
            let now = Utc::now();
            let claims = CoreIdTokenClaims::new(
                IssuerUrl::new(
                    if case == "issuer" {
                        "https://wrong.test"
                    } else {
                        issuer
                    }
                    .into(),
                )
                .unwrap(),
                vec![Audience::new(
                    if case == "audience" { "wrong" } else { "app" }.into(),
                )],
                now + Span::seconds(if case == "expiry" { -600 } else { 600 }),
                now,
                StandardClaims::new(SubjectIdentifier::new("person".into())),
                EmptyAdditionalClaims {},
            )
            .set_nonce(Some(Nonce::new(
                if case == "nonce" { "wrong" } else { "expected" }.into(),
            )))
            .set_authorized_party(Some(ClientId::new(
                if case == "azp" { "wrong" } else { "app" }.into(),
            )));
            let id = CoreIdToken::new(
                claims,
                if case == "signature" { &other } else { &signer },
                CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
                None,
                None,
            )
            .unwrap()
            .to_string();
            let mock = |request: http::Request<Vec<u8>>| {
                let response = match request.uri().path() {
                    "/.well-known/openid-configuration" => {
                        json!({"issuer":issuer,"authorization_endpoint":"https://provider.test/auth","token_endpoint":"https://provider.test/token","userinfo_endpoint":"https://provider.test/info","jwks_uri":"https://provider.test/keys","response_types_supported":["code"],"subject_types_supported":["public"],"id_token_signing_alg_values_supported":["RS256"]})
                    }
                    "/keys" => json!({"keys":[signer.as_verification_key()]}),
                    "/token" if case == "missing" => {
                        json!({"access_token":"access","token_type":"Bearer"})
                    }
                    "/token" => {
                        json!({"access_token":"access","token_type":"Bearer","id_token":id})
                    }
                    "/info" => {
                        json!({"sub":if case=="userinfo"{"another"}else{"person"},"groups":["members"]})
                    }
                    _ => panic!("unexpected endpoint"),
                };
                std::future::ready(if case == "offline" {
                    Err(std::io::Error::other("offline"))
                } else {
                    Ok(http::Response::builder()
                        .header("content-type", "application/json")
                        .body(response.to_string().into_bytes())
                        .unwrap())
                })
            };
            let input = Input {
                issuer: issuer.into(),
                client: "app".into(),
                secret: "fixture".into(),
                redirect: "https://app.test/auth/oidc/callback".into(),
                scopes: "openid groups".into(),
                claim: "groups".into(),
                groups_required: true,
                logout: String::new(),
                action: if case == "start" {
                    json!("start")
                } else {
                    json!({"nonce":"expected","verifier":"x".repeat(64),"code":"example"})
                },
            };
            let outcome = exchange(input, &mock).await;
            match case {
                "start" => assert!(
                    outcome.unwrap()["url"]
                        .as_str()
                        .unwrap()
                        .contains("code_challenge_method=S256")
                ),
                "valid" => assert_eq!(outcome.unwrap()["groups"], json!(["members"])),
                _ => assert!(outcome.is_err(), "{case}"),
            }
        }
    }
}
