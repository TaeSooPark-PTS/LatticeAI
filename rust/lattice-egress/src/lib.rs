//! The one crate that opens outbound connections.
//!
//! Every HTTP client in the workspace is built from an
//! [`http_client::HttpClientSpec`], which names what the connection is for.
//! The [`Client`] it returns judges each request against the static rule of
//! that purpose ([`policy::Rule`]) before a connection opens.
//!
//! A request to another machine then goes through the one
//! [`proxy::OutboundProxy`], which searches it for secrets, charges a
//! short-lived [`permit::EgressPermit`] and records it before it is sent,
//! either on a connection of this process or through [`egressd`].

pub mod child;
mod client;
pub mod credentials;
pub mod dial;
pub mod egressd;
pub mod embed_http;
pub mod fault;
pub mod http_client;
pub mod llm_http;
pub mod permit;
pub mod policy;
pub mod proxy;
pub mod stream;
pub mod text_models;
pub mod worker;

pub use client::{offline, Client, Error, RequestBuilder, NETWORK_MODE_ENV};
pub use reqwest::{header, Body, Method, Response, StatusCode, Url};
