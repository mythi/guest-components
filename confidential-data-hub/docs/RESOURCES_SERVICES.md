The Confidential Data Hub (CDH) provides resources services like retrieving a
decryption keys and policy files from the Key Broker Service (KBS).

Currently workloads can get resources via CDH from the following providers:

* [CoCo KBS](https://github.com/confidential-containers/trustee/tree/main/kbs)

The CDH service should be configured with one of the following Key Broker Client (KBC) that establish
the interface with the provider:

* `cc_kbc` - for CoCo KBS
* `external_kbc` - for an [external resource provider](#external-resource-providers) process
* `offline_fs_kbc` - for reading from the system's local filesystem

For more information about configuring CDH, please refer to [this section](../README.md#configuration-file) in the [README.md](../README.md).

## Usage

Users are recommended to access CDH services via the [CoCo RESTful API Server](../../api-server-rest/README.md), so 
ensure that both API server and CDH process are running on the local host. By default the API server listen on
port `8006`, whereas resources are HTTP-served from the `cdh/resource` endpoint.

For example, assume that the CDH was configured with `cc_kbc`, to obtain the key `key` which is
tagged as `1` from the `default` repository:

```
$ curl http://127.0.0.1:8006/cdh/resource/default/key/1
```

Notice that a CoCo Pod also has access to the API server as both container and CDH/API-server processes
belong to the same network namespace. Thus, to read a resource from a Pod should be as simple as send a 
HTTP GET request to the CDH endpoint as shown on the following deployment:

```yaml
apiVersion: v1
kind: Pod
metadata:
  name: cdh-example
spec:
  runtimeClassName: kata-qemu-tdx
  containers:
    - name: bash-curl
      image: storytel/alpine-bash-curl:latest
      imagePullPolicy: Always
      command:
        - sh
        - -c
        - |
          curl http://127.0.0.1:8006/cdh/resource/default/key/1; tail -f /dev/null
```

## Example: offline_fs_kbc

In this example we will use the `offline_fs_kbc` KBC to get resources from the local filesystem. To run this
example we don't need neither a TEE hardware nor VM nor Kubernetes.

By historical and backward-compatilibity reasons, `offline_fs_kbc` reads key/value pairs from both
**/etc/aa-offline_fs_kbc-keys.json** and **/etc/aa-offline_fs_kbc-resources.json** files. Here we
will use **/etc/aa-offline_fs_kbc-resources.json** solely.

First, build the CDH. To faster the build, disable all KMS providers and let enabled only the
KBS resources provider:

```shell
$ make KMS_PROVIDER=none
```

Create the resources file (**/etc/aa-offline_fs_kbc-resources.json**) and add the **default/key/1**
key (its value should be encoded in base64):

```json
{
  "default/key/1": "HUlOu8NWz8si11OZUzUJMnjiq/iZyHBJZMSD3BaqgMc="
}
```

Create the CDH configuration file (**cdh_conf.toml**):

```toml
socket = "unix:///run/confidential-containers/cdh.sock"

[kbc]
name = "offline_fs_kbc"
url = ""
kbs_cert = ""
```

Launch the CDH in background:

```shell
$ sudo ../target/x86_64-unknown-linux-gnu/release/confidential-data-hub -c cdh_conf.toml &
```

Next, build the API server and launch it as:

```shell
$ make -C ../api-server-rest
$ sudo ../target/x86_64-unknown-linux-gnu/release/api-server-rest --features=resource &
```

Finally we can obtain the resource **default/key/1** key from CDH:

```shell
$ key=$(curl -s http://127.0.0.1:8006/cdh/resource/default/key/1 | base64)
root_path /cdh, url_path /resource/default/key/1
[2024-03-22T14:43:55Z INFO  confidential_data_hub::hub] get resource called: kbs:///default/key/1
$ echo $key
HUlOu8NWz8si11OZUzUJMnjiq/iZyHBJZMSD3BaqgMc=
```

Notice on the output above that the service returned the raw key's value, i.e., it is already base64 decoded.

## External resource providers

With `external_kbc`, CDH delegates resource retrieval to a separate process (the provider) inside the
guest. The provider implements the `resource_provider.v1.ResourceProviderService` ttrpc API defined in
[resource_provider.proto](../../protos/protos/resource-provider/resource_provider.proto) and listens on a
local unix socket:

```toml
[kbc]
name = "external_kbc"
url = "unix:///run/confidential-containers/resource-provider.sock"
```

CDH forwards the resource URI (e.g. `kbs:///default/key/1`) and returns the plaintext resource to the
caller. There is no fallback to another KBC when the provider fails or is not running. All CDH features
that consume resources (`/cdh/resource`, sealed secrets, image decryption keys, `[[credentials]]`, ...)
use the configured provider.

A provider is part of the TCB of the confidential guest and is expected to follow this contract:

* The provider binary is part of the measured guest image and is started before CDH.
* The provider performs its own attestation and retrieves the resource from its backend over a channel
  bound to the TEE. It may use any evidence format its verifier expects.
* Provider configuration is delivered via initdata so that it is covered by the initdata measurement and
  can be appraised by the verifier. It must not be read from the kernel command line or environment
  variables set by the host.
* The provider must not extend runtime measurements. It may read the attestation agent's event log.
* Errors are reported with ttrpc status codes: `NOT_FOUND`, `PERMISSION_DENIED` (attestation or
  authorization failed), `UNAVAILABLE` and `INVALID_ARGUMENT`.
* Callers of the provider socket inside the guest cannot be distinguished. The socket should only be
  accessible to CDH.

A [sample provider](../kms/examples/sample_resource_provider.rs) that serves resources from a local
directory (`<dir>/<repo>/<type>/<tag>`) is available for development and testing. It performs no
attestation and must not be used in production:

```shell
$ cargo run -p kms --example sample_resource_provider -- \
    unix:///run/confidential-containers/resource-provider.sock /path/to/resources
```
