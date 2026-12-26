use std::io::Read;
use std::path::Path;

use lattice_egress::Method;

use super::{failure, print_json, usage, Args, Gateway, Result};

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    let [path] = args.positionals.as_slice() else {
        return Err(usage("ingest requires one file path"));
    };
    let path = Path::new(path);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| usage("the file must have a UTF-8 filename"))?;
    if !path.metadata().map_err(failure)?.is_file() {
        return Err(usage("ingest requires a regular file"));
    }
    let file = std::fs::File::open(path).map_err(failure)?;
    if !file.metadata().map_err(failure)?.is_file() {
        return Err(usage("ingest requires a regular file"));
    }
    let mut bytes = Vec::new();
    let max = 10_000_000;
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failure)?;
    if bytes.len() > max {
        return Err(failure("document exceeds the 10 MB upload limit"));
    }
    let request = gateway.request(Method::POST, "/upload/document");
    let filename_header = lattice_egress::header::HeaderValue::from_str(name)
        .ok()
        .filter(|value| value.to_str().is_ok());
    let mut request = if let Some(name) = filename_header {
        request
            .header("content-type", "application/octet-stream")
            .header("x-filename", name)
            .body(bytes)
    } else {
        let boundary = lattice_auth::sessions::new_token();
        let filename = name.replace(['"', ';', '\r', '\n'], "_");
        let mut payload = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n\r\n").into_bytes();
        payload.extend_from_slice(&bytes);
        payload.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        request
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(payload)
    };
    if args.has("--private") {
        request = request.header("x-lattice-visibility", "private");
    }
    if let Some(workspace) = args.get("--workspace") {
        request = request.header("x-workspace-id", workspace);
    }
    print_json(&gateway.json(request).await?);
    Ok(())
}
