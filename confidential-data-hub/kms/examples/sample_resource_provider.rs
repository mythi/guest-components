// Copyright (c) 2026 The Confidential Containers Authors
//
// SPDX-License-Identifier: Apache-2.0
//

//! Sample external resource provider for `external_kbc`.
//!
//! Serves `kbs:///<repo>/<type>/<tag>` from `<dir>/<repo>/<type>/<tag>`.
//! It performs no attestation and is meant for development and testing only.
//! Never deploy it in a production guest image.
//!
//! ```shell
//! cargo run -p kms --example sample_resource_provider -- \
//!     unix:///run/confidential-containers/resource-provider.sock /path/to/resources
//! ```

use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use protos::ttrpc::resource_provider::{
    resource_provider::{GetResourceRequest, GetResourceResponse},
    resource_provider_ttrpc::{ResourceProviderService, create_resource_provider_service},
};
use resource_uri::{ResourcePluginPath, ResourceUri};
use ttrpc::{Code, Status, asynchronous::Server};

struct SampleProvider {
    dir: PathBuf,
}

fn status(code: Code, msg: impl Into<String>) -> ttrpc::Error {
    let mut status = Status::new();
    status.set_code(code);
    status.set_message(msg.into());
    ttrpc::Error::RpcStatus(status)
}

impl SampleProvider {
    fn resource_path(&self, uri: &str) -> ttrpc::Result<PathBuf> {
        let invalid = |e: String| status(Code::INVALID_ARGUMENT, e);
        let rid = ResourceUri::try_from(uri).map_err(|e| invalid(e.to_string()))?;
        let path = ResourcePluginPath::try_from(rid).map_err(|e| invalid(e.to_string()))?;

        let segments = [&path.repo, &path.r#type, &path.tag];
        if segments
            .iter()
            .any(|s| s.is_empty() || *s == "." || *s == ".." || s.contains('/'))
        {
            return Err(invalid(format!("illegal resource path in `{uri}`")));
        }

        Ok(segments.iter().fold(self.dir.clone(), |p, s| p.join(s)))
    }
}

#[async_trait]
impl ResourceProviderService for SampleProvider {
    async fn get_resource(
        &self,
        _ctx: &::ttrpc::r#async::TtrpcContext,
        req: GetResourceRequest,
    ) -> ::ttrpc::Result<GetResourceResponse> {
        let path = self.resource_path(&req.resource_uri)?;
        let resource = tokio::fs::read(&path).await.map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => status(Code::NOT_FOUND, "no such resource"),
            _ => status(Code::INTERNAL, format!("read resource failed: {e}")),
        })?;

        Ok(GetResourceResponse {
            resource,
            ..Default::default()
        })
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(socket), Some(dir)) = (args.next(), args.next()) else {
        anyhow::bail!("usage: sample_resource_provider <unix:///socket/path> <resource dir>");
    };

    let service = create_resource_provider_service(Arc::new(SampleProvider { dir: dir.into() }));
    let mut server = Server::new().bind(&socket)?.register_service(service);
    server.start().await?;
    eprintln!("sample resource provider listening on {socket}");

    std::future::pending::<()>().await;
    Ok(())
}
