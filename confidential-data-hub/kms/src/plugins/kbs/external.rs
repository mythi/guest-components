// Copyright (c) 2026 The Confidential Containers Authors
//
// SPDX-License-Identifier: Apache-2.0
//

//! KBC that delegates resource retrieval to an external resource provider
//! process over the `resource_provider.v1.ResourceProviderService` ttrpc API.
//!
//! The provider is responsible for its own attestation and for retrieving
//! the resource. CDH only forwards the resource URI and returns the
//! plaintext. Errors are never turned into a fallback to another KBC.

use async_trait::async_trait;
use protos::ttrpc::resource_provider::{
    resource_provider::GetResourceRequest, resource_provider_ttrpc::ResourceProviderServiceClient,
};
use resource_uri::ResourceUri;
use ttrpc::{Code, context};

use crate::{Error, Result};

use super::Kbc;

/// Timeout for a single `GetResource` call. Providers may run a full remote
/// attestation flow per request, so this is deliberately generous.
const GET_RESOURCE_TIMEOUT_NS: i64 = 60 * 1000 * 1000 * 1000;

pub struct ExternalKbc {
    client: ResourceProviderServiceClient,
}

impl ExternalKbc {
    pub async fn new(socket: &str) -> Result<Self> {
        let path = socket.strip_prefix("unix://").ok_or_else(|| {
            Error::KbsClientError(format!(
                "external resource provider address must be a unix socket (unix:///<path>), got `{socket}`"
            ))
        })?;
        if !path.starts_with('/') {
            return Err(Error::KbsClientError(format!(
                "external resource provider socket path must be absolute, got `{socket}`"
            )));
        }

        let inner = ttrpc::asynchronous::Client::connect(socket)
            .await
            .map_err(|e| {
                Error::KbsClientError(format!(
                    "failed to connect to external resource provider at `{socket}`: {e}"
                ))
            })?;

        Ok(Self {
            client: ResourceProviderServiceClient::new(inner),
        })
    }
}

#[async_trait]
impl Kbc for ExternalKbc {
    async fn get_resource(&mut self, rid: ResourceUri) -> Result<Vec<u8>> {
        let req = GetResourceRequest {
            resource_uri: rid.whole_uri(),
            ..Default::default()
        };

        let res = self
            .client
            .get_resource(context::with_timeout(GET_RESOURCE_TIMEOUT_NS), &req)
            .await
            .map_err(|e| map_ttrpc_error(&rid, e))?;

        Ok(res.resource)
    }
}

fn map_ttrpc_error(rid: &ResourceUri, e: ttrpc::Error) -> Error {
    let uri = rid.whole_uri();
    let msg = match e {
        ttrpc::Error::RpcStatus(status) => {
            let reason = match status.code() {
                Code::NOT_FOUND => "resource not found",
                Code::PERMISSION_DENIED => "attestation or authorization failed",
                Code::UNAVAILABLE => "provider backend unavailable",
                Code::INVALID_ARGUMENT => "invalid resource uri",
                _ => "provider internal error",
            };
            format!(
                "external resource provider: {reason} for `{uri}` ({:?}: {})",
                status.code(),
                status.message()
            )
        }
        other => format!("external resource provider request for `{uri}` failed: {other}"),
    };
    Error::KbsClientError(msg)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use protos::ttrpc::resource_provider::{
        resource_provider::{GetResourceRequest, GetResourceResponse},
        resource_provider_ttrpc::{ResourceProviderService, create_resource_provider_service},
    };
    use resource_uri::ResourceUri;
    use ttrpc::{Code, Status, asynchronous::Server};

    use super::{ExternalKbc, Kbc};

    struct MockProvider;

    #[async_trait]
    impl ResourceProviderService for MockProvider {
        async fn get_resource(
            &self,
            _ctx: &::ttrpc::r#async::TtrpcContext,
            req: GetResourceRequest,
        ) -> ::ttrpc::Result<GetResourceResponse> {
            match req.resource_uri.as_str() {
                "kbs:///default/key/1" => Ok(GetResourceResponse {
                    resource: b"secret".to_vec(),
                    ..Default::default()
                }),
                _ => {
                    let mut status = Status::new();
                    status.set_code(Code::NOT_FOUND);
                    status.set_message("no such resource".into());
                    Err(ttrpc::Error::RpcStatus(status))
                }
            }
        }
    }

    async fn start_provider(dir: &tempfile::TempDir) -> (Server, String) {
        let socket = format!("unix://{}/provider.sock", dir.path().display());
        let service = create_resource_provider_service(Arc::new(MockProvider));
        let mut server = Server::new()
            .bind(&socket)
            .unwrap()
            .register_service(service);
        server.start().await.unwrap();
        (server, socket)
    }

    #[tokio::test]
    async fn get_resource() {
        let dir = tempfile::tempdir().unwrap();
        let (mut server, socket) = start_provider(&dir).await;

        let mut kbc = ExternalKbc::new(&socket).await.unwrap();
        let rid = ResourceUri::try_from("kbs:///default/key/1").unwrap();
        assert_eq!(kbc.get_resource(rid).await.unwrap(), b"secret");

        let rid = ResourceUri::try_from("kbs:///default/key/2").unwrap();
        let err = kbc.get_resource(rid).await.unwrap_err().to_string();
        assert!(err.contains("resource not found"), "{err}");

        server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn provider_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let socket = format!("unix://{}/missing.sock", dir.path().display());
        assert!(ExternalKbc::new(&socket).await.is_err());
    }

    #[tokio::test]
    async fn reject_non_unix_address() {
        assert!(ExternalKbc::new("vsock://3:1234").await.is_err());
        assert!(ExternalKbc::new("unix://relative.sock").await.is_err());
    }
}
