use std::io::{stdin, stdout, Write};
use std::process::exit;

use reqwest::Error as ReqwestError;
use serde::Deserialize;
use serde_json::Error as SerdeError;
use thiserror::Error;
use url::Url;

use crate::api_context::SetupError;
use crate::common::{BunqyyError, SetupContext};

const BUNQ_OAUTH_BASE_URL: &str = "https://api.oauth.bunq.com/v1";
const BUNQ_TOKEN_ENDPOINT: &str = constcat::concat!(BUNQ_OAUTH_BASE_URL, "/token");
const BUNQ_OAUTH_GRANT_PAGE_URL: &str = "https://oauth.bunq.com/auth";

const REDIRECT_URI: &str = "http://127.0.0.1:5454";

#[derive(Debug, Error)]
pub(crate) enum OAuthError {
    #[error("code from oauth is invalid")]
    InvalidCode,
    #[error("request failed: {0}")]
    RequestFailure(ReqwestError),
    #[error("unable to parse json from response")]
    InvalidJson,
}

/// Get the access token by performing the oauth flow
pub fn get_access_token(setup_context: &SetupContext) -> Result<String, OAuthError> {
    let url = create_auth_url(&setup_context);

    println!("Visit the URL below and follow the process");
    println!("{}", url);
    println!("Find the \"code\" in your redirect URL and paste it here:");
    stdout().flush().expect("cannot flush");
    let mut code = String::new();

    stdin()
        .read_line(&mut code)
        .map_err(|_| OAuthError::InvalidCode)
        .map(|_| code.trim())
        .and_then(|code| match code.len() < 4 {
            true => return Err(OAuthError::InvalidCode),
            false => Ok(code),
        })
        .and_then(|code| exchange_token(code, setup_context))
}

/// Exchange the code bunqyy gave back for a real access token
fn exchange_token(code: &str, setup_context: &SetupContext) -> Result<String, OAuthError> {
    let client = reqwest::blocking::Client::new();

    client
        .post(BUNQ_TOKEN_ENDPOINT)
        .query(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", setup_context.client_id.as_str()),
            ("client_secret", setup_context.client_secret.as_str()),
            ("redirect_uri", REDIRECT_URI),
        ])
        .send()
        .map_err(|err| OAuthError::RequestFailure(err))
        .and_then(|response| {
            response
                .json::<TokenExchangeResult>()
                .map_err(|_| OAuthError::InvalidJson)
        })
        .map(|exchange_result| exchange_result.access_token)
}

/// Create an url that should be followed to execute the oauth grant at bunqyy's website
fn create_auth_url(setup_context: &SetupContext) -> Url {
    let mut url = Url::parse(BUNQ_OAUTH_GRANT_PAGE_URL).expect("URL to be created");

    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", setup_context.client_id.as_str())
        .append_pair("redirect_uri", REDIRECT_URI);

    url
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct TokenExchangeResult {
    access_token: String,
    token_type: String,
}
