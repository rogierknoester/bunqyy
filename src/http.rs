use std::fmt::Debug;
use std::str::FromStr;

use http::{HeaderName, HeaderValue, Method, StatusCode};
use log::{debug, error};
use reqwest::blocking::{ClientBuilder, Request as ReqwestRequest, Response as ReqwestResponse};
use reqwest::{Client, Error};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use thiserror::Error;
use url::Url;

use crate::api_context::{
    refresh_session, ApiContext, AuthError, ManagedApiContext, SessionContext,
};
use crate::signing::{create_signer, Signer};

pub enum WellKnownBunqHeaders {
    Authentication,
    Signature,
}

impl From<WellKnownBunqHeaders> for String {
    fn from(value: WellKnownBunqHeaders) -> Self {
        match value {
            WellKnownBunqHeaders::Authentication => "X-Bunq-Client-Authentication",
            WellKnownBunqHeaders::Signature => "X-Bunq-Client-Signature",
        }
        .to_owned()
    }
}

struct Header(String, String);

struct Request<'a> {
    method: Method,
    url: &'a str,
    body: Option<String>,
    headers: Vec<Header>,
}

impl<'a> Request<'a> {
    fn new(method: Method, url: &'a str, body: Option<String>, headers: Vec<Header>) -> Self {
        Self {
            method,
            url,
            body,
            headers,
        }
    }

    fn get(url: &'a str) -> Self {
        Self::new(Method::GET, url, None, vec![])
    }
}

struct Response {
    code: StatusCode,
    contents: Option<String>,
}

type Middlewares = Vec<Box<dyn RequestMiddleware>>;

struct HttpClient<'a> {

    middlewares: Middlewares,
    sender: Option<Box<dyn RequestMiddleware>>,
}

impl<'a> HttpClient<'a> {
    fn for_reqwest(token: &'a str, middlewares: Option<Middlewares>) -> Self {
        Self {
            token,
            middlewares: middlewares.unwrap_or(Vec::new()),
            sender: Some(Box::new(ReqwestSendingMiddleware {})),
        }
    }

    fn bring_your_own_sender(token: &'a str, middlewares: Middlewares) -> Self {
        Self {
            token,
            middlewares,
            sender: None,
        }
    }

    fn get(self, url: &str) {
        self.send(Request::get(url));
    }

    fn send(self, request: Request<'a>) -> Result<Response, HttpError> {
        let final_midlewares: Vec<Box<dyn RequestMiddleware>> = match self.sender {
            Some(sender) => self.middlewares.into_iter().chain(vec![sender]).collect(),
            None => self.middlewares,
        };

        let Some((initial, others)) = final_midlewares.split_first() else {
            error!("no middleware available to kickoff request");
            return Err(HttpError::ClientIssue);
        };

        let intial_next = Next {
            middlewares: others,
        };

        initial.handle(request, intial_next)
    }
}

impl From<ReqwestResponse> for Response {
    fn from(value: ReqwestResponse) -> Self {
        Response {
            code: value.status(),
            contents: value.text().ok(),
        }
    }
}

struct ReqwestSendingMiddleware {}
impl RequestMiddleware for ReqwestSendingMiddleware {
    fn handle(&self, request: Request, _next: Next<'_>) -> Result<Response, HttpError> {
        let client = ClientBuilder::new()
            .user_agent("bunqyy")
            .build()
            .map_err(|e| {
                error!("unable to build reqwest client: {e}");
                HttpError::ClientIssue
            })?;

        let mut reqwest_request = client.request(request.method, Url::parse(request.url).unwrap());

        for header in &request.headers {
            reqwest_request = reqwest_request.header(header.0.as_str(), header.1.as_str());
        }

        let response: Response = reqwest_request
            .send()
            .map_err(|e| {
                error!("{e}");
                HttpError::RequestIssue
            })?
            .into();

        Ok(response)
    }
}

struct Next<'a> {
    middlewares: &'a [Box<dyn RequestMiddleware>],
}

impl<'a> Next<'a> {
    fn run(&self, request: Request) -> Result<Response, HttpError> {
        if let Some((next, remaining)) = self.middlewares.split_first() {
            return next.handle(
                request,
                Next {
                    middlewares: remaining,
                },
            );
        }

        panic!("joe");
    }
}

trait RequestMiddleware {
    fn handle(&self, request: Request, next: Next<'_>) -> Result<Response, HttpError>;
}

#[derive(Debug, Error)]
pub(crate) enum HttpError {
    #[error("unable to build an http client")]
    ClientIssue,
    #[error("issue with sending request")]
    RequestIssue,
    #[error("issue in reqwuest: {0}")]
    ReqwestError(Error),

    #[error("issue during middleware logic: {0}")]
    MiddlewareIssue(String),

    #[error("authentication issue: {0}")]
    Auth(AuthError),
}

impl From<Error> for HttpError {
    fn from(err: Error) -> Self {
        HttpError::ReqwestError(err)
    }
}

/// Get a new unauthenticated bunq client.
/// Can be used for requests during the authentication flow, such as getting
pub fn get_unauthenticated_client(token: &str) -> Result<HttpClient, HttpError> {
    Ok(HttpClient::for_reqwest(token, None))
}

#[allow(dead_code)]
pub fn get_authenticated_client(api_context: &ManagedApiContext) -> Result<(), HttpError> {
    Ok(HttpClient::for_reqwest(token, None))
    return Err(HttpError::ClientIssue);
    // let reqwest_client = get_unauthenticated_client()?;
    // let client = MiddlewareClientBuilder::new(reqwest_client)
    //     .with(SessionRefreshingMiddleware {
    //         api_context: api_context.clone(),
    //     })
    //     .with(SigningMiddleware {
    //         api_context: api_context.clone(),
    //     })
    //     .build();
    //
    // Ok(client)
}

/// A bunq error object. Simply describes the error that occurred and also a translated version
/// for the user.
#[derive(Deserialize, Error, Debug)]
#[error("Bunq response error: {error_description_translated}")]
pub struct BunqError {
    pub error_description: String,
    pub error_description_translated: String,
}

/// A bunq error response can have multiple error objects
#[derive(Deserialize)]
pub struct BunqResponseError {
    #[serde(rename = "Error")]
    pub error: Vec<BunqError>,
}

///
#[derive(Deserialize)]
pub struct BunqResponseSuccess<Content> {
    #[serde(rename = "Response")]
    pub response: Vec<Content>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
pub struct BunqPagination {
    pub future_url: Option<String>,
    pub newer_url: Option<String>,
    pub older_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum BunqResponse<Content> {
    Success(BunqResponseSuccess<Content>),
    Error(BunqResponseError),
}

pub fn process_response_content<T>(response_content: &str) -> anyhow::Result<BunqResponse<T>>
where
    T: DeserializeOwned + Debug,
{
    let data = serde_json::from_str::<BunqResponse<T>>(response_content)?;

    Ok(data)
}

// struct SigningMiddleware {
//     api_context: ManagedApiContext,
// }
//
// #[async_trait]
// impl Middleware for SigningMiddleware {
//     /// Sign the request's body with the private key
//     /// but only when there is content in the body
//     async fn handle(
//         &self,
//         mut req: Request,
//         extensions: &mut http::Extensions,
//         next: Next<'_>,
//     ) -> RequestResult<Response> {
//         let body = req.body();
//
//         let context = self.api_context.lock().await.clone();
//
//         if let Some(body) = body {
//             let body_bytes = body.as_bytes().unwrap();
//
//             let key = context.installation_context.private_key_client;
//
//             debug!("Signing request to {}", req.url());
//             let signer = create_signer(key.to_string());
//
//             let signed_body = signer(body_bytes);
//
//             req.headers_mut().append(
//                 WellKnownBunqHeaders::Signature.to_string(),
//                 HeaderValue::from_str(signed_body.as_str()).unwrap(),
//             );
//         }
//
//         req.headers_mut().append(
//             WellKnownBunqHeaders::Authentication.to_string(),
//             HeaderValue::from_str(context.session_context.token.as_str()).unwrap(),
//         );
//
//         debug!("Headers: {:?}", req.headers());
//         debug!("Request debug: {:?}", req);
//
//         next.run(req, extensions).await
//     }
// }
//
// struct SessionRefreshingMiddleware {
//     api_context: ManagedApiContext,
// }
//
// #[async_trait]
// impl Middleware for SessionRefreshingMiddleware {
//     async fn handle(
//         &self,
//         req: Request,
//         extensions: &mut http::Extensions,
//         next: Next<'_>,
//     ) -> RequestResult<Response> {
//         if self
//             .api_context
//             .lock()
//             .await
//             .session_context
//             .needs_to_be_refreshed()
//         {
//             let refresh_result = refresh_session(self.api_context.clone()).await;
//
//             if let Err(e) = refresh_result {
//                 return Err(reqwest_middleware::Error::Middleware(e));
//             }
//         }
//
//         let res = next.run(req, extensions).await;
//         res
//     }
// }
struct SigningMiddleware<'a> {
    api_context: &'a ApiContext,
}

impl<'a> SigningMiddleware<'a> {
    fn get_signer(&self) -> Signer {
        create_signer(&self.api_context.installation_context.private_key_client)
    }
}

impl<'a> RequestMiddleware for SigningMiddleware<'a> {
    /// Sign the request's body with the private key
    /// but only when there is content in the body
    fn handle(&self, mut req: Request, next: Next<'_>) -> Result<Response, HttpError> {
        let body = req.body.clone();

        let Some(body) = body else {
            return next.run(req);
        };

        let body_bytes = body.as_bytes();

        debug!("Signing request to {}", req.url);

        let signed_body = self.get_signer()(body_bytes);

        req.headers
            .push(Header(WellKnownBunqHeaders::Signature.into(), signed_body));

        req.headers.push(Header(
            WellKnownBunqHeaders::Authentication.into(),
            self.api_context.session_context.token.clone(),
        ));

        next.run(req)
    }
}

struct SessionRefreshingMiddleware<'a> {
    api_context: &'a ApiContext,
    updater: dyn Fn(SessionContext) -> (),
}

impl<'a> RequestMiddleware for SessionRefreshingMiddleware<'a> {
    fn handle(&self, req: Request<'_>, next: Next<'_>) -> Result<Response, HttpError> {
        if self.api_context.session_context.needs_to_be_refreshed() {
            let new_session_context = refresh_session(self.api_context)?;
            (self.updater)(new_session_context);
        }

        next.run(req)
    }
}

#[cfg(test)]
mod tests {
    use crate::http::{
        process_response_content, BunqResponse, HttpClient, Request, RequestMiddleware, Response,
    };
    use http::StatusCode;
    use serde::Deserialize;
    use serde_json::Value;

    #[test]
    fn it_should_support_middlewares() {
        let request = Request::get("https://github.com");

        struct Tester {}
        impl RequestMiddleware for Tester {
            fn handle(
                &self,
                request: super::Request,
                next: super::Next<'_>,
            ) -> Result<super::Response, super::HttpError> {
                eprintln!("Hello");
                next.run(request)
            }
        }

        struct Responder {}
        impl RequestMiddleware for Responder {
            fn handle(
                &self,
                _: Request,
                _: super::Next<'_>,
            ) -> Result<super::Response, super::HttpError> {
                Ok(Response {
                    code: StatusCode::OK,
                    contents: Some(String::from("Hello World")),
                })
            }
        }

        let client = HttpClient::bring_your_own_sender(
            "as",
            vec![Box::new(Tester {}), Box::new(Responder {})],
        );

        let response = client.send(request);
        assert_eq!("Hello World", response.unwrap().contents.unwrap());
    }

    #[test]
    fn success_response_should_result_in_id() {
        let response = r#"
        {
            "Response": [
                {
                    "Id": {
                        "id": 1
                    }
                }
            ]
        }
        "#;

        #[derive(Deserialize, Debug, PartialEq)]
        struct Content {
            #[serde(rename = "Id")]
            id: Id,
        }

        #[derive(Deserialize, Debug, PartialEq)]
        struct Id {
            id: u64,
        }

        let result = process_response_content::<Content>(response).unwrap();

        match result {
            BunqResponse::Success(content) => {
                assert_eq!(content.response[0], Content { id: Id { id: 1 } });
            }
            _ => panic!("Expected success"),
        }
    }

    #[test]
    fn success_response_for_installation_token() {
        let response = r#"
        {
          "Response": [
            {
              "Id": {
                "id": 97822681
              }
            },
            {
              "Token": {
                "id": 694050913,
                "created": "2024-10-14 21:19:14.426211",
                "updated": "2024-10-14 21:19:14.426211",
                "token": "some-token"
              }
            },
            {
              "ServerPublicKey": {
                "server_public_key": "some-key"
              }
            }
          ]
        }
        "#;

        #[derive(Debug, Clone, PartialEq, Deserialize)]
        enum Content {
            Token(Token),
            ServerPublicKey(ServerPublicKey),
            #[serde(untagged)]
            Unknown(Value),
        }

        #[derive(Default, Debug, Clone, PartialEq, Deserialize)]
        pub struct Token {
            pub token: String,
        }

        #[derive(Default, Debug, Clone, PartialEq, Deserialize)]
        pub struct ServerPublicKey {
            #[serde(rename = "server_public_key")]
            pub server_public_key: String,
        }

        let result = process_response_content::<Content>(response).unwrap();

        match result {
            BunqResponse::Success(content) => {
                assert_eq!(
                    content.response[1],
                    Content::Token(Token {
                        token: "some-token".to_owned()
                    })
                );
            }
            _ => panic!("Expected success"),
        }
    }

    #[test]
    fn error_response_should_result_in_error() {
        let response = r#"
        {
            "Error": [
                {
                    "error_description": "error",
                    "error_description_translated": "error"
                }
            ]
        }
        "#;

        let result = process_response_content::<Vec<String>>(response).unwrap();

        match result {
            BunqResponse::Error(content) => {
                assert_eq!(content.error[0].error_description, "error");
                assert_eq!(content.error[0].error_description_translated, "error");
            }
            _ => panic!("Expected error"),
        }
    }
}
