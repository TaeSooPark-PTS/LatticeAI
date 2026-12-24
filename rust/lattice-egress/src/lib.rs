//! The one crate that opens outbound connections.
//!
//! Every HTTP client in the workspace is built from an
//! [`http_client::HttpClientSpec`], which names what the connection is for.
//! The [`Client`] it returns judges each request against the static rule of
//! that purpose ([`policy::Rule`]) before a connection opens.

mod client;
pub mod embed_http;
pub mod http_client;
pub mod llm_http;
pub mod policy;
pub mod text_models;
pub mod worker;

pub use client::{offline, Client, Error, RequestBuilder, NETWORK_MODE_ENV};
pub use reqwest::{header, Body, Method, Response, StatusCode, Url};
